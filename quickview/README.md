# QuickView

本地、低内存的多格式文件快速查看器（Windows）。用 Rust 编写：文档解析基于 [anydoc](https://anydoc.wiki/)（Firecrawl 开源，MIT），界面基于 `eframe` / `egui` 原生绘制，不依赖浏览器内核，文件全程在本机内存中转换，不联网、不上传。

- **仓库地址**：<https://github.com/champion-yang/quickview>
- **克隆**：`git clone https://github.com/champion-yang/quickview.git`
- **直接运行**：`quickview/dist/quickview.exe`（单文件，无需安装）

## 截图

| 欢迎页 | Word（保留原版式渲染） |
| --- | --- |
| ![欢迎页](docs/screenshots/welcome.png) | ![Word 预览](docs/screenshots/word.png) |
| **Excel（工作表网格、列宽/边框/数字格式）** | **PowerPoint（幻灯片画布）** |
| ![Excel 预览](docs/screenshots/excel.png) | ![PowerPoint 预览](docs/screenshots/powerpoint.png) |
| **PDF（原始版面逐页渲染，支持中文）** | **Markdown（本地图片渲染）** |
| ![PDF 预览](docs/screenshots/pdf.png) | ![Markdown 预览](docs/screenshots/markdown.png) |
| **图片直接预览** | **右键菜单 / 空格预览（空间预览）** |
| ![图片预览](docs/screenshots/image.png) | 在资源管理器选中文件按 `空格` 即弹出预览（安装 `--install-autostart` 后常驻监听） |

## 功能

- **右键菜单快速查看**：资源管理器里任意文件 → 右键 → “用 QuickView 快速查看”（Windows 11 位于“显示更多选项”）。
- **多格式支持**
  - 文档：Word（.doc / .docx）、PowerPoint（.ppt / .pptx）、Excel（.xlsx）、OpenDocument（.odt / .ods / .odp）、RTF、EPUB、CSV、PDF（按原始页面渲染，扫描件也能看）
  - 图片：PNG、JPEG、GIF、WebP、BMP、ICO、TIFF（按原始像素解码显示）
  - 文本：Markdown、TXT / LOG、JSON / YAML / TOML / INI 及常见源码文件，自动识别 UTF-8 / UTF-16 / GB18030
- **保留原有格式的预览**（不是一律转成 Markdown 看）
  - **PowerPoint（.pptx）按幻灯片画布渲染**（`src/pptx.rs`，自研 OOXML 解析）：按演示文稿页面宽高比逐张生成画布，按 EMU 坐标绘制文本框（字号、粗细、颜色、对齐、行距、项目符号、垂直锚点、多级缩进）、矩形 / 圆角矩形 / 椭圆等形状（纯色填充与边框）、直线 / 连接线、内嵌图片、表格（列宽比例、边框、底纹、合并单元格）；占位符位置从 slideLayout / slideMaster 继承；顶栏显示“N 张幻灯片”，缩放支持画布等比放大
  - **Excel（.xlsx / .xlsm）按工作表网格渲染**（`src/xlsx.rs`，自研 OOXML 解析）：按列宽（字符宽→像素）/ 行高逐工作表绘制网格，支持合并单元格、单元格填充色与四边边框（样式/颜色）、水平（左/中/右）与垂直（上/中/下）对齐、缩进、自动换行、粗斜体/下划线/字号/文字颜色，以及常见数字与日期格式（千分位、小数位、百分比、货币前缀/后缀、科学计数、y/m/d h:mm:ss，含 1900 闰年偏移）；每个工作表带标题与行列数，横向滚动；旧版 .xls / .xlsb 与 CSV 仍走 anydoc 结构化渲染
  - **Word（.docx）按文档版式渲染**（`src/docx.rs`，自研 OOXML 解析）：按页面尺寸与页边距画出白色纸张；支持字体名（宋体/黑体等系统字体回退与等宽字体）、字号、粗 / 斜 / 下划线 / 删除线、文字颜色与高亮底纹、段落对齐（左/中/右/两端对齐）、左/右/首行/悬挂缩进、段前段后间距与行距（倍行距 / 固定值）、标题样式与大纲级别、多级编号与项目符号（numbering.xml）、内嵌图片按文档给定宽高、表格（列宽、边框、底纹、合并单元格、单元格内对齐）；顶栏显示“Word 文档 · .docx”；旧版 .doc、OpenDocument / EPUB / RTF / CSV 仍走 `anydoc` 结构化模型
  - OpenDocument / EPUB / RTF / CSV 直接按 `anydoc` 的结构化文档模型绘制：标题层级、粗体 / 斜体 / 删除线 / 行内代码 / 链接、列表编号与层级、任务列表、引用、代码块、表格（表头、合并单元格占位）、内嵌图片、脚注、大纲 / 提示框等带样式段落
  - PDF 用纯 Rust 的 [hayro](https://github.com/LaurenzV/hayro) 逐页渲染原始版面（矢量、图片、双栏排版、扫描件），按滚动位置懒渲染并限制纹理缓存；非嵌入中文字体用系统黑体回退
  - 图片文件与文档内嵌图片按原始比例显示（过大时等比缩小预览，原图可“另存 .md”保留转换文本）
  - 顶部“原文”仍可切换查看 anydoc 生成的 Markdown / PDF 提取文字
- **低内存**
  - 单个可执行文件，原生 egui 渲染（OpenGL），无 WebView2 / Electron
  - 系统字体用内存映射（`memmap2`）共享读取，不复制进私有堆
  - 大文件保护：普通文件上限 128 MB，纯文本预览上限 2 MB，文档转换结果预览上限 4 MB，表格仅渲染可见区域并在 500 行 × 24 列处截断
- **查看体验**
  - Markdown 排版视图（标题、段落、粗体 / 斜体 / 行内代码 / 链接 / 删除线、列表与任务列表、引用、表格、代码块、分隔线、相对路径图片）与原文视图一键切换
  - 拖入文件切换、Ctrl+O 打开、Ctrl+S 另存；**Ctrl + 鼠标滚轮**（或顶栏 A+ / A− / 百分比、Ctrl + = / - / 0）缩放预览内容
  - 顶栏显示格式、大小、转换耗时；状态栏显示完整路径
  - 纯文本 / 代码文件按等宽排版显示
- **命令行**：`QuickView --md <文件>` 把支持文本转换的文件转成 Markdown 输出到标准输出（图片文件没有文本内容，会报错退出）

## 下载

- **GitHub Releases（推荐）**：<https://github.com/champion-yang/quickview/releases/latest>
  - v0.1.0 直接下载：<https://github.com/champion-yang/quickview/releases/download/v0.1.0/quickview.exe>
  - SHA-256：`74e137522a353c988ff3dd7b127437871d1116b75c356ebdb324e36627e2f656`
- 或者直接用仓库里的 `quickview/dist/quickview.exe`（与 Release 附件为同一构建产物）
- 系统要求：Windows 10 / 11（x64），单文件、免安装、无需 WebView2 或 .NET 运行时

第一次使用：

```bat
quickview.exe --install             :: 安装右键菜单“用 QuickView 快速查看”
quickview.exe --install-autostart   :: 开机常驻，资源管理器选中文件按空格即可预览
```

## 构建

前置：Rust 工具链（rustup），无需 Visual Studio。

```bat
rustup toolchain install stable-x86_64-pc-windows-gnu
powershell -NoProfile -ExecutionPolicy Bypass -File tools\setup-mingw.ps1
build.cmd            :: release 构建并拷贝到 dist\quickview.exe
build.cmd test       :: 运行单元测试
build.cmd check      :: 快速编译检查
```

为什么需要 `setup-mingw.ps1`：rustup 的 GNU 工具链只带“作链接器用”的 gcc 驱动与 ld，不带汇编器 `as.exe`；而 `windows-sys` / `parking_lot_core` / `getrandom` 等 crate 的 `raw-dylib` 链接需要 `dlltool` 生成导入库，`dlltool` 又依赖 `as`。该脚本一次性从 MSYS2 mingw64 仓库下载 `binutils`（以及它需要的 gettext-runtime / zlib-ng-compat / zstd / libiconv）解压到 `%LOCALAPPDATA%\quickview-tools\msys-mingw64`，并补上 rustup 自带的 `libgcc_s_seh-1.dll` / `libwinpthread-1.dll`。

`build.cmd` 做的事情：

1. 把上述 MinGW `as / dlltool` 目录与 rustup 的 mingw gcc/ld 目录加入 `PATH`。
2. 把 `CARGO_TARGET_DIR` 设为纯 ASCII 路径（`%LOCALAPPDATA%\quickview-target`），因为 mingw binutils 打不开含中文的工作区路径。

若系统已安装 MinGW-w64（`as.exe`、`x86_64-w64-mingw32-gcc.exe` 在 `PATH` 中），也可以直接 `cargo +stable-x86_64-pc-windows-gnu build --release`；装有 MSVC Build Tools 时直接 `cargo build --release` 即可。

产物：`dist/quickview.exe`（发布配置开启了 LTO / strip / panic=abort 以缩小体积）。

## 安装右键菜单

```bash
quickview.exe --install     # 写入 HKCU\Software\Classes\*\shell\QuickView，无需管理员
quickview.exe --status      # 查看是否已安装
quickview.exe --uninstall   # 移除
```

右键菜单写入 `HKEY_CURRENT_USER`，只影响当前用户；Windows 11 中位于“显示更多选项”，Windows 10 直接显示在一级右键菜单。移动 exe 位置后重新执行 `--install` 即可更新路径。

## 使用

```
QuickView [文件]              打开图形查看器（已有常驻/窗口实例时直接转交给它）
QuickView --md <文件>         输出 Markdown 到标准输出
QuickView --resident          常驻后台：在资源管理器选中文件按空格即弹出预览
QuickView --install-autostart 开机自动常驻（写入 HKCU\...\Run，无需管理员）
QuickView --uninstall-autostart 取消开机常驻
QuickView --install / --uninstall / --status  右键菜单（“用 QuickView 快速查看”）
QuickView --help / --version
```

### 类 QuickLook 的操作

- **空格预览**：先执行一次 `QuickView --install-autostart`（或手动 `QuickView --resident`），之后在资源管理器（或桌面）选中单个文件按 **空格** → QuickView 立刻弹出并显示预览；再按空格或 **Esc** → 隐藏回后台（常驻模式不退出）。
- 监听通过全局低级键盘钩子 + `IShellWindows` 完成：只在**前台窗口是资源管理器且恰好选中了 1 个文件**时接管空格，其它情况不干扰；当前台窗口就是 QuickView 自身时，空格 / Esc 直接关闭预览。
- **单实例**：无论何时再次启动 `QuickView <文件>`（资源管理器双击、右键菜单、命令行）都会把文件转交给已有实例并立即退出，不会开第二个窗口。
- **Enter**：用系统默认程序打开当前文件（相当于 QuickLook 的“打开”）。
- **← / →**：切换到同目录的上一个 / 下一个可预览文件（跳过隐藏文件与不支持格式）。
- **复制**（类 QuickLook）：
  - `Ctrl+C`：预览中选中了文字（如“原文”/纯文本视图里鼠标划选）时复制选中文字；没有文字选区时复制**当前预览的文件**到剪贴板（CF_HDROP，可直接在资源管理器 `Ctrl+V` 粘贴文件）；
  - `Ctrl+Shift+C`：复制当前文件的完整路径；
  - 顶栏“复制”按钮：复制当前文档的全部文本（anydoc 生成的 Markdown）。
- **置顶**：顶栏“置顶”按钮开关窗口总在最前。
- **窗口位置与大小记忆**：关闭时保存，下次打开恢复。
- 其他快捷键：Ctrl+O 打开、Ctrl+S 另存 .md、Ctrl+滚轮 / Ctrl+= / - / 0 内容缩放、拖入文件切换。

## 源码结构

| 文件 | 职责 |
| --- | --- |
| `src/main.rs` | 入口与命令行参数（GUI 子系统 + 附着父控制台输出） |
| `src/loader.rs` | 文件读取、格式识别（图片魔数 / anydoc `Format::from_bytes/from_path`）、转换、编码兜底（UTF-8 / UTF-16 / GB18030）、大小限制与错误文案 |
| `src/rich.rs` | 结构化文档（Word / PPT / Excel / ODT / EPUB / RTF / CSV）的原样式渲染：标题、段落样式、列表、表格、图片、脚注、提示框等 |
| `src/pdf.rs` | PDF 原始页面渲染（hayro + 系统中文字体回退）、懒渲染与纹理缓存 |
| `src/images.rs` | 图片解码与 egui 纹理缓存（文档内嵌图片、本地图片、图片文件） |
| `src/markdown.rs` | 轻量 Markdown 解析（块级 + 内联样式），含单元测试 |
| `src/render.rs` | 字体装配（内存映射系统中文字体）、Markdown / 代码 / 纯文本渲染、表格字符宽度估算与图片显示 |
| `src/app.rs` | egui 界面：顶栏、状态栏、欢迎页、错误卡片、内容区、拖放与快捷键 |
| `src/context_menu.rs` | 右键菜单安装 / 卸载 / 状态（`winreg`） |
| `tests/fixtures/` | 各格式测试样例（由 `tests/make_fixtures.py` 生成） |

## 测试

```bat
build.cmd test
```

单元测试覆盖 Markdown 解析、文本解码（UTF-8 / BOM / GB18030）、UTF-8 边界截断和表格宽度估算。

## 已知限制

- **企业安全软件**：本机实测金山 EDR（`KvEdrScan` / `KvEdrDaemon`）会拦截或删除新编译的未签名 exe：`rust-lld` 链接出的产物数秒内被删，最终 `quickview.exe` 启动时报 `WinError 225`（文件包含病毒或潜在的垃圾软件）并被删除。请把 `dist\quickview.exe` 或项目目录加入信任区后再运行 / 测试；否则需换一台无此类拦截的机器构建与验证。
- PDF 的“原文视图”只在 anydoc 能提取到文本时可用（扫描件没有文本，`.md` 另存也为空文本）；原始页面渲染始终可用。
- 图片文件不参与 `--md` 与“另存 .md”（没有文本内容）；插入到 Markdown 中的远程图片（http）仅显示链接占位文字，不联网下载。
- 每页 PDF 纹理尺寸上限 2600×6000 像素、只缓存最近 6 页，极大页面会按目标宽度缩小渲染以保证低内存。
- `.doc` / `.ppt` / `.xls` 等旧二进制 Office 格式是否可解析取决于 anydoc 自身支持范围。
- Windows 11 新式一级右键菜单需要 MSIX 打包的稀疏包与 COM 处理器，本工具采用注册表 `*\shell` 方式，因此位于“显示更多选项”中。
