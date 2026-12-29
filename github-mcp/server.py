#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""GitHub MCP Server（stdio / JSON-RPC 2.0）— 仅用 Python 标准库。

让 Ally（或任何 MCP 客户端）通过 MCP 工具完成：检查配置、创建仓库、初始化/提交本地 git 仓库、推送到 GitHub。

配置（优先级：环境变量 > 配置文件）：
  环境变量：GITHUB_TOKEN, GITHUB_USERNAME, GITHUB_REPO, GITHUB_BRANCH, GITHUB_PROJECT_DIR, GITHUB_MCP_CONFIG
  配置文件：默认 %USERPROFILE%\\.github-mcp\\config.json（可用 GITHUB_MCP_CONFIG 指定）——只需要 token，其余都可选：
  {
    "token": "ghp_xxx",                 # 唯一必填：Personal Access Token（classic 需 repo 权限；fine-grained 需目标仓库 Contents 读写）
    "username": "your-github-login",    # 可选：不填则自动用 token 对应登录名
    "repo": "quickview",                # 可选覆盖：仓库名，默认 quickview（也可每次调用用 repo 参数指定）
    "branch": "main",                   # 可选覆盖：默认 main
    "project_dir": "H:\\\\AI开发工具",     # 可选覆盖：要提交的本地目录，默认 github-mcp 的上一级目录
    "author_name": "",                  # 可选：提交作者（默认取 GitHub 登录名 + noreply 邮箱）
    "author_email": ""
  }

