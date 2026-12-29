//! 富文档渲染：直接绘制 anydoc 的结构化文档模型（`Document`），不再先转成 Markdown。
//!
//! 保留：标题层级、粗体 / 斜体 / 删除线 / 行内代码 / 链接、列表编号与嵌套、引用块、
//! 代码块、原生表格（表头底色与加粗、合并单元格占位对齐）、内嵌图片（docx/pptx/xlsx/epub…）、
//! 脚注 / 尾注引用、公式源码。

use std::collections::HashMap;
use std::path::Path;

use anydoc::model::{
    Block, CellSlot, Document, ImageSource, Inline, List, MarkerKind, Table, inlines_are_empty,
};
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Color32, CornerRadius, Frame, Label, Margin, RichText, Stroke, TextFormat, Ui,
};

use crate::images::{ImageStore, fit_image_size};
use crate::render::{self, Palette, body_font, bold_font, mono_font};

pub struct RichEnv<'a> {
    pub ctx: &'a egui::Context,
    pub pal: &'a Palette,
    pub scale: f32,
    /// 内容缩放（影响图片显示大小）
    pub zoom: f32,
    pub images: &'a mut ImageStore,
    pub base_dir: Option<&'a Path>,
    note_numbers: HashMap<String, usize>,
    force_bold: bool,
    counter: u32,
}

impl<'a> RichEnv<'a> {
    pub fn new(
        ctx: &'a egui::Context,
        pal: &'a Palette,
        scale: f32,
        zoom: f32,
        images: &'a mut ImageStore,
        base_dir: Option<&'a Path>,
        doc: &Document,
    ) -> Self {
        let note_numbers = doc
            .notes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), i + 1))
            .collect();
        Self {
            ctx,
            pal,
            scale,
            zoom,
            images,
            base_dir,
            note_numbers,
            force_bold: false,
            counter: 0,
        }
    }

    fn next_id(&mut self) -> u32 {
        self.counter += 1;
        self.counter
    }
}

#[derive(Clone, Copy)]
struct SpanStyle {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    link: bool,
}

impl SpanStyle {
    fn plain() -> Self {
        Self {
            bold: false,
            italic: false,
            strike: false,
            code: false,
            link: false,
        }
    }
}

enum FlowItem {
    Text { text: String, style: SpanStyle },
    Image { alt: String, source: ImageSource },
}

pub fn render_document(ui: &mut Ui, doc: &Document, env: &mut RichEnv, wrap: f32) {
    let scale = env.scale;
    let pal = env.pal;
    ui.spacing_mut().item_spacing.y = 0.0;
    render_blocks(ui, &doc.blocks, doc, env, wrap, 0, false);

    if doc.notes.is_empty() {
        return;
    }
    ui.add_space(14.0 * scale);
    ui.separator();
    ui.add_space(8.0 * scale);
    ui.label(
        RichText::new("注释")
            .size(15.0 * scale)
            .strong()
            .color(pal.muted),
    );
    ui.add_space(4.0 * scale);
    for (idx, note) in doc.notes.iter().enumerate() {
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(22.0 * scale, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.label(
                        RichText::new(format!("{}", idx + 1))
                            .size(12.5 * scale)
                            .color(pal.accent),
                    );
                },
            );
            let nw = (wrap - 26.0).max(100.0);
            ui.allocate_ui_with_layout(
                egui::vec2(nw, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_max_width(nw);
                    render_blocks(ui, &note.blocks, doc, env, nw, 0, true);
                },
            );
        });
        ui.add_space(3.0 * scale);
    }
}

