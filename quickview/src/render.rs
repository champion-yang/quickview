//! 渲染：低内存的 egui 排版，包含字体装配、轻量 Markdown 排版与纯文本视图。

use std::path::Path;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Frame, Label, Margin, RichText, Stroke,
    TextFormat, Ui,
};
use eframe::egui::text::LayoutJob;

use crate::images::{ImageStore, fit_image_size};
use crate::markdown::{Block, Flags, Span, parse_inline, plain_text};

const CJK: &str = "cjk";
const CJK_BOLD: &str = "cjk_bold";

/// 粗体使用独立的字体族（优先系统微软雅黑 Bold）。
pub fn bold_family() -> FontFamily {
    FontFamily::Name("bold".into())
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub header_bg: Color32,
    pub text: Color32,
    pub strong: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub code_bg: Color32,
    pub inline_code_bg: Color32,
    pub inline_code_fg: Color32,
    pub quote_bg: Color32,
    pub border: Color32,
    pub notice_bg: Color32,
    pub notice_fg: Color32,
}

impl Palette {
    pub const fn light() -> Self {
        Self {
            bg: Color32::from_rgb(250, 250, 249),
            header_bg: Color32::from_rgb(255, 255, 255),
            text: Color32::from_rgb(36, 41, 47),
            strong: Color32::from_rgb(17, 24, 39),
            muted: Color32::from_rgb(107, 114, 128),
            accent: Color32::from_rgb(37, 99, 235),
            code_bg: Color32::from_rgb(243, 244, 246),
            inline_code_bg: Color32::from_rgb(239, 241, 244),
            inline_code_fg: Color32::from_rgb(190, 24, 93),
            quote_bg: Color32::from_rgb(241, 245, 249),
            border: Color32::from_rgb(229, 231, 235),
            notice_bg: Color32::from_rgb(254, 249, 195),
            notice_fg: Color32::from_rgb(113, 63, 18),
        }
    }
}

/// 装载中文显示字体：用内存映射读取系统字体，避免把整份字体复制进私有堆。
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let candidates = [
        "C:/Windows/Fonts/msyh.ttc",
        "C:/Windows/Fonts/Deng.ttf",
        "C:/Windows/Fonts/simhei.ttf",
        "C:/Windows/Fonts/simsun.ttc",
    ];
    let regular = candidates.iter().find_map(|p| load_font_file(p, 0));
    let bold = ["C:/Windows/Fonts/msyhbd.ttc", "C:/Windows/Fonts/Dengb.ttf"]
        .iter()
        .find_map(|p| load_font_file(p, 0));

    let has_regular = regular.is_some();
    if let Some(data) = &regular {
        fonts
            .font_data
            .insert(CJK.to_owned(), Arc::new(data.clone()));
        if let Some(fam) = fonts.families.get_mut(&FontFamily::Proportional) {
            let pos = fam.len().min(1);
            fam.insert(pos, CJK.to_owned());
        }
        if let Some(fam) = fonts.families.get_mut(&FontFamily::Monospace) {
            fam.push(CJK.to_owned());
        }
    }
    // 保证 bold 字体族一定存在：没有粗体字重时退回普通字体列表
    let prop = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let bold_list = match (bold, has_regular) {
        (Some(data), true) => {
            fonts.font_data.insert(CJK_BOLD.to_owned(), Arc::new(data));
            let mut list = vec![CJK_BOLD.to_owned()];
            list.extend(prop.iter().filter(|n| n.as_str() != CJK_BOLD).cloned());
            list
        }
        _ => prop,
    };
    fonts.families.insert(bold_family(), bold_list);
    ctx.set_fonts(fonts);
}

fn load_font_file(path: &str, index: u32) -> Option<egui::FontData> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: 只读映射系统字体文件，映射由 Arc 持有直到字体释放；只读访问不会触发 SIGBUS 写入问题。
    let map = unsafe { memmap2::Mmap::map(&file).ok()? };
    let blob: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(map);
    Some(egui::FontData::from_blob(blob, index))
}

pub fn body_font(scale: f32, size: f32) -> FontId {
    FontId::new(size * scale, FontFamily::Proportional)
}

