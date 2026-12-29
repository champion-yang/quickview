配置好 GitHub 信息（并让 Ally 的 MCP 服务连上 `github-mcp` 后，把下面这句话发给我）：

> 用 github 工具先检查状态：创建仓库 quickview（私有），然后把当前工作区（H:\AI开发工具）里的 QuickView 代码和 dist\quickview.exe 提交并推送到 GitHub（含 .gitignore）。提交信息：Initial commit: QuickView 本地快速文件预览工具（Rust/egui，支持 Word/Excel/PPT/PDF/图片/空格预览）。

工作流对应：`github_status` → `github_create_repo` → `github_commit_and_push`。

如果不想把 exe 提交进仓库：在上面那句话里加上“不要提交 dist 可执行文件（include_exe=false）”。