fn render_blocks(
    ui: &mut Ui,
    blocks: &[Block],
    doc: &Document,
    env: &mut RichEnv,
    wrap: f32,
    depth: usize,
    compact: bool,
) {
    let scale = env.scale;
    let pal = env.pal;
    for (idx, block) in blocks.iter().enumerate() {
        let first = idx == 0;
        match block {
            Block::Heading { level, content, .. } => {
                let lvl = (*level).clamp(1, 6);
                let (size, before) = if compact {
                    let size = match lvl {
                        1 => 17.0,
                        2 => 16.0,
                        3 => 15.0,
                        _ => 14.5,
                    };
                    (size, if first { 0.0 } else { 8.0 })
                } else {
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
                    (size, if first { 0.0 } else { before })
                };
                if before > 0.0 {
                    ui.add_space(before * scale);
                }
                render_inlines(ui, content, doc, env, size, true, false, None, wrap);
                if lvl <= 2 && !compact {
                    ui.add_space(6.0 * scale);
                    let rect = ui.available_rect_before_wrap();
                    let y = rect.top();
                    ui.painter()
                        .hline(rect.x_range(), y, Stroke::new(1.0, pal.border));
                    ui.add_space(7.0 * scale);
                } else {
                    ui.add_space((if compact { 3.0 } else { 4.0 }) * scale);
                }
            }
            Block::Paragraph(inlines) => {
                if inlines_are_empty(inlines) {
                    if !compact {
                        ui.add_space(5.0 * scale);
                    }
                    continue;
                }
                render_inlines(ui, inlines, doc, env, 16.0, false, false, None, wrap);
                ui.add_space((if compact { 4.0 } else { 10.0 }) * scale);
            }
            Block::List(list) => {
                render_list(ui, list, doc, env, wrap, depth);
                ui.add_space((if compact { 3.0 } else { 6.0 }) * scale);
            }
            Block::Table(table) => {
                render_table(ui, table, doc, env, wrap);
                ui.add_space((if compact { 4.0 } else { 10.0 }) * scale);
            }
            Block::BlockQuote(inner) => {
                let inner_wrap = (wrap - 28.0).max(100.0);
                Frame::NONE
                    .fill(pal.quote_bg)
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_max_width(inner_wrap);
                        render_blocks(ui, inner, doc, env, inner_wrap, depth, true);
                    });
                ui.add_space((if compact { 4.0 } else { 10.0 }) * scale);
            }
            Block::CodeBlock { lang, text } => {
                let lang = lang.as_deref().unwrap_or("");
                render::render_code_block(ui, lang, text, scale, wrap, pal);
                ui.add_space((if compact { 4.0 } else { 10.0 }) * scale);
            }
            Block::Rule => {
                ui.add_space(8.0 * scale);
                ui.separator();
                ui.add_space(8.0 * scale);
            }
            Block::Math(tex) => {
                let inner_wrap = (wrap - 24.0).max(100.0);
                Frame::NONE
                    .fill(pal.code_bg)
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_max_width(inner_wrap);
                        let mut job = LayoutJob::default();
                        job.wrap.max_width = inner_wrap;
                        let fmt = TextFormat {
                            font_id: mono_font(scale, 14.5),
                            color: pal.text,
                            italics: true,
                            line_height: Some(14.5 * scale * 1.55),
                            ..Default::default()
                        };
                        job.append(tex, 0.0, fmt);
                        ui.add(Label::new(job).selectable(true));
                    });
                ui.add_space((if compact { 4.0 } else { 10.0 }) * scale);
            }
        }
    }
}

fn render_list(
    ui: &mut Ui,
    list: &List,
    doc: &Document,
    env: &mut RichEnv,
    wrap: f32,
    depth: usize,
) {
    let scale = env.scale;
    let pal = env.pal;
    for (idx, item) in list.items.iter().enumerate() {
        let n = list.start + idx as u64;
        let marker = match &item.marker_label {
            Some(label) => normalize_marker(label),
            None => match list.marker {
                MarkerKind::Bullet => "•".to_string(),
                kind => kind.label(n),
            },
        };
        let indent = depth.min(6) as f32 * 20.0;
        ui.horizontal_top(|ui| {
            ui.add_space(indent);
            let extra = marker.chars().count().saturating_sub(2) as f32 * 7.5;
            let marker_w = 22.0 * scale + extra * scale;
            ui.allocate_ui_with_layout(
                egui::vec2(marker_w, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let mut job = LayoutJob::default();
                    job.wrap.max_width = marker_w;
                    let fmt = TextFormat {
                        font_id: body_font(scale, 16.0),
                        color: pal.muted,
                        line_height: Some(16.0 * scale * 1.55),
                        ..Default::default()
                    };
                    job.append(&marker, 0.0, fmt);
                    ui.add(Label::new(job).selectable(true));
                },
            );
            let content_w = (wrap - indent - marker_w - 2.0).max(80.0);
            ui.allocate_ui_with_layout(
                egui::vec2(content_w, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_max_width(content_w);
                    render_blocks(ui, &item.blocks, doc, env, content_w, depth + 1, true);
                },
            );
        });
    }
}

fn normalize_marker(label: &str) -> String {
    let t = label.trim();
    if t.is_empty() || t == "-" || t == "*" || t == "+" {
        "•".to_string()
    } else {
        t.to_string()
    }
}

const MAX_TABLE_ROWS: usize = 500;
const MAX_TABLE_COLS: usize = 24;