pub fn bold_font(scale: f32, size: f32) -> FontId {
    FontId::new(size * scale, bold_family())
}

pub fn mono_font(scale: f32, size: f32) -> FontId {
    FontId::new(size * scale, FontFamily::Monospace)
}

fn span_format(
    span: &Span,
    base_size: f32,
    scale: f32,
    pal: &Palette,
    bold_all: bool,
    italic_all: bool,
    tint: Option<Color32>,
) -> TextFormat {
    let f: Flags = span.flags;
    let size = if f.code { base_size * 0.9 } else { base_size };
    let font_id = if f.code {
        mono_font(scale, size)
    } else if f.bold || bold_all {
        bold_font(scale, size)
    } else {
        body_font(scale, size)
    };
    let color = if let Some(t) = tint {
        t
    } else if f.code {
        pal.inline_code_fg
    } else if f.link {
        pal.accent
    } else if f.bold || bold_all {
        pal.strong
    } else {
        pal.text
    };
    TextFormat {
        font_id,
        color,
        background: if f.code {
            pal.inline_code_bg
        } else {
            Color32::TRANSPARENT
        },
        italics: f.italic || italic_all,
        underline: if f.link {
            Stroke::new(1.0, pal.accent)
        } else {
            Stroke::NONE
        },
        strikethrough: if f.strike {
            Stroke::new(1.0, pal.muted)
        } else {
            Stroke::NONE
        },
        line_height: Some(size * scale * 1.55),
        ..Default::default()
    }
}

fn spans_job(
    spans: &[Span],
    base_size: f32,
    scale: f32,
    pal: &Palette,
    wrap: f32,
    bold_all: bool,
    italic_all: bool,
    tint: Option<Color32>,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap.max(80.0);
    for sp in spans {
        let fmt = span_format(sp, base_size, scale, pal, bold_all, italic_all, tint);
        job.append(&sp.text, 0.0, fmt);
    }
    job
}

/// Markdown 排版所需的图片与缩放环境。
pub struct MarkdownEnv<'a> {
    pub ctx: &'a egui::Context,
    pub pal: &'a Palette,
    pub scale: f32,
    /// 内容缩放（影响图片宽度）
    pub zoom: f32,
    pub images: &'a mut ImageStore,
    pub base_dir: Option<&'a Path>,
}

