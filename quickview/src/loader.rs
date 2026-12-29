//! 文件加载层：把磁盘上的文件变成可预览的内容模型。
//!
//! · 文档（Word / PowerPoint / Excel / OpenDocument / RTF / EPUB / CSV）→ anydoc 的结构化文档模型
//!   （保留段落样式、标题层级、列表编号、表格结构、内嵌图片），并附带一份 Markdown 供“原文 / 另存 .md / 复制”。
//! · PDF → 保留原始字节，界面用 hayro 按页渲染成图片（保持原版面）；同时尽量提取文字供“原文 / 复制”。
//! · 图片 → 直接解码为 RGBA（过大时等比缩小），按原始像素显示。
//! · Markdown → 轻量解析为排版块；纯文本 / 代码 → 等宽原文。

use std::path::{Path, PathBuf};
use std::time::Instant;

use anydoc::Format;
use anydoc::model::Document;
use hayro::hayro_syntax::Pdf;

pub const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
/// 图片预览的最大边长（超过则等比缩小后再解码为 RGBA，避免占用过多内存）。
pub const MAX_IMAGE_DIM: u32 = 3000;

pub enum DocBody {
    /// anydoc 文档模型（保留样式、列表、表格、图片）
    Rich(Document),
    /// PDF：解析好的文档对象 + 页数（页面由界面按需渲染）
    Pdf { pdf: Pdf, page_count: usize },
    /// 图片：已解码的 RGBA8 像素 + 尺寸
    Image { rgba: Vec<u8>, width: u32, height: u32 },
    /// PPTX：保留原始字节供 pptx 模块按幻灯片画布渲染；text 字段同时保留 anydoc 生成的 Markdown 作为“原文”
    Pptx { bytes: Vec<u8> },
    /// DOCX：保留原始字节供 docx 模块按原生排版渲染（字体/颜色/对齐/缩进/图片尺寸/表格列宽）；text 保留 anydoc 生成的 Markdown
    Docx { bytes: Vec<u8> },
    /// XLSX：保留原始字节供 xlsx 模块按列宽/行高/样式还原工作表网格；text 保留 anydoc 生成的 Markdown
    Xlsx { bytes: Vec<u8> },
    /// Markdown 原文（排版块在界面层解析）
    Markdown(String),
    /// 纯文本 / 代码
    Text(String),
}

pub struct LoadedDoc {
    pub path: Option<PathBuf>,
    pub name: String,
    pub format_label: String,
    pub size_bytes: u64,
    pub elapsed_ms: f64,
    pub body: Option<DocBody>,
    /// 供“原文”视图 / 复制 / 另存 .md 使用的 Markdown 或原始文本
    pub text: Option<String>,
    pub notice: Option<String>,
    pub error: Option<String>,
}

impl LoadedDoc {
    fn fail(
        path: Option<PathBuf>,
        name: String,
        label: &str,
        size_bytes: u64,
        t0: Instant,
        error: String,
    ) -> Self {
        LoadedDoc {
            path,
            name,
            format_label: label.to_string(),
            size_bytes,
            elapsed_ms: elapsed(t0),
            body: None,
            text: None,
            notice: None,
            error: Some(error),
        }
    }

    /// 可用于“原文 / 复制 / 另存”的文本。
    pub fn raw_text(&self) -> Option<&str> {
        if let Some(t) = &self.text {
            return Some(t.as_str());
        }
        match &self.body {
            Some(DocBody::Text(t)) | Some(DocBody::Markdown(t)) => Some(t.as_str()),
            _ => None,
        }
    }

    /// 是否有“排版 / 原文”两种视图可切换。
    pub fn has_raw_view(&self) -> bool {
        matches!(
            self.body,
            Some(DocBody::Rich(_))
                | Some(DocBody::Markdown(_))
                | Some(DocBody::Pdf { .. })
                | Some(DocBody::Pptx { .. })
                | Some(DocBody::Xlsx { .. })
                | Some(DocBody::Docx { .. })
        )
    }
}

