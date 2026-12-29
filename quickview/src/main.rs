//! QuickView —— 本地、低内存的多格式文件快速查看器。
//!
//! GUI 子系统程序：既能双击 / 右键菜单启动窗口，也能在命令行用 `--md` 输出 Markdown。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod clipboard;
mod context_menu;
mod docx;
mod explorer_watch;
mod images;
mod loader;
mod markdown;
mod pdf;
mod pptx;
mod render;
mod rich;
mod xlsx;
mod xml;

use std::path::PathBuf;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn help() -> String {
    format!(
        r#"QuickView {VERSION} — 本地快速查看多种格式文件（低内存、不上传、无需联网）

用法:
  QuickView [文件]          打开图形查看器（可再把其他文件拖进窗口切换）
  QuickView --resident      常驻后台监听：在资源管理器选中文件按空格即弹出预览
  QuickView --md <文件>     在命令行把文件转换为 Markdown 并输出到标准输出
  QuickView --install       把“用 QuickView 快速查看”加入当前用户的右键菜单（无需管理员）
  QuickView --uninstall     移除右键菜单
  QuickView --install-autostart / --uninstall-autostart   开机常驻（空格预览）注册 / 取消
  QuickView --status        查看右键菜单安装状态
  QuickView --help / --version

支持格式:
  文档  Word (.doc/.docx) · PowerPoint (.ppt/.pptx) · Excel (.xlsx/.xls/.xlsb) · OpenDocument (.odt/.ods/.odp)
        RTF · EPUB · CSV · PDF（按原始页面渲染，扫描件也能看）
  图片  PNG · JPEG · GIF · WebP · BMP · ICO · TIFF（按原始像素显示）
  文本  Markdown · TXT / LOG · JSON / YAML / TOML / INI 及常见源码（自动识别 UTF-8 / UTF-16 / GB18030）

预览方式:
  · PowerPoint (.pptx) 原生画布渲染（`src/pptx.rs`）：自己解析 OOXML，按演示文稿页面尺寸与 EMU 坐标绘制每张幻灯片——文本框（字号/粗细/颜色/对齐/行距/项目符号/垂直锚点/多级缩进）、矩形/圆角矩形/椭圆等自带形状（纯色填充与边框）、直线/连接线、内嵌图片、表格（列宽比例/单元格边框/底纹/合并单元格），占位符位置与 slideLayout / slideMaster 继承；“原文”可切换 anydoc 生成的 Markdown。
  · Excel (.xlsx / .xlsm) 原生工作表网格渲染（`src/xlsx.rs`）：按列宽/行高绘制网格，支持合并单元格、单元格填充与四边边框、水平/垂直对齐与缩进、自动换行、粗斜体/下划线/字号/文字颜色，以及常见数字与日期格式（千分位、小数位、百分比、货币、科学计数、y/m/d h:mm:ss）；旧版 .xls/.xlsb 与 CSV 仍走 anydoc 结构化渲染。
  · Word (.docx) 原生版式渲染（`src/docx.rs`）：自己解析 OOXML（document.xml + styles.xml + numbering.xml + theme），按页面尺寸/页边距画白色纸张；支持字体名（宋体/黑体等系统字体回退）、字号、粗/斜/下划线/删除线/文字颜色/高亮底纹、段落对齐与两端对齐、左/右/首行/悬挂缩进、段前段后与行距（倍行距/固定值）、标题样式与大纲级别、多级编号/项目符号、内嵌图片按文档给定宽高、表格（列宽、边框、底纹、合并单元格、单元格对齐）；旧版 .doc 与 OpenDocument / EPUB / RTF / CSV 仍按 `anydoc` 结构化模型绘制：
    保留标题层级、粗体/斜体/删除线/行内代码/链接、列表编号、引用、代码块、表格（表头/合并占位）、内嵌图片、脚注。
  · PDF 用 hayro 渲染每一页的原始版面（按需渲染、限制缓存），而不是转成文本。
  · 图片直接按原始像素解码显示（过大时等比缩小预览）。
  · “原文”视图可切换查看 anydoc 生成的 Markdown / PDF 提取文字，便于复制或另存 .md。

操作（类比 QuickLook）:
  空格 / Esc        关闭预览（--resident 模式下隐藏到后台）
  Enter           用系统默认程序打开当前文件
  ← / →            切换到同目录的上一个 / 下一个可预览文件
  置顶             顶栏“置顶”开关，窗口保持在其他窗口之上
  打开新文件        顶栏“打开…”或 Ctrl+O，或直接把文件拖进窗口
  复制全部内容      顶栏“复制”（复制全文 Markdown 文本）
  复制文件 / 路径    Ctrl+C：有文字选区时复制选中文字；无选区时复制当前预览的文件（可在资源管理器粘贴）
                    Ctrl+Shift+C：复制当前文件完整路径
  另存为            Ctrl+S（另存为 .md）
  排版 / 原文        查看排版渲染效果或 Markdown 原文
  内容缩放          Ctrl+鼠标滚轮、Ctrl + = / - / 0，或顶栏 A+ / A− / 百分比（点击重置）
  窗口位置记忆      退出时自动保存位置/尺寸，下次启动恢复

空格预览（类比 QuickLook）：
  运行 QuickView --install-autostart 后，后台常驻的 QuickView 会在资源管理器里监听空格键：
  选中任意文件按空格 → 立即弹出预览；再次按空格或 Esc → 隐藏回到后台；← / → 可连续切换同目录文件。

说明:
  · Windows 11 的右键菜单项位于“显示更多选项”中；Windows 10 直接显示在一级菜单。
  · 右键菜单写在 HKCU\Software\Classes\*\shell\QuickView，只影响当前用户。
  · 所有转换都在本机内存里完成，文件不会离开这台电脑。"#
    )
}