/// 渲染 Markdown 块序列。`width` 为正文列宽（逻辑像素）。
pub fn render_markdown(ui: &mut Ui, blocks: &[Block], env: &mut MarkdownEnv, width: f32) {
    let scale = env.scale;
    let pal = env.pal;
    ui.spacing_mut().item_spacing.y = 0.0;
    let wrap = width.max(120.0);
    for (idx, block) in blocks.iter().enumerate() {
        match block {
            Block::Heading { level, text } => {
                let lvl = (*level).clamp(1, 6);
                let size = match lvl {
                    1 => 27.0,
                    2 => 22.0,
                    3 => 18.5,
                    4 => 16.5,
                    _ => 15.5,
                };
                let before = match lvl {
                    1 => 10.0,
                    2 => 16.0,
                    3 => 14.0,
                    _ => 11.0,
                };
                if idx > 0 {
                    ui.add_space(before * scale);
                }
                let spans = parse_inline(text);
                let job = spans_job(&spans, size, scale, pal, wrap, true, false, None);
                ui.add(Label::new(job).selectable(true));
                if lvl <= 2 {
                    ui.add_space(6.0 * scale);
                    let rect = ui.available_rect_before_wrap();
                    let y = rect.top();
                    ui.painter()
                        .hline(rect.x_range(), y, Stroke::new(1.0, pal.border));
                    ui.add_space(7.0 * scale);
                } else {
                    ui.add_space(4.0 * scale);
                }
            }
            Block::Paragraph { text } => {
                let spans = parse_inline(text);
                let job = spans_job(&spans, 16.0, scale, pal, wrap, false, false, None);
                ui.add(Label::new(job).selectable(true));
                ui.add_space(10.0 * scale);
            }
            Block::Code { lang, code } => {
                render_code_block(ui, lang, code, scale, wrap, pal);
                ui.add_space(10.0 * scale);
            }
            Block::ListItem { indent, marker, text } => {
                let spans = parse_inline(text);
                let mut job = LayoutJob::default();
                job.wrap.max_width = wrap.max(80.0);
                let prefix = format!("{}{} ", " ".repeat((*indent).min(24)), marker);
                let pfmt = TextFormat {
                    font_id: body_font(scale, 16.0),
                    color: pal.muted,
                    line_height: Some(16.0 * scale * 1.55),
                    ..Default::default()
                };
                job.append(&prefix, 0.0, pfmt);
                for sp in &spans {
                    let fmt = span_format(sp, 16.0, scale, pal, false, false, None);
                    job.append(&sp.text, 0.0, fmt);
                }
                ui.add(Label::new(job).selectable(true));
                ui.add_space(4.0 * scale);
            }
            Block::Quote { text } => {
                let inner_wrap = (wrap - 28.0).max(100.0);
                Frame::NONE
                    .fill(pal.quote_bg)
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_max_width(inner_wrap);
                        let spans = parse_inline(text);
                        let job = spans_job(
                            &spans,
                            15.5,
                            scale,
                            pal,
                            inner_wrap,
                            false,
                            false,
                            Some(pal.muted),
                        );
                        ui.add(Label::new(job).selectable(true));
                    });
                ui.add_space(10.0 * scale);
            }
            Block::Table { rows } => {
                render_table(ui, rows, scale, wrap, pal, idx);
                ui.add_space(10.0 * scale);
            }
            Block::Rule => {
                ui.add_space(8.0 * scale);
                ui.separator();
                ui.add_space(8.0 * scale);
            }
            Block::Image { alt, url } => {
                let ctx = env.ctx;
                let base = env.base_dir;
                let tex = env.images.local_image(ctx, base, url);
                match tex {
                    Some(tex) => {
                        let size = fit_image_size(&tex, wrap, env.zoom, 0.9);
                        ui.add(egui::Image::from_texture(egui::load::SizedTexture::new(
                            tex.id(),
                            size,
                        )));
                        if !alt.trim().is_empty() {
                            ui.add_space(3.0 * scale);
                            ui.label(
                                RichText::new(alt.trim())
                                    .size(12.5 * scale)
                                    .color(pal.muted),
                            );
                        }
                        ui.add_space(10.0 * scale);
                    }
                    None => {
                        let label = if alt.trim().is_empty() {
                            format!("[图片] {url}")
                        } else {
                            format!("[图片：{}] {url}", alt.trim())
                        };
                        let mut job = LayoutJob::default();
                        job.wrap.max_width = wrap;
                        let fmt = TextFormat {
                            font_id: body_font(scale, 14.5),
                            color: pal.muted,
                            italics: true,
                            line_height: Some(14.5 * scale * 1.5),
                            ..Default::default()
                        };
                        job.append(&label, 0.0, fmt);
                        ui.add(Label::new(job).selectable(true));
                        ui.add_space(8.0 * scale);
                    }
                }
            }
        }
    }
}

/// 等宽代码块（Markdown 围栏代码块与富文档的代码块共用）。
pub fn render_code_block(ui: &mut Ui, lang: &str, code: &str, scale: f32, wrap: f32, pal: &Palette) {
    let inner_wrap = (wrap - 24.0).max(100.0);
    Frame::NONE
        .fill(pal.code_bg)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_max_width(inner_wrap);
            if !lang.is_empty() {
                ui.label(RichText::new(lang).size(11.0 * scale).color(pal.muted));
                ui.add_space(2.0);
            }
            let mut job = LayoutJob::default();
            job.wrap.max_width = inner_wrap;
            let fmt = TextFormat {
                font_id: mono_font(scale, 14.0),
                color: pal.text,
                line_height: Some(14.0 * scale * 1.55),
                ..Default::default()
            };
            job.append(code, 0.0, fmt);
            ui.add(Label::new(job).selectable(true));
        });
}

const MAX_TABLE_ROWS: usize = 500;
const MAX_TABLE_COLS: usize = 24;
const MAX_CELL_WIDTH: usize = 36;

