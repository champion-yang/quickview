# github-mcp — 给 Ally 用的 GitHub MCP 服务器（stdio）

纯 Python 标准库实现的 MCP（Model Context Protocol）服务器，让 Ally 通过 MCP 工具完成：

- 查看/保存 GitHub 配置与本地 git 状态（`github_status` / `github_set_config`）
- 在 GitHub 创建仓库（`github_create_repo`）
- 初始化本地 git 仓库、写 `.gitignore`、`git add -A`、`git commit`（`github_commit`）
- 用 Token 推送本地提交到 GitHub（`github_push`，不把 Token 写进 `.git/config`）
- 提交 + 推送一步完成（`github_commit_and_push`）

不需要安装任何第三方 Python 包；`git` 用系统已装的 Git for Windows。

## 文件

- `server.py`：MCP 服务器（JSON-RPC 2.0 over stdio；日志写 stderr，stdout 只出协议 JSON）
- `config.example.json`：配置文件示例（不要直接把真 token 提交到仓库）
- `PROMPT.md`：配置好后交给 Ally 的一句话任务说明

## 配置 GitHub 信息（二选一）

**方式 A（推荐）：本地配置文件**

新建 `%USERPROFILE%\.github-mcp\config.json`（或让 Ally 调用 `github_set_config` 写入）：

```json
{
  "token": "ghp_你的PersonalAccessToken",
  "username": "可选，留空自动用 token 登录名"
}
```

- **只需要填 `token`**（唯一必填）。其余都有默认值，可在需要时再覆盖：
  - `repo`：默认 `quickview`；也可每次调用工具时用 `repo` 参数指定；
  - `branch`：默认 `main`；
  - `project_dir`：默认 `github-mcp` 的上一级目录（即工作区根目录 `H:\AI开发工具`，不依赖启动时的当前目录）；
  - `author_name` / `author_email`：可选，提交作者。
- 也可以用环境变量 `GITHUB_MCP_CONFIG` 指定其它配置文件路径。
- `author_name` / `author_email` 留空时，提交作者自动用 GitHub 登录名 + `<id>+<login>@users.noreply.github.com`，不会泄露本机邮箱。
- **Token 权限**：建议用 classic Personal Access Token，勾选 `repo` 权限（要创建仓库/推送私有仓库都需要）；fine-grained token 无法调用 `/user/repos` 创建仓库，需先在网页建好仓库并授予该仓库 Contents 读写权限。

**方式 B：写在 Ally 的 MCP 服务环境变量里**

在 Ally「MCP 服务」新增/编辑该服务时，设置环境变量（效果与配置文件相同，且优先于配置文件）：

```
GITHUB_TOKEN=ghp_xxx
GITHUB_USERNAME=你的GitHub登录名
GITHUB_REPO=quickview
GITHUB_PROJECT_DIR=H:\AI开发工具
```

> 不要把 Token 发到聊天里，也不要提交到仓库。配置文件在用户目录下，不在工作区内。

## 在 Ally 中注册 MCP 服务

Ally「设置 → MCP 服务 → 新增」：

| 项目 | 值 |
| --- | --- |
| 传输方式 | stdio |
| 名称 | github（任意） |
| 命令 | `python` |
| 参数 | `H:\AI开发工具\github-mcp\server.py` |
| 工作目录（可选） | `H:\AI开发工具` |
| 环境变量 | 可不填（用方式 A 的配置文件），或填方式 B 的几个变量 |

保存并连接后，**新建会话**（或成功压缩后）即可看到 `github_status`、`github_create_repo`、`github_commit_and_push` 等工具。

## 工具一览

| 工具 | 作用 | 关键参数 |
| --- | --- | --- |
| `github_status` | 检查配置、token 是否有效、仓库是否存在、本地 git 状态与改动 | `project_dir? repo?` |
| `github_set_config` | 保存配置到 `%USERPROFILE%\.github-mcp\config.json`（只更新传入字段，token 不回显） | `token? username? repo? branch? project_dir? author_name? author_email?` |
| `github_create_repo` | 创建仓库（默认私有；已存在则直接返回信息）；成功后自动把 `repo`/`username` 写回配置 | `name? repo? private? description? owner?` |
| `github_commit` | 初始化仓库（如需）、合并 `.gitignore`、`git add -A`、`git commit` | `message project_dir? include_exe? extra_ignore? author_name? author_email? branch?` |
| `github_push` | 推送当前分支（用 token 认证，origin 保存为不带凭据的 https 地址） | `project_dir? repo? branch? force?` |
| `github_commit_and_push` | 提交并推送一步完成 | 同 `github_commit` + `force?` |

`.gitignore` 默认排除：`.tmp/`、`**/target/`、`__pycache__/`、`*.pyc`、`*.log`、`*.tmp`、IDE/系统文件。
`include_exe` 默认 `true`（会把 `quickview/dist/quickview.exe` 一起提交）；传 `false` 则自动把 `quickview/dist/` 写入 `.gitignore` 排除。

## 典型流程

1. 你配置好 Token（方式 A 或 B）并在 Ally 里连上本 MCP；
2. 对 Ally 说：“用 github 工具检查状态，创建仓库 quickview，然后把当前工作区提交并推送”；
3. Ally 依次调用：`github_status` → `github_create_repo` → `github_commit_and_push`（commit message 例如 “Initial commit: QuickView 本地快速文件预览工具”）。

## 本地自测（不联网）

```powershell
'{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' | python H:\AI开发工具\github-mcp\server.py
```
应输出一行包含 `"serverInfo":{"name":"github-mcp"...}` 的 JSON。

## 说明与限制

- 仓库较大（含 22 MB 的 `dist/quickview.exe`）首次推送可能需要 1–3 分钟（脚本超时设 900 秒）；如想减小仓库体积可让 `include_exe=false` 或改用 GitHub Releases。
- 只支持「一个远端仓库 + 一个本地目录」；不做 PR / Issue / Release / Actions 等操作。
- 无任何自动重试；push 遇到远端非快进会报错并提示（`force=true` 才会强推）。
- `git push` 使用临时 URL 认证，命令行参数在进程列表里短暂可见 token，之后即退出；`.git/config` 中的 `origin` 保持为干净的 `https://github.com/<user>/<repo>.git`。
