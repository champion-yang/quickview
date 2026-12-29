# Windows 上无 MSVC、有 EDR 时构建 Rust GUI 工具

触发：在本工作区（`H:\AI开发工具`，含中文路径）直接 `cargo build` 构建 `quickview`。

症状与处理：

- `linker link.exe not found`：本机无 MSVC Build Tools。安装 rustup 的 `stable-x86_64-pc-windows-gnu` 工具链即可，不装 VS。
- mingw `ld: cannot open output file H:\AI...`：mingw binutils 不能处理含中文的路径。把 `CARGO_TARGET_DIR` 设为纯 ASCII 路径（`%LOCALAPPDATA%\quickview-target`）。
- rustup GNU 工具链只带链接用的 `gcc` 驱动与 `ld`，缺 `as.exe`；`windows-sys` / `parking_lot_core` / `getrandom` 的 `raw-dylib` 需要 `dlltool`+`as`（`dlltool: CreateProcess` / `dlltool.exe: program not found`）。修法：`tools\setup-mingw.ps1` 从 MSYS2 mingw64 仓库拉 `binutils` + `gettext-runtime` + `zlib-ng-compat` + `zstd` + `libiconv` 到 `%LOCALAPPDATA%\quickview-tools\msys-mingw64`，并复制 rustup 自带 `libgcc_s_seh-1.dll` / `libwinpthread-1.dll`，把该 `bin` 目录放在 PATH 最前。
- 用 `rust-lld` 做链接器时：编译成功的 exe 会在数秒内被金山 EDR（`KvEdrScan`/`KvEdrDaemon`）删除（大小 exe 都会）。必须用 mingw gcc 链接。
- 金山 EDR 还会在 CreateProcess 阶段拦截新编译的大体积未签名 exe（`WinError 225 无法成功完成操作，因为文件包含病毒或潜在的垃圾软件`），包括 `cargo test` 生成的测试可执行文件。本机无法关闭（无管理员），只能提示用户把 `dist\quickview.exe` 或目录加入信任区。

验证结论：`build.cmd` 一键完成 release 构建并输出 `dist\quickview.exe`（约 14.9 MB，私有提交内存约 45 MB、工作集约 94 MB）。用户手动从隔离区恢复 / 信任该 exe 后，CLI（`--version/--status/--install/--md` 全部 14 个样例）与 GUI（欢迎页、Markdown 排版、docx、xlsx、错误卡片截图）均已实际运行验证；右键菜单已安装到 HKCU。未完成项：`cargo test` 生成的测试可执行文件仍会被 EDR 拦截，单元测试需在信任区 / 其他机器运行。