fn render_table(
    ui: &mut Ui,
    rows: &[Vec<String>],
    scale: f32,
    wrap: f32,
    pal: &Palette,
    idx: usize,
) {
    if rows.is_empty() {
        return;
    }
    let total_rows = rows.len();
    let total_cols = rows[0].len();
    let cols = total_cols.min(MAX_TABLE_COLS);
    let shown_rows = total_rows.min(MAX_TABLE_ROWS);

    let mut widths = vec![0usize; cols];
    for row in rows.iter().take(shown_rows) {
        for (c, w) in widths.iter_mut().enumerate() {
            let cell = row.get(c).map(|s| plain_text(s)).unwrap_or_default();
            let fitted = fit_cell(&cell);
            *w = (*w).max(display_width(&fitted));
        }
    }

    let mut text = String::new();
    for (r, row) in rows.iter().take(shown_rows).enumerate() {
        text.push('|');
        for (c, w) in widths.iter().enumerate() {
            let cell = row.get(c).map(|s| plain_text(s)).unwrap_or_default();
            let fitted = fit_cell(&cell);
            let pad = w.saturating_sub(display_width(&fitted));
            text.push(' ');
            text.push_str(&fitted);
            for _ in 0..pad {
                text.push(' ');
            }
            text.push_str(" |");
        }
        text.push('\n');
        if r == 0 {
            text.push('|');
            for w in &widths {
                for _ in 0..(w + 2) {
                    text.push('-');
                }
                text.push('|');
            }
            text.push('\n');
        }
    }

    let truncated = shown_rows < total_rows || cols < total_cols;
    let inner_wrap = (wrap - 24.0).max(100.0);
    Frame::NONE
        .fill(pal.code_bg)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_max_width(inner_wrap);
            egui::ScrollArea::horizontal()
                .id_salt(("quickview_table", idx))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut job = LayoutJob::default();
                    job.wrap.max_width = f32::INFINITY;
                    let fmt = TextFormat {
                        font_id: mono_font(scale, 13.5),
                        color: pal.text,
                        line_height: Some(13.5 * scale * 1.55),
                        ..Default::default()
                    };
                    job.append(&text, 0.0, fmt);
                    ui.add(Label::new(job).selectable(true));
                });
            if truncated {
                ui.add_space(4.0);
                let note = format!(
                    "表格较大：共 {total_rows} 行 × {total_cols} 列，仅显示前 {shown_rows} 行 × {cols} 列（可切换“原文”或另存为 .md 查看全部）"
                );
                ui.label(RichText::new(note).size(12.0 * scale).color(pal.muted));
            }
        });
}

fn fit_cell(s: &str) -> String {
    let mut out = String::new();
    let mut w = 0;
    let mut cut = false;
    for ch in s.chars() {
        let cw = char_width(ch);
        if w + cw > MAX_CELL_WIDTH - 1 {
            cut = true;
            break;
        }
        out.push(ch);
        w += cw;
    }
    if cut {
        out.push('…');
    }
    out
}

fn char_width(ch: char) -> usize {
    if ch.is_control() {
        0
    } else if is_wide(ch) {
        2
    } else {
        1
    }
}

fn display_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

fn is_wide(ch: char) -> bool {
    matches!(
        ch,
        '\u{1100}'..='\u{115F}'
            | '\u{2E80}'..='\u{A4CF}'
            | '\u{AC00}'..='\u{D7A3}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FE30}'..='\u{FE4F}'
            | '\u{FF00}'..='\u{FF60}'
            | '\u{FFE0}'..='\u{FFE6}'
            | '\u{20000}'..='\u{3FFFD}'
    )
}

/// 纯文本 / 代码 / Markdown 原文视图。
pub fn render_raw(ui: &mut Ui, content: &str, scale: f32, width: f32, pal: &Palette) {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width.max(120.0);
    let fmt = TextFormat {
        font_id: mono_font(scale, 14.5),
        color: pal.text,
        line_height: Some(14.5 * scale * 1.6),
        ..Default::default()
    };
    job.append(content, 0.0, fmt);
    ui.add(Label::new(job).selectable(true));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_width_counts_cjk_as_two() {
        assert_eq!(display_width("ab"), 2);
        assert_eq!(display_width("中文"), 4);
        assert!(fit_cell(&"字".repeat(100)).chars().count() <= MAX_CELL_WIDTH);
    }
}