fn render_table(ui: &mut Ui, table: &Table, doc: &Document, env: &mut RichEnv, wrap: f32) {
    let scale = env.scale;
    let pal = env.pal;
    let grid = &table.grid;
    if grid.is_empty() {
        return;
    }
    let total_rows = grid.len();
    let max_cols = grid.iter().map(|r| r.len()).max().unwrap_or(0);
    if max_cols == 0 {
        return;
    }
    let cols = max_cols.min(MAX_TABLE_COLS);
    let shown_rows = total_rows.min(MAX_TABLE_ROWS);
    let avail = (wrap - 8.0).max(120.0);
    let cell_wrap = if cols <= 1 {
        (avail - 28.0).clamp(160.0, 720.0)
    } else if cols == 2 {
        (avail / 2.0 - 22.0).clamp(110.0, 420.0)
    } else if cols <= 4 {
        (avail / cols as f32 - 18.0).clamp(80.0, 260.0)
    } else {
        150.0
    };
    let id = env.next_id();
    let grid_id = egui::Id::unique(("qv_rich_table", id));
    let scroll_id = egui::Id::unique(("qv_rich_table_scroll", id));
    Frame::NONE
        .fill(Color32::WHITE)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(6))
        .show(ui, |ui| {
            ui.set_max_width(wrap);
            egui::ScrollArea::horizontal()
                .id_salt(scroll_id)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Grid::new(grid_id)
                        .spacing([4.0, 3.0])
                        .striped(false)
                        .show(ui, |ui| {
                            for r in 0..shown_rows {
                                let row = &grid[r];
                                let is_header = r < table.header_rows;
                                let fill = if is_header {
                                    pal.code_bg
                                } else {
                                    Color32::TRANSPARENT
                                };
                                for c in 0..cols {
                                    match row.get(c) {
                                        Some(CellSlot::Origin(cell)) => {
                                            Frame::NONE
                                                .fill(fill)
                                                .corner_radius(CornerRadius::same(3))
                                                .inner_margin(Margin::symmetric(8, 5))
                                                .show(ui, |ui| {
                                                    ui.set_max_width(cell_wrap + 16.0);
                                                    let prev_bold = env.force_bold;
                                                    env.force_bold = prev_bold || is_header;
                                                    if cell.blocks.is_empty() {
                                                        ui.label(
                                                            RichText::new(" ")
                                                                .size(14.0 * scale),
                                                        );
                                                    } else {
                                                        render_blocks(
                                                            ui,
                                                            &cell.blocks,
                                                            doc,
                                                            env,
                                                            cell_wrap,
                                                            0,
                                                            true,
                                                        );
                                                    }
                                                    env.force_bold = prev_bold;
                                                });
                                        }
                                        _ => {
                                            // 合并区域阴影或缺失单元格：占位以保持列对齐
                                            Frame::NONE
                                                .fill(fill)
                                                .corner_radius(CornerRadius::same(3))
                                                .inner_margin(Margin::symmetric(8, 5))
                                                .show(ui, |ui| {
                                                    ui.allocate_exact_size(
                                                        egui::vec2(8.0 * scale, 18.0 * scale),
                                                        egui::Sense::hover(),
                                                    );
                                                });
                                        }
                                    }
                                }
                                ui.end_row();
                            }
                        });
                });
            let truncated = shown_rows < total_rows || cols < max_cols;
            if truncated {
                ui.add_space(4.0);
                let note = format!(
                    "表格较大：共 {total_rows} 行 × {max_cols} 列，仅显示前 {shown_rows} 行 × {cols} 列（可切换“原文”或另存为 .md 导出全部）。"
                );
                ui.label(RichText::new(note).size(12.0 * scale).color(pal.muted));
            }
        });
}

// ---------------------------------------------------------------------------
// 内联内容
// ---------------------------------------------------------------------------

fn flatten(inlines: &[Inline], link: bool, env: &RichEnv, out: &mut Vec<FlowItem>) {
    for inline in inlines {
        match inline {
            Inline::Text { text, style } => out.push(FlowItem::Text {
                text: text.clone(),
                style: SpanStyle {
                    bold: style.bold,
                    italic: style.italic,
                    strike: style.strike,
                    code: style.code,
                    link,
                },
            }),
            Inline::Link { content, .. } => flatten(content, true, env, out),
            Inline::Image { alt, source } => out.push(FlowItem::Image {
                alt: alt.clone(),
                source: source.clone(),
            }),
            Inline::Anchor(_) => {}
            Inline::NoteRef(id) => {
                let n = env.note_numbers.get(id).copied().unwrap_or(0);
                let text = if n > 0 {
                    format!("[{n}]")
                } else {
                    "[注]".to_string()
                };
                out.push(FlowItem::Text {
                    text,
                    style: SpanStyle {
                        link: true,
                        ..SpanStyle::plain()
                    },
                });
            }
            Inline::LineBreak => out.push(FlowItem::Text {
                text: "\n".to_string(),
                style: SpanStyle::plain(),
            }),
            Inline::Math(tex) => out.push(FlowItem::Text {
                text: tex.clone(),
                style: SpanStyle {
                    italic: true,
                    code: true,
                    ..SpanStyle::plain()
                },
            }),
            Inline::Checkbox(checked) => out.push(FlowItem::Text {
                text: if *checked { "√ ".to_string() } else { "□ ".to_string() },
                style: SpanStyle::plain(),
            }),
        }
    }
}