pub fn load_path(path: &Path) -> LoadedDoc {
    let t0 = Instant::now();
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            return LoadedDoc::fail(
                Some(path.to_path_buf()),
                name,
                "",
                0,
                t0,
                format!("无法访问文件：{e}"),
            );
        }
    };
    if meta.is_dir() {
        return LoadedDoc::fail(
            Some(path.to_path_buf()),
            name,
            "",
            0,
            t0,
            "这是一个文件夹，请选择具体文件。".to_string(),
        );
    }
    let size = meta.len();
    if size > MAX_FILE_BYTES {
        return LoadedDoc::fail(
            Some(path.to_path_buf()),
            name,
            "",
            size,
            t0,
            format!(
                "文件过大（{:.1} MB），超过 {} MB 的快速预览上限。",
                size as f64 / 1048576.0,
                MAX_FILE_BYTES / 1048576
            ),
        );
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            return LoadedDoc::fail(
                Some(path.to_path_buf()),
                name,
                "",
                size,
                t0,
                format!("读取文件失败：{e}"),
            );
        }
    };
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());

    // 1) 图片：按内容魔数识别（不依赖扩展名）
    if let Some(img_fmt) = detect_image(&bytes) {
        return load_image(path, name, &bytes, img_fmt, ext.as_deref(), size, t0);
    }

    // 2) anydoc 识别的文档格式（PDF 单独处理）
    let anydoc_fmt = Format::from_bytes(&bytes).or_else(|| Format::from_path(path));
    if let Some(fmt) = anydoc_fmt {
        if fmt == Format::Pdf {
            return load_pdf(path, name, bytes, ext.as_deref(), size, t0);
        }
        return load_rich(path, name, &bytes, fmt, ext.as_deref(), size, t0);
    }

    // 3) 纯文本 / 源码 / Markdown
    match decode_text(&bytes) {
        Some((text, enc)) => {
            let label = text_label(ext.as_deref(), enc);
            let (content, truncated) = truncate_utf8(text, MAX_TEXT_BYTES);
            let notice = truncated.then(|| {
                format!(
                    "文件较大，仅显示前 {:.0} MB。",
                    MAX_TEXT_BYTES as f64 / 1048576.0
                )
            });
            let is_md = matches!(
                ext.as_deref(),
                Some("md" | "markdown" | "mdown" | "mkd")
            );
            let (body, text_field) = if is_md {
                (DocBody::Markdown(content.clone()), Some(content))
            } else {
                (DocBody::Text(content), None)
            };
            LoadedDoc {
                path: Some(path.to_path_buf()),
                name,
                format_label: label,
                size_bytes: size,
                elapsed_ms: elapsed(t0),
                body: Some(body),
                text: text_field,
                notice,
                error: None,
            }
        }
        None => LoadedDoc::fail(
            Some(path.to_path_buf()),
            name,
            "",
            size,
            t0,
            "无法识别该文件格式或内容为二进制。QuickView 支持 Office 文档（Word / PowerPoint / Excel）、OpenDocument、RTF、EPUB、CSV、PDF、常见图片（PNG / JPEG / GIF / WebP / BMP / ICO / TIFF），以及纯文本与代码文件。".to_string(),
        ),
    }
}

// ---------------------------------------------------------------------------
// 图片
// ---------------------------------------------------------------------------

fn detect_image(bytes: &[u8]) -> Option<image::ImageFormat> {
    let fmt = image::guess_format(bytes).ok()?;
    matches!(
        fmt,
        image::ImageFormat::Png
            | image::ImageFormat::Jpeg
            | image::ImageFormat::Gif
            | image::ImageFormat::WebP
            | image::ImageFormat::Bmp
            | image::ImageFormat::Ico
            | image::ImageFormat::Tiff
    )
    .then_some(fmt)
}

fn image_format_name(fmt: image::ImageFormat) -> &'static str {
    match fmt {
        image::ImageFormat::Png => "PNG",
        image::ImageFormat::Jpeg => "JPEG",
        image::ImageFormat::Gif => "GIF",
        image::ImageFormat::WebP => "WebP",
        image::ImageFormat::Bmp => "BMP",
        image::ImageFormat::Ico => "ICO",
        image::ImageFormat::Tiff => "TIFF",
        _ => "图片",
    }
}