#[cfg(windows)]
fn attach_parent_console() {
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(
            windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
        );
    }
}

#[cfg(not(windows))]
fn attach_parent_console() {}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let positional: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();

    if has("--help") || has("-h") {
        attach_parent_console();
        println!("{}", help());
        return;
    }
    if has("--version") || has("-V") {
        attach_parent_console();
        println!("QuickView {VERSION}");
        return;
    }
    if has("--install") {
        attach_parent_console();
        match context_menu::install() {
            Ok(()) => println!(
                "已添加右键菜单：“{}”（当前用户）。\nWindows 11 请在“显示更多选项”中查看；Windows 10 直接出现在右键菜单。",
                context_menu::MENU_LABEL
            ),
            Err(e) => {
                eprintln!("安装右键菜单失败：{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if has("--uninstall") {
        attach_parent_console();
        match context_menu::uninstall() {
            Ok(()) => println!("已移除右键菜单。"),
            Err(e) => {
                eprintln!("移除右键菜单失败：{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if has("--status") {
        attach_parent_console();
        match context_menu::status() {
            Ok(Some(cmd)) => println!("右键菜单：已安装\n启动命令：{cmd}"),
            Ok(None) => println!("右键菜单：未安装（运行 `QuickView --install` 安装）"),
            Err(e) => {
                eprintln!("读取注册表失败：{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if has("--install-autostart") {
        attach_parent_console();
        match context_menu::install_autostart() {
            Ok(()) => println!(
                "已设置开机常驻：登录后 QuickView 在后台监听空格键。\n在资源管理器选中文件按空格即可预览，空格 / Esc 关闭。"
            ),
            Err(e) => {
                eprintln!("设置开机常驻失败：{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if has("--uninstall-autostart") {
        attach_parent_console();
        match context_menu::uninstall_autostart() {
            Ok(()) => println!("已取消开机常驻。"),
            Err(e) => {
                eprintln!("取消开机常驻失败：{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if has("--md") {
        attach_parent_console();
        let Some(path) = positional.first() else {
            eprintln!("用法: QuickView --md <文件>");
            std::process::exit(2);
        };
        let doc = loader::load_path(std::path::Path::new(path.as_str()));
        if let Some(err) = &doc.error {
            eprintln!("转换失败：{err}");
            std::process::exit(1);
        }
        let Some(text) = doc.raw_text() else {
            if matches!(doc.body, Some(loader::DocBody::Pdf { .. })) {
                eprintln!("此 PDF 没有可提取的文本（可能是扫描件或仅含图片），请用图形界面查看原始页面渲染。");
            } else {
                eprintln!("该文件没有可转换为 Markdown 的文本内容（图片文件无法转换）。");
            }
            std::process::exit(1);
        };
        use std::io::Write;
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        if out.write_all(text.as_bytes()).is_err() || out.write_all(b"\n").is_err() {
            std::process::exit(1);
        }
        return;
    }

    // GUI 模式：第一个位置参数作为初始文件
    let resident = has("--resident");
    let initial: Option<PathBuf> = positional
        .first()
        .map(|p| std::path::Path::new(p.as_str()).to_path_buf());
    // 单实例：已有 QuickView 在运行 → 把路径转交给它后退出
    if explorer_watch::already_running() {
        explorer_watch::notify_existing(initial.as_deref());
        return;
    }
    if let Err(e) = run_gui(initial, resident) {
        attach_parent_console();
        eprintln!("QuickView 启动失败：{e}");
        std::process::exit(1);
    }
}

fn run_gui(initial: Option<PathBuf>, resident: bool) -> eframe::Result {
    use eframe::egui;
    // 启动资源管理器空格预览监听（全局低级键盘钩子 + 单实例 inbox）
    explorer_watch::spawn();
    let mut viewport = egui::ViewportBuilder::default()
        .with_min_inner_size([560.0, 400.0])
        .with_title("QuickView");
    if let Some((x, y, w, h)) = app::load_window_bounds() {
        viewport = viewport
            .with_position([x, y])
            .with_inner_size([w, h]);
    } else {
        viewport = viewport.with_inner_size([1100.0, 780.0]);
    }
    if resident {
        // 常驻模式：窗口默认隐藏，等资源管理器空格键唤起
        viewport = viewport.with_visible(false);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "QuickView",
        options,
        Box::new(move |cc| Ok(Box::new(app::QuickViewApp::new(cc, initial, resident)))),
    )
}