fn text_format(
    st: &SpanStyle,
    base_size: f32,
    env: &RichEnv,
    force_bold: bool,
    force_italic: bool,
    tint: Option<Color32>,
) -> TextFormat {
    let scale = env.scale;
    let pal = env.pal;
    let b = st.bold || force_bold;
    let it = st.italic || force_italic;
    let size = if st.code { base_size * 0.9 } else { base_size };
    let font_id = if st.code {
        mono_font(scale, size)
    } else if b {
        bold_font(scale, size)
    } else {
        body_font(scale, size)
    };
    let color = if let Some(t) = tint {
        t
    } else if st.code {
        pal.inline_code_fg
    } else if st.link {
        pal.accent
    } else if b {
        pal.strong
    } else {
        pal.text
    };
    TextFormat {
        font_id,
        color,
        background: if st.code {
            pal.inline_code_bg
        } else {
            Color32::TRANSPARENT
        },
        italics: it,
        underline: if st.link {
            Stroke::new(1.0, pal.accent)
        } else {
            Stroke::NONE
        },
        strikethrough: if st.strike {
            Stroke::new(1.0, pal.muted)
        } else {
            Stroke::NONE
        },
        line_height: Some(size * scale * 1.55),
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn push_text(
    job: &mut LayoutJob,
    text: &str,
    st: &SpanStyle,
    base_size: f32,
    env: &RichEnv,
    force_bold: bool,
    force_italic: bool,
    tint: Option<Color32>,
) {
    let fmt = text_format(st, base_size, env, force_bold, force_italic, tint);
    job.append(text, 0.0, fmt);
}

#[allow(clippy::too_many_arguments)]
fn render_inlines(
    ui: &mut Ui,
    inlines: &[Inline],
    doc: &Document,
    env: &mut RichEnv,
    base_size: f32,
    force_bold: bool,
    force_italic: bool,
    tint: Option<Color32>,
    wrap: f32,
) {
    let mut items = Vec::new();
    flatten(inlines, false, env, &mut items);
    if items.is_empty() {
        return;
    }
    let force_bold = force_bold || env.force_bold;
    let has_image = items.iter().any(|i| matches!(i, FlowItem::Image { .. }));
    if !has_image {
        let mut job = LayoutJob::default();
        job.wrap.max_width = wrap.max(60.0);
        for item in &items {
            if let FlowItem::Text { text, style } = item {
                push_text(
                    &mut job,
                    text,
                    style,
                    base_size,
                    env,
                    force_bold,
                    force_italic,
                    tint,
                );
            }
        }
        if !job.is_empty() {
            ui.add(Label::new(job).selectable(true));
        }
        return;
    }

    ui.horizontal_wrapped(|ui| {
        let mut job = LayoutJob::default();
        job.wrap.max_width = wrap.max(60.0);
        for item in &items {
            match item {
                FlowItem::Text { text, style } => push_text(
                    &mut job,
                    text,
                    style,
                    base_size,
                    env,
                    force_bold,
                    force_italic,
                    tint,
                ),
                FlowItem::Image { alt, source } => {
                    if !job.is_empty() {
                        ui.add(Label::new(std::mem::take(&mut job)).selectable(true));
                        job.wrap.max_width = wrap.max(60.0);
                    }
                    let ctx = env.ctx;
                    let tex = match source {
                        ImageSource::Asset(id) => env.images.asset(ctx, doc, *id),
                        ImageSource::External(url) => {
                            env.images.local_image(ctx, env.base_dir, url)
                        }
                        ImageSource::Unavailable => None,
                    };
                    match tex {
                        Some(tex) => {
                            let size = fit_image_size(&tex, wrap, env.zoom, 0.82);
                            ui.add(egui::Image::from_texture(egui::load::SizedTexture::new(
                                tex.id(),
                                size,
                            )));
                        }
                        None => {
                            let placeholder = match source {
                                ImageSource::External(u) => format!(
                                    "[图片：{}] {u}",
                                    if alt.is_empty() { "外链" } else { alt.as_str() }
                                ),
                                _ => format!(
                                    "[图片：{}]",
                                    if alt.is_empty() { "无法显示" } else { alt.as_str() }
                                ),
                            };
                            let st = SpanStyle {
                                italic: true,
                                ..SpanStyle::plain()
                            };
                            push_text(
                                &mut job,
                                &placeholder,
                                &st,
                                base_size * 0.9,
                                env,
                                false,
                                false,
                                Some(env.pal.muted),
                            );
                        }
                    }
                }
            }
        }
        if !job.is_empty() {
            ui.add(Label::new(job).selectable(true));
        }
    });
}