fn load_image(
    path: &Path,
    name: String,
    bytes: &[u8],
    fmt: image::ImageFormat,
    ext: Option<&str>,
    size: u64,
    t0: Instant,
) -> LoadedDoc {
    let img = match image::load_from_memory_with_format(bytes, fmt) {
        Ok(i) => i,
        Err(e) => {
            return LoadedDoc::fail(
                Some(path.to_path_buf()),
                name,
                &format!("{} 图片", image_format_name(fmt)),
                size,
                t0,
                format!("图片解码失败：{e}"),
            );
        }
    };
    let (w0, h0) = (img.width(), img.height());
    let img = if w0 > MAX_IMAGE_DIM || h0 > MAX_IMAGE_DIM {
        img.thumbnail(MAX_IMAGE_DIM, MAX_IMAGE_DIM)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let (width, height) = (rgba.width(), rgba.height());
    let label = match ext {
        Some(e) if !e.is_empty() => format!("{} 图片 · .{}", image_format_name(fmt), e),
        _ => format!("{} 图片", image_format_name(fmt)),
    };
    let notice = if (width, height) != (w0, h0) {
        Some(format!(
            "原图 {w0}×{h0} 像素较大，已等比缩小为 {width}×{height} 预览（原文件不受影响）。"
        ))
    } else {
        None
    };
    LoadedDoc {
        path: Some(path.to_path_buf()),
        name,
        format_label: label,
        size_bytes: size,
        elapsed_ms: elapsed(t0),
        body: Some(DocBody::Image {
            rgba: rgba.into_raw(),
            width,
            height,
        }),
        text: None,
        notice,
        error: None,
    }
}

// ---------------------------------------------------------------------------
// PDF
// ---------------------------------------------------------------------------

fn load_pdf(
    path: &Path,
    name: String,
    bytes: Vec<u8>,
    ext: Option<&str>,
    size: u64,
    t0: Instant,
) -> LoadedDoc {
    // 先尽量提取文字（供“原文 / 复制 / 另存”）；提取失败不影响按原始版面渲染页面
    let (text, mut notice) = match anydoc::to_markdown_bytes(&bytes, Format::Pdf) {
        Ok(md) if !md.trim().is_empty() => {
            let (md, truncated) = truncate_utf8(md, MAX_OUTPUT_BYTES);
            (
                Some(md),
                truncated.then(|| {
                    format!(
                        "PDF 文字超过 {:.0} MB，仅保留前 {:.0} MB 供原文/复制。",
                        MAX_OUTPUT_BYTES as f64 / 1048576.0,
                        MAX_OUTPUT_BYTES as f64 / 1048576.0
                    )
                }),
            )
        }
        Ok(_) => (None, None),
        Err(anydoc::ConvertError::NeedsOcr { .. }) => (
            None,
            Some("该 PDF 包含扫描/图片页，无法提取文字；已按原始版面渲染页面图片。".to_string()),
        ),
        Err(_) => (None, None),
    };

    let pdf = match Pdf::new(bytes) {
        Ok(p) => p,
        Err(e) => {
            return LoadedDoc::fail(
                Some(path.to_path_buf()),
                name,
                &format_label(Format::Pdf, ext),
                size,
                t0,
                format!("PDF 解析失败：{e}"),
            );
        }
    };
    let page_count = pdf.pages().len();
    if page_count == 0 && notice.is_none() {
        notice = Some("该 PDF 没有页面。".to_string());
    }
    LoadedDoc {
        path: Some(path.to_path_buf()),
        name,
        format_label: format_label(Format::Pdf, ext),
        size_bytes: size,
        elapsed_ms: elapsed(t0),
        body: Some(DocBody::Pdf { pdf, page_count }),
        text,
        notice,
        error: None,
    }
}

// ---------------------------------------------------------------------------
// Office / ODF / RTF / EPUB / CSV：结构化文档模型
// ---------------------------------------------------------------------------

/// xlsx / xlsm 是 zip 包（可走原生网格渲染）；旧版 .xls（OLE）与 .xlsb 仍走 anydoc 结构化渲染。
fn looks_like_xlsx(bytes: &[u8], ext: Option<&str>) -> bool {
    if bytes.len() < 4 || &bytes[..4] != b"PK\x03\x04" {
        return false;
    }
    // CSV 也可能被格式识别成 Excel？这里以 zip 魔数为准，且扩展名非 csv。
    !matches!(ext, Some("csv"))
}

fn load_rich(
    path: &Path,
    name: String,
    bytes: &[u8],
    fmt: Format,
    ext: Option<&str>,
    size: u64,
    t0: Instant,
) -> LoadedDoc {
    let label = format_label(fmt, ext);
    match anydoc::to_document(bytes, fmt) {
        Ok(doc) => {
            let md = anydoc::to_markdown_bytes(bytes, fmt).unwrap_or_default();
            let (md, _) = truncate_utf8(md, MAX_OUTPUT_BYTES);
            let notice = if doc.blocks.is_empty() {
                Some("文档没有可显示的正文内容（可能是空文档或内容全部位于不支持的部件中）。".to_string())
            } else {
                None
            };
            let body = if fmt == Format::Pptx {
                DocBody::Pptx { bytes: bytes.to_vec() }
            } else if fmt == Format::Excel && looks_like_xlsx(bytes, ext) {
                DocBody::Xlsx { bytes: bytes.to_vec() }
            } else if matches!(fmt, Format::Docx) && looks_like_xlsx(bytes, ext) {
                DocBody::Docx { bytes: bytes.to_vec() }
            } else {
                DocBody::Rich(doc)
            };
            LoadedDoc {
                path: Some(path.to_path_buf()),
                name,
                format_label: label,
                size_bytes: size,
                elapsed_ms: elapsed(t0),
                body: Some(body),
                text: Some(md),
                notice,
                error: None,
            }
        }
        Err(err) => LoadedDoc::fail(
            Some(path.to_path_buf()),
            name,
            &label,
            size,
            t0,
            friendly_error(&err),
        ),
    }
}

// ---------------------------------------------------------------------------
// 文本解码
// ---------------------------------------------------------------------------

fn decode_text(bytes: &[u8]) -> Option<(String, &'static str)> {
    if bytes.is_empty() {
        return Some((String::new(), "UTF-8"));
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let s = String::from_utf8_lossy(&bytes[3..]).into_owned();
        return Some((s, "UTF-8"));
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (s, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        return Some((s.into_owned(), "UTF-16 LE"));
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (s, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        return Some((s.into_owned(), "UTF-16 BE"));
    }
    let probe = &bytes[..bytes.len().min(8192)];
    if probe.contains(&0) {
        return None;
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        if looks_textual(s) {
            return Some((s.to_owned(), "UTF-8"));
        }
    }
    // 中文旧编码（GBK / GB18030）
    let (decoded, _, had_errors) = encoding_rs::GB18030.decode(bytes);
    if !had_errors && looks_textual(&decoded) {
        return Some((decoded.into_owned(), "GB18030"));
    }
    None
}

/// 粗略判断一段已解码文本是否像“可读文本”而不是二进制。
fn looks_textual(s: &str) -> bool {
    let mut total = 0usize;
    let mut bad = 0usize;
    for ch in s.chars().take(8192) {
        total += 1;
        let c = ch as u32;
        let is_control = (c < 0x20 && ch != '\n' && ch != '\r' && ch != '\t') || c == 0x7F;
        if is_control {
            bad += 1;
        }
    }
    total == 0 || bad * 100 <= total
}

fn truncate_utf8(mut s: String, max: usize) -> (String, bool) {
    if s.len() <= max {
        return (s, false);
    }
    let mut cut = max;
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    s.truncate(cut);
    (s, true)
}

// ---------------------------------------------------------------------------
// 标签与错误文案
// ---------------------------------------------------------------------------

pub fn format_label(fmt: Format, ext: Option<&str>) -> String {
    let base = match fmt {
        Format::Doc | Format::Docx => "Word 文档",
        Format::Odt => "OpenDocument 文本",
        Format::Pdf => "PDF 文档",
        Format::Ppt | Format::Pptx => "PowerPoint 演示文稿",
        Format::Rtf => "RTF 富文本",
        Format::Epub => "EPUB 电子书",
        Format::Excel => "Excel 工作簿",
        Format::Ods => "OpenDocument 表格",
        Format::Odp => "OpenDocument 演示文稿",
        Format::Csv => "CSV 表格",
    };
    match ext {
        Some(e) if !e.is_empty() => format!("{base} · .{e}"),
        _ => base.to_string(),
    }
}

fn text_label(ext: Option<&str>, enc: &str) -> String {
    let base = match ext {
        Some("md" | "markdown" | "mdown" | "mkd") => "Markdown 文档".to_string(),
        Some("txt" | "text" | "log") => "纯文本".to_string(),
        Some("json") => "JSON 文本".to_string(),
        Some("xml") => "XML 文本".to_string(),
        Some("html" | "htm") => "HTML 文本".to_string(),
        Some("csv") => "CSV 表格".to_string(),
        Some("yaml" | "yml") => "YAML 文本".to_string(),
        Some("toml") => "TOML 文本".to_string(),
        Some("ini" | "cfg" | "conf") => "配置文件".to_string(),
        Some("sql") => "SQL 脚本".to_string(),
        Some("rs") => "Rust 源码".to_string(),
        Some("py") => "Python 源码".to_string(),
        Some("js" | "mjs" | "cjs") => "JavaScript 源码".to_string(),
        Some("ts" | "tsx") => "TypeScript 源码".to_string(),
        Some("jsx") => "JSX 源码".to_string(),
        Some("go") => "Go 源码".to_string(),
        Some("java") => "Java 源码".to_string(),
        Some("c" | "h") => "C 源码".to_string(),
        Some("cpp" | "cc" | "cxx" | "hpp") => "C++ 源码".to_string(),
        Some("cs") => "C# 源码".to_string(),
        Some("php") => "PHP 源码".to_string(),
        Some("rb") => "Ruby 源码".to_string(),
        Some("sh" | "bash") => "Shell 脚本".to_string(),
        Some("ps1") => "PowerShell 脚本".to_string(),
        Some("bat" | "cmd") => "批处理脚本".to_string(),
        Some(e) => format!("{} 文本", e.to_ascii_uppercase()),
        None => "纯文本".to_string(),
    };
    if enc == "UTF-8" {
        base
    } else {
        format!("{base} · {enc}")
    }
}

pub fn friendly_error(err: &anydoc::ConvertError) -> String {
    use anydoc::ConvertError;
    match err {
        ConvertError::Unsupported(msg) => format!("暂不支持该文件格式或内部结构：{msg}"),
        ConvertError::NeedsOcr { pages, page_count } => {
            let shown = pages
                .iter()
                .take(5)
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join("、");
            let more = if pages.len() > 5 { " 等" } else { "" };
            format!(
                "该文件主要是扫描图片/图像内容（共 {page_count} 页，其中第 {shown}{more} 页需要 OCR 才能识别文字），QuickView 不包含 OCR 功能。"
            )
        }
        ConvertError::Malformed { part, detail } => {
            let part = part.as_deref().unwrap_or("文件");
            format!("文件结构损坏，无法解析（{part}）：{detail}")
        }
        ConvertError::Encrypted => "文件已加密，请先解除密码保护后再预览。".to_string(),
        ConvertError::ResourceLimit { limit, detail } => {
            format!("文件内部结构过于复杂，超出解析安全上限（{limit}）：{detail}")
        }
        ConvertError::MissingPart { part } => {
            format!("文件缺少必要部件，可能未保存完整（{part}）。")
        }
        ConvertError::Io(e) => format!("读取文件失败：{e}"),
        other => format!("转换失败：{other}"),
    }
}

fn elapsed(t0: Instant) -> f64 {
    t0.elapsed().as_secs_f64() * 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_on_char_boundary() {
        let (s, cut) = truncate_utf8("你好世界".to_string(), 7);
        assert!(cut);
        assert_eq!(s, "你好");
    }

    #[test]
    fn decodes_gbk_text() {
        let (bytes, _, _) = encoding_rs::GB18030.encode("中文测试");
        let (text, enc) = decode_text(&bytes).unwrap();
        assert_eq!(enc, "GB18030");
        assert_eq!(text, "中文测试");
    }

    #[test]
    fn rejects_binary() {
        assert!(decode_text(&[0, 1, 2, 3, 4]).is_none());
    }
}