协议：stdin 每行一个 JSON-RPC 消息；stdout 只输出协议 JSON（每行一个）；日志一律写 stderr。
"""

import base64
import json
import os
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request

SERVER_NAME = "github-mcp"
SERVER_VERSION = "0.1.0"
DEFAULT_PROTOCOL = "2024-11-05"
API = "https://api.github.com"

DEFAULT_GITIGNORE = [
    "# QuickView / 工作区临时产物",
    ".tmp/",
    "**/target/",
    "__pycache__/",
    "*.pyc",
    "*.log",
    "*.tmp",
    "",
    "# 系统 / IDE",
    ".DS_Store",
    "Thumbs.db",
    ".idea/",
    ".vscode/",
    "*.swp",
]


def log(*a):
    try:
        print("[github-mcp]", *a, file=sys.stderr, flush=True)
    except Exception:
        pass


# --------------------------------------------------------------------------------------
# 配置
# --------------------------------------------------------------------------------------
def config_path():
    return os.environ.get("GITHUB_MCP_CONFIG") or os.path.join(
        os.path.expanduser("~"), ".github-mcp", "config.json"
    )


def read_config_file():
    p = config_path()
    try:
        with open(p, "r", encoding="utf-8") as f:
            data = json.load(f)
        return data if isinstance(data, dict) else {}
    except FileNotFoundError:
        return {}
    except Exception as e:
        log("读取配置文件失败:", e)
        return {}


def load_config():
    cfg = read_config_file()
    env_map = {
        "GITHUB_TOKEN": "token",
        "GITHUB_USERNAME": "username",
        "GITHUB_USER": "username",
        "GITHUB_REPO": "repo",
        "GITHUB_BRANCH": "branch",
        "GITHUB_PROJECT_DIR": "project_dir",
        "GITHUB_AUTHOR_NAME": "author_name",
        "GITHUB_AUTHOR_EMAIL": "author_email",
    }
    for env_key, cfg_key in env_map.items():
        v = os.environ.get(env_key)
        if v:
            cfg[cfg_key] = v
    cfg.setdefault("branch", "main")
    return cfg


def save_config(updates):
    p = config_path()
    data = read_config_file()
    for k, v in updates.items():
        if v is not None and v != "":
            data[k] = v
    os.makedirs(os.path.dirname(p), exist_ok=True)
    tmp = p + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(data, f, ensure_ascii=False, indent=2)
    os.replace(tmp, p)
    try:
        os.chmod(p, 0o600)
    except Exception:
        pass
    return p


def mask_secret(s):
    if not s:
        return "（未配置）"
    return f"已配置（长度 {len(s)}，不显示内容）"


SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
DEFAULT_REPO = "quickview"
DEFAULT_BRANCH = "main"


def default_project_dir():
    """默认项目目录：github-mcp 的上一级目录（即工作区根，如 H:\\AI开发工具）。"""
    return os.path.abspath(os.path.join(SCRIPT_DIR, os.pardir))


def project_dir(cfg, args):
    d = (args or {}).get("project_dir") or cfg.get("project_dir") or default_project_dir()
    return os.path.abspath(d)


def target_repo(cfg, args):
    """仓库名：调用参数 repo > 配置 repo > 默认 quickview。"""
    r = (args or {}).get("repo") or cfg.get("repo") or DEFAULT_REPO
    return str(r).strip() or DEFAULT_REPO


def target_branch(cfg, args):
    b = (args or {}).get("branch") or cfg.get("branch") or DEFAULT_BRANCH
    return str(b).strip() or DEFAULT_BRANCH


# --------------------------------------------------------------------------------------
# GitHub REST API
# --------------------------------------------------------------------------------------
def github_api(method, path, token, body=None, timeout=40):
    url = path if path.startswith("http") else API + path
    data = None
    headers = {
        "Accept": "application/vnd.github+json",
        "Authorization": f"Bearer {token}",
        "X-GitHub-Api-Version": "2022-11-28",
        "User-Agent": "quickview-github-mcp/0.1",
    }
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read().decode("utf-8", "replace")
            return resp.status, (json.loads(raw) if raw.strip() else {})
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", "replace")
        try:
            j = json.loads(raw)
        except Exception:
            j = {"message": raw[:300]}
        return e.code, j
    except urllib.error.URLError as e:
        raise RuntimeError(f"访问 GitHub API 失败（网络/TLS）：{e}")
    except TimeoutError:
        raise RuntimeError("访问 GitHub API 超时")


def require_token(cfg):
    tok = cfg.get("token")
    if not tok:
        raise RuntimeError(
            "尚未配置 GitHub Token。请编辑配置文件 "
            f"{config_path()} 写入 token（repo 名默认 {DEFAULT_REPO}、目录默认 {default_project_dir()}，都可不填；"
            "不要把 token 发到聊天里），"
            "或在 Ally 的 MCP 服务环境变量里设置 GITHUB_TOKEN，然后重连 MCP。"
        )
    return tok


# --------------------------------------------------------------------------------------
# git 子进程
# --------------------------------------------------------------------------------------
def run_git(args, cwd, timeout=600, env_extra=None, mask=None):
    env = dict(os.environ)
    env["GIT_TERMINAL_PROMPT"] = "0"
    env["GCM_INTERACTIVE"] = "never"
    env["LC_ALL"] = "C.UTF-8"
    if env_extra:
        env.update(env_extra)
    cmd = ["git", "-c", "core.quotepath=false"] + args
    try:
        r = subprocess.run(
            cmd,
            cwd=cwd,
            env=env,
            capture_output=True,
            timeout=timeout,
        )
    except FileNotFoundError:
        raise RuntimeError("未找到 git 命令（请安装 Git for Windows 并保证 git 在 PATH 中）")
    except subprocess.TimeoutExpired:
        raise RuntimeError(f"git 执行超时：{' '.join(args[:3])} ...")

    def dec(b):
        s = (b or b"").decode("utf-8", "replace")
        if mask:
            s = s.replace(mask, "***")
        return s

    return r.returncode, dec(r.stdout), dec(r.stderr)


def git_ok(args, cwd, **kw):
    rc, out, err = run_git(args, cwd, **kw)
    if rc != 0:
        raise RuntimeError(f"git {' '.join(args[:2])} 失败（退出码 {rc}）：\n{(out + err).strip()[:1500]}")
    return out.strip()


def is_git_repo(d):
    if not os.path.isdir(d):
        return False
    rc, out, _ = run_git(["rev-parse", "--is-inside-work-tree"], d)
    return rc == 0 and out.strip() == "true"


def git_root(d):
    rc, out, _ = run_git(["rev-parse", "--show-toplevel"], d)
    if rc == 0 and out.strip():
        return out.strip()
    return d


def ensure_gitignore(root, include_exe, extra_ignore):
    p = os.path.join(root, ".gitignore")
    existing = ""
    if os.path.exists(p):
        with open(p, "r", encoding="utf-8", errors="replace") as f:
            existing = f.read()
    lines = existing.splitlines()
    want = list(DEFAULT_GITIGNORE)
    if not include_exe:
        want += ["", "# 构建产物目录（可选排除 dist）", "quickview/dist/"]
    for e in extra_ignore or []:
        want.append(e)
    added = []
    for w in want:
        if w.strip() and w not in lines:
            added.append(w)
    if added:
        if existing and not existing.endswith("\n"):
            existing += "\n"
        existing += ("\n" if existing else "") + "\n".join(added) + "\n"
        with open(p, "w", encoding="utf-8", newline="\n") as f:
            f.write(existing)
    return added


def resolve_identity(cfg, args, root, login=None, uid=None):
    name = args.get("author_name") or cfg.get("author_name")
    email = args.get("author_email") or cfg.get("author_email")
    if not name and login:
        name = login
    if not email and login:
        email = f"{uid}+{login}@users.noreply.github.com" if uid else f"{login}@users.noreply.github.com"
    if not name:
        rc, out, _ = run_git(["config", "user.name"], root)
        name = (out.strip() if rc == 0 else "") or "QuickView"
    if not email:
        rc, out, _ = run_git(["config", "user.email"], root)
        email = (out.strip() if rc == 0 else "") or "quickview@users.noreply.github.com"
    run_git(["config", "user.name", name], root)
    run_git(["config", "user.email", email], root)
    return name, email


# --------------------------------------------------------------------------------------
# 工具实现
# --------------------------------------------------------------------------------------
def tool_github_status(cfg, args):
    out = []
    p = config_path()
    out.append("== GitHub MCP 状态 ==")
    out.append(f"配置文件：{p}（{'存在' if os.path.exists(p) else '不存在'}）")
    out.append(f"token：{mask_secret(cfg.get('token'))}")
    out.append(f"username：{cfg.get('username') or '（未配置，自动用 token 登录名）'}")
    out.append(f"repo：{target_repo(cfg, args)}（{'配置' if cfg.get('repo') else '默认'}）")
    out.append(f"branch：{target_branch(cfg, args)}")
    pdir = project_dir(cfg, args)
    out.append(
        f"project_dir：{pdir}（{'存在' if os.path.isdir(pdir) else '不存在'}；"
        f"{'配置' if cfg.get('project_dir') else '默认 = github-mcp 上一级目录'}）"
    )

    tok = cfg.get("token")
    if tok:
        try:
            st, j = github_api("GET", "/user", tok)
            if st == 200:
                out.append(f"token 校验：有效，登录为 {j.get('login')}（id={j.get('id')}）")
                if cfg.get("username") and cfg["username"].lower() != str(j.get("login", "")).lower():
                    out.append(f"  注意：配置的 username={cfg['username']} 与 token 登录名 {j.get('login')} 不一致")
                owner = cfg.get("username") or j.get("login")
                repo_name = target_repo(cfg, args)
                st2, r = github_api("GET", f"/repos/{owner}/{repo_name}", tok)
                if st2 == 200:
                    out.append(
                        f"仓库：存在 https://github.com/{r.get('full_name')}（private={r.get('private')}，默认分支={r.get('default_branch')}）"
                    )
                elif st2 == 404:
                    out.append(f"仓库：{owner}/{repo_name} 不存在（可用 github_create_repo 创建）")
                else:
                    out.append(f"仓库查询失败：HTTP {st2} {r.get('message', '')}")
            else:
                out.append(f"token 校验失败：HTTP {st} {j.get('message', '')}")
        except Exception as e:
            out.append(f"token 校验异常：{e}")
        if not os.path.isdir(pdir):
            # 配置里可能写的是仓库目录
            pass
    else:
        out.append("提示：把 token 写入配置文件或用环境变量提供后再调用 github_status（repo / project_dir 可不填，默认 quickview / github-mcp 上一级目录）。")

    # 本地 git 状态
    out.append("== 本地目录 git 状态 ==")
    if not os.path.isdir(pdir):
        out.append(f"目录不存在：{pdir}")
        return "\n".join(out)
    rc, ver, _ = run_git(["--version"], pdir)
    out.append(f"git：{ver.strip() if rc == 0 else '不可用'}")
    if not is_git_repo(pdir):
        out.append("该目录尚未初始化 git 仓库（github_commit 会自动初始化）")
        return "\n".join(out)
    root = git_root(pdir)
    out.append(f"仓库根目录：{root}")
    rc, br, _ = run_git(["rev-parse", "--abbrev-ref", "HEAD"], root)
    out.append(f"当前分支：{br.strip() if rc == 0 else '（尚无提交）'}")
    rc, rem, _ = run_git(["remote", "-v"], root)
    out.append("remote：" + ("\n  " + rem.strip().replace("\n", "\n  ") if rem.strip() else "（无）"))
    rc, st, _ = run_git(["status", "--porcelain"], root)
    changes = [l for l in st.splitlines() if l.strip()]
    out.append(f"工作区改动：{len(changes)} 个文件")
    for l in changes[:15]:
        out.append("  " + l)
    if len(changes) > 15:
        out.append(f"  … 其余 {len(changes) - 15} 个")
    rc, lg, _ = run_git(["log", "-1", "--oneline"], root)
    out.append(f"最新提交：{lg.strip() if rc == 0 and lg.strip() else '（无）'}")
    dist = os.path.join(root, "quickview", "dist", "quickview.exe")
    if os.path.exists(dist):
        out.append(f"quickview/dist/quickview.exe：{os.path.getsize(dist) / 1048576:.2f} MB")
    return "\n".join(out)


def tool_github_set_config(cfg, args):
    updates = {}
    for k in ("token", "username", "repo", "branch", "project_dir", "author_name", "author_email"):
        v = args.get(k)
        if v:
            updates[k] = str(v).strip()
    if not updates:
        raise RuntimeError("没有提供任何配置字段（token/username/repo/branch/project_dir/author_name/author_email）")
    if "token" in updates and len(updates["token"]) < 20:
        raise RuntimeError("token 看起来太短，请确认是完整的 GitHub Personal Access Token")
    p = save_config(updates)
    lines = [f"已保存到 {p}："]
    for k in updates:
        lines.append(f"  {k} = {mask_secret(updates[k]) if k == 'token' else updates[k]}")
    if "token" in updates:
        try:
            st, j = github_api("GET", "/user", updates["token"])
            if st == 200:
                lines.append(f"token 校验通过：登录为 {j.get('login')}（id={j.get('id')}）")
                if not (updates.get("username") or cfg.get("username")):
                    save_config({"username": j.get("login")})
                    lines.append(f"已自动补全 username = {j.get('login')}")
            else:
                lines.append(f"token 校验失败：HTTP {st} {j.get('message', '')}")
        except Exception as e:
            lines.append(f"token 校验异常：{e}")
    return "\n".join(lines)


def _login_and_id(cfg):
    tok = require_token(cfg)
    st, me = github_api("GET", "/user", tok)
    if st != 200:
        raise RuntimeError(f"读取 GitHub 用户失败：HTTP {st} {me.get('message', '')}")
    return tok, me.get("login"), me.get("id")


def tool_github_create_repo(cfg, args):
    tok, login, uid = _login_and_id(cfg)
    name = (args.get("name") or args.get("repo") or cfg.get("repo") or DEFAULT_REPO).strip()
    if not name:
        raise RuntimeError("缺少仓库名")
    owner = args.get("owner") or cfg.get("username") or login
    private = args.get("private", True)
    body = {
        "name": name,
        "private": bool(private),
        "description": args.get("description") or "QuickView — 本地快速文件预览工具（Rust / egui）",
        "auto_init": False,
    }
    if owner and owner.lower() != str(login).lower():
        st, j = github_api("POST", f"/orgs/{owner}/repos", tok, body)
    else:
        st, j = github_api("POST", "/user/repos", tok, body)
    if st == 201:
        save_config({"repo": name, "username": owner})
        return (
            f"仓库已创建：{j.get('html_url')}\n"
            f"默认分支：{j.get('default_branch')}\n"
            f"私有：{j.get('private')}\n"
            f"clone：{j.get('clone_url')}"
        )
    if st == 422:  # 已存在
        st2, r = github_api("GET", f"/repos/{owner}/{name}", tok)
        if st2 == 200:
            save_config({"repo": name, "username": owner})
            return f"仓库已存在（无需创建）：{r.get('html_url')}（private={r.get('private')}，默认分支={r.get('default_branch')}）"
    raise RuntimeError(f"创建仓库失败：HTTP {st} {j.get('message', '')} {j.get('errors', '')}")


def _do_commit(cfg, args, login=None, uid=None):
    tok = cfg.get("token")
    root_input = project_dir(cfg, args)
    if not os.path.isdir(root_input):
        raise RuntimeError(f"project_dir 不存在：{root_input}")
    if not is_git_repo(root_input):
        branch = target_branch(cfg, args)
        git_ok(["init", "-b", branch], root_input)
    root = git_root(root_input)
    include_exe = bool(args.get("include_exe", True))
    added = ensure_gitignore(root, include_exe, args.get("extra_ignore"))
    name, email = resolve_identity(cfg, args, root, login=login, uid=uid)
    git_ok(["add", "-A"], root)
    rc, st, _ = run_git(["status", "--porcelain"], root)
    if not st.strip():
        lines = ["没有需要提交的改动（工作区干净）。"]
        if added:
            lines.append("注意：本次新写入了 .gitignore 但在忽略生效后无其他改动。")
        return "\n".join(lines), root
    message = (args.get("message") or "").strip() or "Update QuickView project via github-mcp"
    git_ok(["commit", "-m", message], root)
    rc, info, _ = run_git(["show", "--stat", "--oneline", "-1"], root)
    rc2, cnt, _ = run_git(["show", "--name-only", "--format=", "HEAD"], root)
    nfiles = len([l for l in cnt.splitlines() if l.strip()])
    lines = [
        f"已提交到本地仓库：{root}",
        f"提交：{info.strip().splitlines()[0] if info.strip() else '（未知）'}",
        f"作者：{name} <{email}>",
        f"文件数：{nfiles}",
    ]
    if added:
        lines.append("新增 .gitignore 规则：" + "，".join(added))
    return "\n".join(lines), root


def _do_push(cfg, args, root, login=None, uid=None):
    tok = cfg.get("token") or require_token(cfg)
    login = login or cfg.get("username")
    repo = target_repo(cfg, args)
    if not login:
        _, login, _ = _login_and_id(cfg)
    branch = target_branch(cfg, args)
    remote_url = f"https://github.com/{login}/{repo}.git"
    # 维护不带凭据的 origin，便于之后手工操作
    rc, remotes, _ = run_git(["remote"], root)
    if "origin" in remotes.split():
        run_git(["remote", "set-url", "origin", remote_url], root)
    else:
        run_git(["remote", "add", "origin", remote_url], root)
    push_url = f"https://x-access-token:{urllib.parse.quote(tok, safe='')}@github.com/{login}/{repo}.git"
    rc, out, err = run_git(
        ["push", push_url, f"HEAD:refs/heads/{branch}"],
        root,
        timeout=900,
        mask=tok,
    )
    if rc != 0:
        msg = (out + "\n" + err).strip()
        hint = ""
        if "rejected" in msg or "non-fast-forward" in msg or "fetch first" in msg:
            hint = "\n提示：远端已有不同历史，可先 github_pull 或使用 force=true（谨慎）。"
        raise RuntimeError(f"推送失败（退出码 {rc}）：\n{msg[:1800]}{hint}")
    # 设置本地分支的上游追踪（不依赖是否已 fetch）
    run_git(["config", f"branch.{branch}.remote", "origin"], root)
    run_git(["config", f"branch.{branch}.merge", f"refs/heads/{branch}"], root)
    # 取最新提交短哈希
    _, h, _ = run_git(["rev-parse", "--short", "HEAD"], root)
    lines = [
        f"已推送到 GitHub：https://github.com/{login}/{repo}（分支 {branch}）",
        f"提交：{h.strip()}",
    ]
    tail = (out + err).strip()
    if tail:
        lines.append("git 输出：" + tail[-600:])
    return "\n".join(lines)


def tool_github_commit(cfg, args):
    login = uid = None
    if cfg.get("token"):
        try:
            _, login, uid = _login_and_id(cfg)
        except Exception as e:
            log("获取 GitHub 身份失败（将继续用本地身份提交）:", e)
    text, _ = _do_commit(cfg, args, login=login, uid=uid)
    return text


def tool_github_push(cfg, args):
    login = uid = None
    if cfg.get("token"):
        _, login, uid = _login_and_id(cfg)
    tok = cfg.get("token")
    root_input = project_dir(cfg, args)
    if not is_git_repo(root_input):
        raise RuntimeError(f"{root_input} 还不是 git 仓库，请先 github_commit")
    root = git_root(root_input)
    if args.get("force"):
        branch = target_branch(cfg, args)
        repo = target_repo(cfg, args)
        login = login or cfg.get("username")
        push_url = f"https://x-access-token:{urllib.parse.quote(tok, safe='')}@github.com/{login}/{repo}.git"
        rc, out, err = run_git(["push", "--force", push_url, f"HEAD:refs/heads/{branch}"], root, timeout=900, mask=tok)
        if rc != 0:
            raise RuntimeError(f"强制推送失败：\n{(out + err).strip()[:1500]}")
    return _do_push(cfg, args, root, login=login, uid=uid)


def tool_github_commit_and_push(cfg, args):
    _, login, uid = _login_and_id(cfg)
    commit_text, root = _do_commit(cfg, args, login=login, uid=uid)
    if "没有需要提交的改动" in commit_text:
        # 仍然尝试 push（可能之前只提交没推送）
        push_text = _do_push(cfg, args, root, login=login, uid=uid)
        return commit_text + "\n" + push_text
    push_text = _do_push(cfg, args, root, login=login, uid=uid)
    return commit_text + "\n\n" + push_text


# --------------------------------------------------------------------------------------
# MCP 工具定义
# --------------------------------------------------------------------------------------
_COMMON = {
    "project_dir": {"type": "string", "description": "本地项目目录（默认取配置 project_dir，否则 github-mcp 的上一级目录）"},
    "branch": {"type": "string", "description": "分支名（默认取配置 branch，否则 main）"},
    "repo": {"type": "string", "description": "GitHub 仓库名（默认取配置 repo，否则 quickview）"},
}

TOOLS = [
    {
        "name": "github_status",
        "description": "检查 GitHub MCP 配置（token/username/repo 是否就绪、token 是否有效、仓库是否存在）以及本地目录的 git 状态（分支、remote、改动文件、最新提交）。",
        "inputSchema": {
            "type": "object",
            "properties": {"project_dir": _COMMON["project_dir"], "repo": _COMMON["repo"]},
        },
    },
    {
        "name": "github_set_config",
        "description": "保存 GitHub 配置到本机配置文件（%USERPROFILE%\\.github-mcp\\config.json）。可写 token、username、repo、branch、project_dir、author_name、author_email；只更新传入的字段。token 不会在返回中回显。",
        "inputSchema": {
            "type": "object",
            "properties": {
                "token": {"type": "string", "description": "GitHub Personal Access Token（repo 权限）"},
                "username": {"type": "string", "description": "GitHub 用户名"},
                "repo": {"type": "string", "description": "仓库名"},
                "branch": {"type": "string", "description": "默认分支，默认 main"},
                "project_dir": {"type": "string", "description": "要提交的本地项目目录"},
                "author_name": {"type": "string", "description": "git 提交作者名（可选）"},
                "author_email": {"type": "string", "description": "git 提交作者邮箱（可选）"},
            },
        },
    },
    {
        "name": "github_create_repo",
        "description": "在 GitHub 上创建仓库（默认私有）。仓库已存在时直接返回其信息而不是报错。",
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": {"type": "string", "description": "仓库名（默认取参数 repo / 配置 repo，否则 quickview）"},
                "repo": _COMMON["repo"],
                "private": {"type": "boolean", "description": "是否私有，默认 true"},
                "description": {"type": "string", "description": "仓库描述"},
                "owner": {"type": "string", "description": "组织/用户名（默认当前 token 用户）"},
            },
        },
    },
    {
        "name": "github_commit",
        "description": "在本地项目目录初始化 git 仓库（如需要）、写入/合并 .gitignore、git add -A 并 commit。不推送。",
        "inputSchema": {
            "type": "object",
            "properties": {
                "project_dir": _COMMON["project_dir"],
                "message": {"type": "string", "description": "提交信息"},
                "branch": _COMMON["branch"],
                "include_exe": {"type": "boolean", "description": "是否包含 quickview/dist/quickview.exe（默认 true）；false 时写入 .gitignore 排除 dist"},
                "extra_ignore": {"type": "array", "items": {"type": "string"}, "description": "额外要写入 .gitignore 的规则"},
                "author_name": {"type": "string"},
                "author_email": {"type": "string"},
            },
            "required": ["message"],
        },
    },
    {
        "name": "github_push",
        "description": "把本地当前分支推送到配置的 GitHub 仓库（用 token 认证，不把 token 写入 .git/config；origin 保存为不带凭据的 https 地址）。",
        "inputSchema": {
            "type": "object",
            "properties": {
                "project_dir": _COMMON["project_dir"],
                "repo": _COMMON["repo"],
                "branch": _COMMON["branch"],
                "force": {"type": "boolean", "description": "强制推送（慎用，默认 false）"},
            },
        },
    },
    {
        "name": "github_commit_and_push",
        "description": "一步完成：github_commit 后 github_push（等价于依次调用两者）。",
        "inputSchema": {
            "type": "object",
            "properties": {
                "project_dir": _COMMON["project_dir"],
                "repo": _COMMON["repo"],
                "message": {"type": "string", "description": "提交信息"},
                "branch": _COMMON["branch"],
                "include_exe": {"type": "boolean"},
                "extra_ignore": {"type": "array", "items": {"type": "string"}},
                "author_name": {"type": "string"},
                "author_email": {"type": "string"},
                "force": {"type": "boolean"},
            },
            "required": ["message"],
        },
    },
]


def call_tool(name, args):
    cfg = load_config()
    handlers = {
        "github_status": tool_github_status,
        "github_set_config": tool_github_set_config,
        "github_create_repo": tool_github_create_repo,
        "github_commit": tool_github_commit,
        "github_push": tool_github_push,
        "github_commit_and_push": tool_github_commit_and_push,
    }
    fn = handlers.get(name)
    if not fn:
        raise RuntimeError(f"未知工具：{name}")
    return fn(cfg, args or {})


# --------------------------------------------------------------------------------------
# JSON-RPC / MCP 主循环
# --------------------------------------------------------------------------------------
def handle_message(msg):
    """返回响应 dict；通知消息返回 None。"""
    method = msg.get("method")
    mid = msg.get("id")
    params = msg.get("params") or {}

    if method is None:
        return None

    # 通知（没有 id）不回复
    if mid is None and method.startswith("notifications/"):
        return None

    try:
        if method == "initialize":
            proto = params.get("protocolVersion") or DEFAULT_PROTOCOL
            return {
                "jsonrpc": "2.0",
                "id": mid,
                "result": {
                    "protocolVersion": proto,
                    "capabilities": {"tools": {"listChanged": False}},
                    "serverInfo": {"name": SERVER_NAME, "version": SERVER_VERSION},
                    "instructions": (
                        "GitHub 工具：先用 github_status 查看配置，再用 github_create_repo 创建仓库，"
                        "github_commit_and_push 提交并推送当前项目。token 等敏感配置请写入配置文件或环境变量，不要在对话里暴露。"
                    ),
                },
            }
        if method == "ping":
            return {"jsonrpc": "2.0", "id": mid, "result": {}}
        if method == "tools/list":
            return {"jsonrpc": "2.0", "id": mid, "result": {"tools": TOOLS}}
        if method == "resources/list":
            return {"jsonrpc": "2.0", "id": mid, "result": {"resources": []}}
        if method == "prompts/list":
            return {"jsonrpc": "2.0", "id": mid, "result": {"prompts": []}}
        if method == "tools/call":
            name = params.get("name")
            args = params.get("arguments") or {}
            try:
                text = call_tool(name, args)
                return {
                    "jsonrpc": "2.0",
                    "id": mid,
                    "result": {"content": [{"type": "text", "text": text}], "isError": False},
                }
            except Exception as e:
                log(f"tools/call {name} 失败:", repr(e))
                return {
                    "jsonrpc": "2.0",
                    "id": mid,
                    "result": {"content": [{"type": "text", "text": f"错误：{e}"}], "isError": True},
                }
        if mid is None:
            return None
        return {
            "jsonrpc": "2.0",
            "id": mid,
            "error": {"code": -32601, "message": f"Method not found: {method}"},
        }
    except Exception as e:
        log("handle_message 异常:", repr(e))
        if mid is None:
            return None
        return {
            "jsonrpc": "2.0",
            "id": mid,
            "error": {"code": -32603, "message": str(e)},
        }


def write_message(obj):
    data = json.dumps(obj, ensure_ascii=False, separators=(",", ":")).encode("utf-8") + b"\n"
    sys.stdout.buffer.write(data)
    sys.stdout.buffer.flush()


def main():
    # Windows 控制台/管道按字节读写，避免编码问题
    try:
        sys.stdin.reconfigure(encoding="utf-8", errors="replace")
    except Exception:
        pass
    log(f"started pid={os.getpid()} config={config_path()}")
    while True:
        try:
            line = sys.stdin.buffer.readline()
        except Exception as e:
            log("读取 stdin 失败:", e)
            break
        if not line:
            break
        line = line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line.decode("utf-8", "replace"))
        except Exception as e:
            log("JSON 解析失败:", e)
            write_message(
                {"jsonrpc": "2.0", "id": None, "error": {"code": -32700, "message": "Parse error"}}
            )
            continue
        if isinstance(msg, list):  # 批量请求
            out = [r for r in (handle_message(m) for m in msg if isinstance(m, dict)) if r is not None]
            if out:
                write_message(out)
            continue
        if not isinstance(msg, dict):
            continue
        resp = handle_message(msg)
        if resp is not None:
            write_message(resp)


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
