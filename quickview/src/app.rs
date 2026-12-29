use std::path::{Path, PathBuf};
use std::time::Instant;

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Frame, Margin, RichText, Stroke, TextStyle, Ui,
};

use crate::docx::{self, DocxState};
use crate::clipboard;
use crate::images::ImageStore;
use crate::loader::{self, DocBody, LoadedDoc};
use crate::markdown;
use crate::pdf::{self, PdfCache};
use crate::pptx::{self, PptxState};
use crate::render::{self, MarkdownEnv, Palette};
use crate::rich::{self, RichEnv};
use crate::xlsx;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    /// 排版视图：富文档按模型渲染、PDF 按原始页面渲染、图片直接显示、Markdown 排版
    Styled,
    /// 原文视图：anydoc 生成的 Markdown / 提取的 PDF 文字 / Markdown 原文
    Raw,
}

pub struct Document {
    pub doc: LoadedDoc,
    pub mode: ViewMode,
    pub blocks: Vec<markdown::Block>,
    pub images: ImageStore,
    pub pdf: Option<PdfCache>,
    pub pptx: Option<PptxState>,
    pub xlsx: Option<xlsx::XlsxDoc>,
    /// 当前选中的工作表（None = 全部工作表；仅在多工作表时由标签切换）
    pub xlsx_sheet: Option<usize>,
    pub docx: Option<DocxState>,
    pub image_tex: Option<egui::TextureHandle>,
}

pub struct QuickViewApp {
    current: Option<Document>,
    /// 内容缩放（影响正文文字/图片显示大小与 PDF 页面宽度）
    content_zoom: f32,
    toast: Option<(String, Instant)>,
    doc_serial: u64,
    always_on_top: bool,
    /// 常驻后台模式（供资源管理器“空格预览”唤起，隐藏而非退出）
    resident: bool,
    /// 窗口当前是否可见（常驻模式下隐藏时为 false）
    visible: bool,
    last_rect: Option<egui::Rect>,
}

struct HeaderInfo {
    name: String,
    ok: bool,
    label: String,
    size: u64,
    elapsed: f64,
    extra: Option<String>,
    has_raw: bool,
    mode: ViewMode,
    can_copy: bool,
    can_save: bool,
}

enum Action {
    Open,
    Copy,
    Save,
    SetMode(ViewMode),
    Zoom(f32),
    ZoomReset,
    TogglePin,
}

impl QuickViewApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>, resident: bool) -> Self {
        render::install_fonts(&cc.egui_ctx);
        configure_style(&cc.egui_ctx);
        let mut app = Self {
            current: None,
            content_zoom: 1.0,
            toast: None,
            doc_serial: 0,
            always_on_top: false,
            resident,
            visible: !resident,
            last_rect: None,
        };
        if resident {
            // 常驻模式：首帧后立即隐藏窗口，等资源管理器空格键 / 单实例转交唤起
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        if let Some(path) = initial {
            app.open(&cc.egui_ctx, &path);
        }
        app
    }

    fn open(&mut self, ctx: &egui::Context, path: &Path) {
        let loaded = loader::load_path(path);
        let mut blocks = Vec::new();
        let mut pdf_cache = None;
        let mut image_tex = None;
        let mut pptx_state = None;
        let mut pptx_ok = true;
        let mut xlsx_state = None;
        let mut xlsx_ok = true;
        let mut docx_state = None;
        let mut docx_ok = true;
        match &loaded.body {
            Some(DocBody::Markdown(text)) => blocks = markdown::parse_blocks(text),
            Some(DocBody::Pdf { pdf, .. }) => pdf_cache = Some(PdfCache::new(pdf)),
            Some(DocBody::Pptx { bytes }) => match PptxState::new(bytes.clone()) {
                Ok(state) => pptx_state = Some(state),
                Err(_) => pptx_ok = false,
            },
            Some(DocBody::Xlsx { bytes }) => match xlsx::XlsxDoc::parse(bytes) {
                Ok(doc) => xlsx_state = Some(doc),
                Err(_) => xlsx_ok = false,
            },
            Some(DocBody::Docx { bytes }) => match DocxState::new(bytes) {
                Ok(state) => docx_state = Some(state),
                Err(_) => docx_ok = false,
            },
            Some(DocBody::Image {
                rgba,
                width,
                height,
            }) => {
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [*width as usize, *height as usize],
                    rgba,
                );
                image_tex = Some(ctx.load_texture(
                    "qv_document_image",
                    color,
                    egui::TextureOptions::LINEAR,
                ));
            }
            _ => {}
        }
        let mut loaded = loaded;
        if !pptx_ok {
            // 自有画布解析失败：退回 anydoc 的 Markdown 视图或直接报错
            match loaded.text.clone() {
                Some(text) => {
                    blocks = markdown::parse_blocks(&text);
                    loaded.body = Some(DocBody::Markdown(text));
                }
                None => {
                    loaded.error = Some("未能解析该 PPTX 的幻灯片结构。".to_string());
                }
            }
        }
        if !xlsx_ok {
            // 自有工作表解析失败：退回 anydoc 的 Markdown 视图或报错
            match loaded.text.clone() {
                Some(text) => {
                    blocks = markdown::parse_blocks(&text);
                    loaded.body = Some(DocBody::Markdown(text));
                }
                None => {
                    loaded.error = Some("未能解析该 XLSX 的工作表结构。".to_string());
                }
            }
        }
        if !docx_ok {
            // 自有文档解析失败：退回 anydoc 的 Markdown 视图或直接报错
            match loaded.text.clone() {
                Some(text) => {
                    blocks = markdown::parse_blocks(&text);
                    loaded.body = Some(DocBody::Markdown(text));
                }
                None => {
                    loaded.error = Some("未能解析该 DOCX 的文档结构。".to_string());
                }
            }
        }
        let title = format!("QuickView - {}", loaded.name);
        self.current = Some(Document {
            doc: loaded,
            mode: ViewMode::Styled,
            blocks,
            images: ImageStore::new(),
            pdf: pdf_cache,
            pptx: pptx_state,
            xlsx: xlsx_state,
            xlsx_sheet: Some(0),
            docx: docx_state,
            image_tex,
        });
        self.content_zoom = 1.0;
        self.doc_serial = self.doc_serial.wrapping_add(1);
        self.toast = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
    }

    fn pick_and_open(&mut self, ctx: &egui::Context) {
        let mut dialog = rfd::FileDialog::new().set_title("选择要查看的文件");
        if let Some(dir) = self
            .current
            .as_ref()
            .and_then(|c| c.doc.path.as_ref())
            .and_then(|p| p.parent())
        {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.open(ctx, &path);
        }
    }

    fn copy_all(&mut self, ctx: &egui::Context) {
        let msg = {
            let Some(cur) = &self.current else {
                return;
            };
            if cur.doc.error.is_some() {
                return;
            }
            match cur.doc.raw_text() {
                Some(text) => {
                    ctx.copy_text(text.to_string());
                    format!("已复制全部内容到剪贴板（{} 字符）", text.chars().count())
                }
                None => "该文件没有可复制的文本内容".to_string(),
            }
        };
        self.toast = Some((msg, Instant::now()));
    }

    /// 复制当前预览的文件到剪贴板（CF_HDROP，可在资源管理器 Ctrl+V 粘贴）。
    fn copy_file(&mut self, _ctx: &egui::Context) {
        let msg = {
            let Some(cur) = &self.current else {
                return;
            };
            let Some(path) = cur.doc.path.as_ref() else {
                return;
            };
            if clipboard::copy_files(&[path.as_path()]) {
                format!(
                    "已复制文件：{}（可在资源管理器 Ctrl+V 粘贴）",
                    cur.doc.name
                )
            } else {
                "复制失败：无法访问剪贴板".to_string()
            }
        };
        self.toast = Some((msg, Instant::now()));
    }

    /// 复制当前预览文件的完整路径到剪贴板。
    fn copy_path(&mut self, ctx: &egui::Context) {
        let msg = {
            let Some(cur) = &self.current else {
                return;
            };
            let Some(path) = cur.doc.path.as_ref() else {
                return;
            };
            let text = path.display().to_string();
            let ok = clipboard::copy_text(&text);
            if ok {
                // 保持 egui 内部剪贴板状态一致
                ctx.copy_text(text.clone());
                format!("已复制路径：{text}")
            } else {
                "复制失败：无法访问剪贴板".to_string()
            }
        };
        self.toast = Some((msg, Instant::now()));
    }

    fn save_as(&mut self, ctx: &egui::Context) {
        let _ = ctx;
        let (default_name, content) = match &self.current {
            Some(cur) if cur.doc.error.is_none() => match cur.doc.text.as_ref() {
                Some(t) => (default_md_name(&cur.doc.name), t.clone()),
                None => return,
            },
            _ => return,
        };
        let Some(path) = rfd::FileDialog::new()
            .set_title("另存为 Markdown")
            .set_file_name(&default_name)
            .add_filter("Markdown", &["md"])
            .save_file()
        else {
            return;
        };
        let msg = match std::fs::write(&path, content.as_bytes()) {
            Ok(_) => format!("已保存到 {}", path.display()),
            Err(e) => format!("保存失败：{e}"),
        };
        self.toast = Some((msg, Instant::now()));
    }

    fn header_info(&self) -> Option<HeaderInfo> {
        let cur = self.current.as_ref()?;
        let doc = &cur.doc;
        let extra = match &doc.body {
            Some(DocBody::Pdf { page_count, .. }) => Some(format!("{page_count} 页")),
            Some(DocBody::Pptx { .. }) => cur
                .pptx
                .as_ref()
                .map(|p| format!("{} 张幻灯片", p.slide_count())),
            Some(DocBody::Xlsx { .. }) => cur
                .xlsx
                .as_ref()
                .map(|x| format!("{} 个工作表", x.sheet_count())),
            Some(DocBody::Image { width, height, .. }) => Some(format!("{width}×{height}")),
            _ => None,
        };
        Some(HeaderInfo {
            name: doc.name.clone(),
            ok: doc.error.is_none(),
            label: doc.format_label.clone(),
            size: doc.size_bytes,
            elapsed: doc.elapsed_ms,
            extra,
            has_raw: doc.has_raw_view(),
            mode: cur.mode,
            can_copy: doc.raw_text().is_some(),
            can_save: doc.text.is_some(),
        })
    }

    fn top_bar(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
        let ui_scale = ctx.zoom_factor();
        let zoom = self.content_zoom;
        ui.label(
            RichText::new("QuickView")
                .size(15.0 * ui_scale)
                .strong()
                .color(pal.accent),
        );
        let info = self.header_info();
        if let Some(info) = &info {
            ui.label(
                RichText::new("·")
                    .size(14.0 * ui_scale)
                    .color(pal.border),
            );
            ui.label(
                RichText::new(info.name.as_str())
                    .size(15.0 * ui_scale)
                    .strong()
                    .color(pal.strong),
            );
            if info.ok {
                pill(ui, &info.label, pal, ui_scale);
                pill(ui, &human_size(info.size), pal, ui_scale);
                if let Some(extra) = &info.extra {
                    pill(ui, extra, pal, ui_scale);
                }
                pill(ui, &format!("加载 {:.1} ms", info.elapsed), pal, ui_scale);
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let has_doc = info.as_ref().is_some_and(|i| i.ok);
            let can_save = info.as_ref().is_some_and(|i| i.ok && i.can_save);
            let can_copy = info.as_ref().is_some_and(|i| i.ok && i.can_copy);
            let mut action: Option<Action> = None;

            if ui
                .add_enabled(
                    can_save,
                    egui::Button::new(RichText::new("另存 .md").size(14.0 * ui_scale)),
                )
                .clicked()
            {
                action = Some(Action::Save);
            }
            let copy_resp = ui
                .add_enabled(
                    can_copy,
                    egui::Button::new(RichText::new("复制").size(14.0 * ui_scale)),
                )
                .on_hover_text(
                    "复制全部文本内容（Markdown）\nCtrl+C：无文字选区时复制当前预览的文件\nCtrl+Shift+C：复制当前文件路径",
                )
                .on_disabled_hover_text(
                    "该文件没有可复制的文本内容（仍可用 Ctrl+C 复制文件本身）",
                );
            if copy_resp.clicked() {
                action = Some(Action::Copy);
            }
            if ui
                .button(RichText::new("打开…").size(14.0 * ui_scale))
                .clicked()
            {
                action = Some(Action::Open);
            }
            if ui
                .selectable_label(
                    self.always_on_top,
                    RichText::new("置顶").size(14.0 * ui_scale),
                )
                .on_hover_text("窗口保持在其他窗口之上")
                .clicked()
            {
                action = Some(Action::TogglePin);
            }
            if has_doc {
                if let Some(info) = &info {
                    if info.has_raw {
                        let styled = info.mode == ViewMode::Styled;
                        if ui
                            .selectable_label(styled, RichText::new("排版").size(14.0 * ui_scale))
                            .clicked()
                        {
                            action = Some(Action::SetMode(ViewMode::Styled));
                        }
                        if ui
                            .selectable_label(!styled, RichText::new("原文").size(14.0 * ui_scale))
                            .clicked()
                        {
                            action = Some(Action::SetMode(ViewMode::Raw));
                        }
                    }
                }
            }
            if ui
                .add(
                    egui::Button::new(RichText::new("A+").size(13.5 * ui_scale)).frame(false),
                )
                .on_hover_text("放大内容（Ctrl+= / Ctrl+滚轮）")
                .clicked()
            {
                action = Some(Action::Zoom(1.1));
            }
            if ui
                .add(
                    egui::Button::new(RichText::new("A−").size(13.5 * ui_scale)).frame(false),
                )
                .on_hover_text("缩小内容（Ctrl+- / Ctrl+滚轮）")
                .clicked()
            {
                action = Some(Action::Zoom(1.0 / 1.1));
            }
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(format!("{:.0}%", zoom * 100.0)).size(13.0 * ui_scale),
                    )
                    .frame(false),
                )
                .on_hover_text("内容缩放（点击重置为 100%；Ctrl+滚轮 / Ctrl+= / Ctrl+- 调整）")
                .clicked()
            {
                action = Some(Action::ZoomReset);
            }

            match action {
                Some(Action::Open) => self.pick_and_open(ctx),
                Some(Action::Copy) => self.copy_all(ctx),
                Some(Action::Save) => self.save_as(ctx),
                Some(Action::SetMode(m)) => {
                    if let Some(cur) = self.current.as_mut() {
                        cur.mode = m;
                    }
                }
                Some(Action::Zoom(f)) => {
                    self.content_zoom = (self.content_zoom * f).clamp(0.5, 4.0);
                }
                Some(Action::ZoomReset) => self.content_zoom = 1.0,
                Some(Action::TogglePin) => self.toggle_pin(ctx),
                None => {}
            }
        });
    }

    fn status_bar(&self, ui: &mut Ui, pal: &Palette) {
        let ui_scale = ui.ctx().zoom_factor();
        let zoom = self.content_zoom;
        let is_toast = self.toast.is_some();
        let left = if let Some((msg, _)) = &self.toast {
            Some(msg.clone())
        } else {
            self.current.as_ref().map(|c| {
                c.doc
                    .path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| c.doc.name.clone())
            })
        };
        ui.horizontal(|ui| {
            if let Some(left) = left {
                ui.label(
                    RichText::new(left)
                        .size(12.0 * ui_scale)
                        .color(if is_toast { pal.accent } else { pal.muted }),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let hint = format!(
                    "空格/Esc 关闭 · ←/→ 切换 · Enter 打开 · Ctrl+O 打开 · Ctrl+滚轮缩放 {:.0}%",
                    zoom * 100.0
                );
                ui.label(RichText::new(hint).size(12.0 * ui_scale).color(pal.muted));
            });
        });
    }

    fn notices(ui: &mut Ui, doc: &LoadedDoc, pal: &Palette, scale: f32, pad: f32, col_w: f32) {
        if let Some(notice) = &doc.notice {
            ui.horizontal(|ui| {
                ui.add_space(pad);
                Frame::NONE
                    .fill(pal.notice_bg)
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_max_width((col_w - 24.0).max(120.0));
                        ui.label(
                            RichText::new(notice.as_str())
                                .size(13.0 * scale)
                                .color(pal.notice_fg),
                        );
                    });
            });
            ui.add_space(12.0);
        }
    }

    fn render_raw_body(ui: &mut Ui, doc: &LoadedDoc, scale: f32, col_w: f32, pal: &Palette) {
        match doc.raw_text() {
            Some(text) if !text.is_empty() => render::render_raw(ui, text, scale, col_w, pal),
            _ => {
                ui.label(
                    RichText::new("没有可显示的原文。")
                        .size(14.5 * scale)
                        .color(pal.muted),
                );
            }
        }
    }

    fn central(&mut self, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
        let ui_scale = ctx.zoom_factor();
        let zoom = self.content_zoom;
        let text_scale = ui_scale * zoom;

        if self.current.is_none() {
            if Self::welcome(ui, pal, ui_scale) {
                self.pick_and_open(ctx);
            }
            return;
        }
        let err_info = self.current.as_ref().and_then(|c| {
            c.doc.error.as_ref().map(|e| {
                (
                    c.doc.name.clone(),
                    e.clone(),
                    c.doc
                        .path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                    c.doc.format_label.clone(),
                )
            })
        });
        if let Some((name, error, path, label)) = err_info {
            if Self::error_view(ui, pal, ui_scale, &name, &error, &path, &label) {
                self.pick_and_open(ctx);
            }
            return;
        }

        let serial = self.doc_serial;
        let avail_w = ui.available_width();
        let avail_h = ui.available_height();
        let pad = if avail_w > 940.0 {
            ((avail_w - 880.0) / 2.0).max(24.0)
        } else {
            24.0
        };
        let col_w = (avail_w - pad * 2.0).max(200.0);

        let Some(cur) = self.current.as_mut() else {
            return;
        };
        let Document {
            doc,
            mode,
            blocks,
            images,
            pdf,
            pptx,
            xlsx,
            xlsx_sheet,
            docx,
            image_tex,
        } = cur;
        let Some(body) = &doc.body else {
            return;
        };

        match body {
            DocBody::Pptx { .. } => {
                if *mode == ViewMode::Styled {
                    if let Some(state) = pptx.as_mut() {
                        pptx::render_pptx_view(ui, ctx, state, col_w, zoom, ui_scale, pal);
                    }
                } else {
                    let raw = doc.raw_text().map(|s| s.to_string());
                    egui::ScrollArea::vertical()
                        .id_salt(("content", serial))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add_space(18.0);
                            Self::notices(ui, doc, pal, text_scale, pad, col_w);
                            ui.horizontal(|ui| {
                                ui.add_space(pad);
                                ui.vertical(|ui| {
                                    ui.set_max_width(col_w);
                                    match raw.as_deref() {
                                        Some(t) if !t.trim().is_empty() => {
                                            render::render_raw(ui, t, text_scale, col_w, pal)
                                        }
                                        _ => {
                                            ui.label(
                                                RichText::new("该 PPTX 没有可提取的文字。切回“排版”可查看按幻灯片画布渲染的效果。")
                                                    .size(14.5 * text_scale)
                                                    .color(pal.muted),
                                            );
                                        }
                                    }
                                });
                            });
                            ui.add_space(48.0);
                        });
                }
            }
            DocBody::Docx { .. } => {
                if *mode == ViewMode::Styled {
                    egui::ScrollArea::vertical()
                        .id_salt(("content", serial))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            Self::notices(ui, doc, pal, text_scale, pad, col_w);
                            egui::ScrollArea::horizontal()
                                .id_salt(("docx_h", serial))
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.add_space(24.0 * ui_scale);
                                        if let Some(d) = docx.as_mut() {
                                            docx::render_docx_view(
                                                ui, ctx, d, zoom, ui_scale, pal, serial,
                                            );
                                        }
                                    });
                                });
                            ui.add_space(40.0);
                        });
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt(("content", serial))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add_space(18.0);
                            Self::notices(ui, doc, pal, text_scale, pad, col_w);
                            ui.horizontal(|ui| {
                                ui.add_space(pad);
                                ui.vertical(|ui| {
                                    ui.set_max_width(col_w);
                                    match doc.raw_text() {
                                        Some(t) if !t.trim().is_empty() => {
                                            render::render_raw(ui, t, text_scale, col_w, pal)
                                        }
                                        _ => {
                                            ui.label(
                                                RichText::new("该 Word 文档没有可提取的文字。切回“排版”可查看按原生字体 / 对齐 / 图片 / 表格列宽渲染的页面。")
                                                    .size(14.5 * text_scale)
                                                    .color(pal.muted),
                                            );
                                        }
                                    }
                                });
                            });
                            ui.add_space(48.0);
                        });
                }
            }
            DocBody::Xlsx { .. } => {
                if *mode == ViewMode::Styled {
                    if let Some(x) = xlsx.as_ref() {
                        if x.sheet_count() > 1 {
                            xlsx::render_sheet_tabs(ui, x, xlsx_sheet, ui_scale, pal);
                        }
                        egui::ScrollArea::vertical()
                            .id_salt(("content", serial))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                Self::notices(ui, doc, pal, text_scale, pad, col_w);
                                xlsx::render_xlsx_view(
                                    ui, x, zoom, ui_scale, pal, serial, *xlsx_sheet,
                                );
                                ui.add_space(40.0);
                            });
                    }
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt(("content", serial))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add_space(18.0);
                            Self::notices(ui, doc, pal, text_scale, pad, col_w);
                            ui.horizontal(|ui| {
                                ui.add_space(pad);
                                ui.vertical(|ui| {
                                    ui.set_max_width(col_w);
                                    match doc.raw_text() {
                                        Some(t) if !t.trim().is_empty() => {
                                            render::render_raw(ui, t, text_scale, col_w, pal)
                                        }
                                        _ => {
                                            ui.label(
                                                RichText::new("该表格没有可提取的文字。切回“排版”可查看按列宽 / 行高 / 样式还原的工作表网格。")
                                                    .size(14.5 * text_scale)
                                                    .color(pal.muted),
                                            );
                                        }
                                    }
                                });
                            });
                            ui.add_space(48.0);
                        });
                }
            }
            DocBody::Pdf { pdf: hayro_pdf, .. } => {
                if *mode == ViewMode::Styled {
                    if let Some(cache) = pdf.as_mut() {
                        let base_w = col_w.clamp(160.0, 880.0);
                        pdf::render_pdf_view(
                            ui, ctx, hayro_pdf, cache, base_w, zoom, ui_scale, pal,
                        );
                    }
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt(("content", serial))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add_space(18.0);
                            Self::notices(ui, doc, pal, text_scale, pad, col_w);
                            ui.horizontal(|ui| {
                                ui.add_space(pad);
                                ui.vertical(|ui| {
                                    ui.set_max_width(col_w);
                                    match doc.raw_text() {
                                        Some(t) if !t.trim().is_empty() => {
                                            render::render_raw(ui, t, text_scale, col_w, pal)
                                        }
                                        _ => {
                                            ui.label(
                                                RichText::new("该 PDF 没有可提取的文字（可能是扫描件或纯图片 PDF）。切回“排版”可查看按原始版面渲染的页面。")
                                                    .size(14.5 * text_scale)
                                                    .color(pal.muted),
                                            );
                                        }
                                    }
                                });
                            });
                            ui.add_space(48.0);
                        });
                }
            }
            DocBody::Image {
                width,
                height,
                rgba: _,
            } => {
                ui.painter().rect_filled(
                    ui.available_rect_before_wrap(),
                    0,
                    Color32::from_rgb(236, 238, 241),
                );
                let Some(tex) = image_tex.as_ref() else {
                    return;
                };
                let pad_px = 20.0 * ui_scale;
                let avail_w2 = (avail_w - pad_px * 2.0).max(80.0);
                let avail_h2 = (avail_h - pad_px * 2.0 - 22.0 * ui_scale).max(80.0);
                let fit = (avail_w2 / *width as f32)
                    .min(avail_h2 / *height as f32)
                    .min(1.0);
                let s = fit * zoom;
                let size = egui::vec2(
                    (*width as f32 * s).max(32.0),
                    (*height as f32 * s).max(32.0),
                );
                let notice = doc.notice.clone();
                egui::ScrollArea::both()
                    .id_salt(("image_scroll", serial))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(14.0 * ui_scale);
                        if let Some(notice) = &notice {
                            ui.horizontal(|ui| {
                                ui.add_space(20.0 * ui_scale);
                                ui.label(
                                    RichText::new(notice.as_str())
                                        .size(12.5 * ui_scale)
                                        .color(pal.muted),
                                );
                            });
                            ui.add_space(6.0 * ui_scale);
                        }
                        ui.horizontal(|ui| {
                            let center_pad = ((ui.available_width() - size.x) / 2.0).max(20.0);
                            ui.add_space(center_pad);
                            Frame::NONE
                                .fill(Color32::WHITE)
                                .stroke(Stroke::new(1.0, pal.border))
                                .corner_radius(CornerRadius::same(4))
                                .show(ui, |ui| {
                                    ui.add(egui::Image::from_texture(
                                        egui::load::SizedTexture::new(tex.id(), size),
                                    ));
                                });
                        });
                        ui.add_space(20.0 * ui_scale);
                    });
            }
            _ => {
                egui::ScrollArea::vertical()
                    .id_salt(("content", serial))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(18.0);
                        Self::notices(ui, doc, pal, text_scale, pad, col_w);
                        ui.horizontal(|ui| {
                            ui.add_space(pad);
                            ui.vertical(|ui| {
                                ui.set_max_width(col_w);
                                match body {
                                    DocBody::Rich(doc_model) => {
                                        if *mode == ViewMode::Styled {
                                            let mut env = RichEnv::new(
                                                ctx,
                                                pal,
                                                text_scale,
                                                zoom,
                                                images,
                                                doc.path
                                                    .as_deref()
                                                    .and_then(|p| p.parent()),
                                                doc_model,
                                            );
                                            rich::render_document(
                                                ui,
                                                doc_model,
                                                &mut env,
                                                col_w,
                                            );
                                        } else {
                                            Self::render_raw_body(
                                                ui, doc, text_scale, col_w, pal,
                                            );
                                        }
                                    }
                                    DocBody::Markdown(text) => {
                                        if *mode == ViewMode::Styled {
                                            let mut env = MarkdownEnv {
                                                ctx,
                                                pal,
                                                scale: text_scale,
                                                zoom,
                                                images,
                                                base_dir: doc
                                                    .path
                                                    .as_deref()
                                                    .and_then(|p| p.parent()),
                                            };
                                            render::render_markdown(
                                                ui,
                                                blocks,
                                                &mut env,
                                                col_w,
                                            );
                                        } else {
                                            render::render_raw(
                                                ui, text, text_scale, col_w, pal,
                                            );
                                        }
                                    }
                                    DocBody::Text(text) => {
                                        render::render_raw(ui, text, text_scale, col_w, pal);
                                    }
                                    _ => {}
                                }
                            });
                        });
                        ui.add_space(48.0);
                    });
            }
        }
    }

    fn welcome(ui: &mut Ui, pal: &Palette, scale: f32) -> bool {
        let mut open_clicked = false;
        let avail_h = ui.available_height();
        ui.add_space((avail_h * 0.13).max(20.0));
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("QuickView")
                    .size(34.0 * scale)
                    .strong()
                    .color(pal.accent),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new("快速查看文件内容 · 保留原始格式 · 本地处理不上传")
                    .size(15.0 * scale)
                    .color(pal.muted),
            );
            ui.add_space(26.0);
            Frame::NONE
                .fill(Color32::WHITE)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(28, 26))
                .show(ui, |ui| {
                    ui.set_max_width((520.0 * scale).min((ui.available_width() - 40.0).max(200.0)));
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("把文件拖到这里")
                                .size(19.0 * scale)
                                .strong()
                                .color(pal.strong),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("或从资源管理器右键选择“用 QuickView 快速查看”")
                                .size(13.5 * scale)
                                .color(pal.muted),
                        );
                        ui.add_space(16.0);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("选择文件…")
                                        .size(15.0 * scale)
                                        .color(Color32::WHITE),
                                )
                                .fill(pal.accent)
                                .min_size(egui::vec2(150.0 * scale, 36.0 * scale)),
                            )
                            .clicked()
                        {
                            open_clicked = true;
                        }
                    });
                });
            ui.add_space(22.0);
            ui.label(
                RichText::new("支持：Word · PowerPoint · Excel · OpenDocument · RTF · EPUB · CSV · PDF · 常见图片 · Markdown / 文本 / 代码")
                    .size(12.5 * scale)
                    .color(pal.muted),
            );
        });
        open_clicked
    }

    fn error_view(
        ui: &mut Ui,
        pal: &Palette,
        scale: f32,
        name: &str,
        error: &str,
        path: &str,
        label: &str,
    ) -> bool {
        let mut open = false;
        let avail_h = ui.available_height();
        ui.add_space((avail_h * 0.15).max(20.0));
        ui.vertical_centered(|ui| {
            Frame::NONE
                .fill(Color32::WHITE)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(28, 24))
                .show(ui, |ui| {
                    ui.set_max_width((560.0 * scale).min((ui.available_width() - 48.0).max(220.0)));
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(name)
                                .size(18.0 * scale)
                                .strong()
                                .color(pal.strong),
                        );
                        if !label.is_empty() {
                            ui.add_space(4.0);
                            ui.label(RichText::new(label).size(12.5 * scale).color(pal.muted));
                        }
                        ui.add_space(10.0);
                        ui.label(RichText::new(error).size(14.5 * scale).color(pal.text));
                        if !path.is_empty() {
                            ui.add_space(8.0);
                            ui.label(RichText::new(path).size(12.0 * scale).color(pal.muted));
                        }
                        ui.add_space(16.0);
                        if ui
                            .add(egui::Button::new(
                                RichText::new("打开其他文件…").size(14.0 * scale),
                            ))
                            .clicked()
                        {
                            open = true;
                        }
                    });
                });
        });
        open
    }
}

/// 类比 QuickLook 的窗口操作
impl QuickViewApp {
    /// 空格 / Esc：关闭窗口；常驻模式下隐藏到后台
    fn dismiss(&mut self, ctx: &egui::Context) {
        if self.resident {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.visible = false;
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Enter：用系统默认程序打开当前文件
    fn open_externally(&mut self, ctx: &egui::Context) {
        let Some(path) = self.current.as_ref().and_then(|c| c.doc.path.clone()) else {
            return;
        };
        let ok = launch_default_app(&path);
        self.toast = Some((
            if ok {
                format!("已用默认程序打开：{}", path.display())
            } else {
                format!("无法用默认程序打开：{}", path.display())
            },
            Instant::now(),
        ));
        ctx.request_repaint();
    }

    /// 窗口置顶开关
    fn toggle_pin(&mut self, ctx: &egui::Context) {
        self.always_on_top = !self.always_on_top;
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            if self.always_on_top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            },
        ));
    }

    /// ← / →：切换到同目录的上一个 / 下一个可预览文件
    fn step_file(&mut self, ctx: &egui::Context, delta: i32) {
        let Some(cur) = self.current.as_ref().and_then(|c| c.doc.path.clone()) else {
            return;
        };
        let Some(dir) = cur.parent() else {
            return;
        };
        let cur_name = cur.file_name().map(|n| n.to_string_lossy().to_lowercase());
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
            .map(|e| e.path())
            .filter(|p| is_previewable_path(p))
            .collect();
        if files.is_empty() {
            return;
        }
        files.sort_by(|a, b| {
            a.file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .cmp(&b.file_name().map(|n| n.to_string_lossy().to_lowercase()))
        });
        let idx = files.iter().position(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                == cur_name
        });
        let Some(idx) = idx else {
            return;
        };
        let next = idx as i32 + delta;
        if next < 0 || next as usize >= files.len() {
            self.toast = Some((
                if delta < 0 {
                    "已是同目录第一个可预览文件".to_string()
                } else {
                    "已是同目录最后一个可预览文件".to_string()
                },
                Instant::now(),
            ));
            ctx.request_repaint();
            return;
        }
        let p = files[next as usize].clone();
        self.open(ctx, &p);
    }
}

/// 可预览的扩展名（用于 ← / → 切换文件）
fn is_previewable_path(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => matches!(
            ext.to_ascii_lowercase().as_str(),
            "doc" | "docx"
                | "ppt"
                | "pptx"
                | "xlsx"
                | "xlsm"
                | "xls"
                | "xlsb"
                | "odt"
                | "ods"
                | "odp"
                | "rtf"
                | "epub"
                | "csv"
                | "pdf"
                | "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "bmp"
                | "ico"
                | "tif"
                | "tiff"
                | "md"
                | "markdown"
                | "txt"
                | "log"
                | "json"
                | "xml"
                | "yaml"
                | "yml"
                | "toml"
                | "ini"
                | "cfg"
                | "conf"
                | "js"
                | "ts"
                | "tsx"
                | "jsx"
                | "css"
                | "html"
                | "htm"
                | "py"
                | "rs"
                | "go"
                | "c"
                | "h"
                | "cpp"
                | "hpp"
                | "java"
                | "cs"
                | "php"
                | "rb"
                | "sh"
                | "ps1"
                | "sql"
                | "bat"
                | "cmd"
        ),
        None => true,
    }
}

/// 用系统默认程序打开文件（ShellExecuteW "open"）
fn launch_default_app(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let file: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: 传入的是以 NUL 结尾的宽字符串；ShellExecuteW 不要求 COM 初始化。
    let h = unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1, // SW_SHOWNORMAL
        )
    };
    (h as isize) > 32
}

fn window_state_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("quickview").join("window.txt"))
}

fn save_window_bounds(r: egui::Rect) {
    if let Some(p) = window_state_path() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(
            p,
            format!(
                "{:.0} {:.0} {:.0} {:.0}",
                r.min.x,
                r.min.y,
                r.width(),
                r.height()
            ),
        );
    }
}

/// 读取上次退出时保存的窗口位置/尺寸（x, y, w, h）
pub fn load_window_bounds() -> Option<(f32, f32, f32, f32)> {
    let p = window_state_path()?;
    let s = std::fs::read_to_string(p).ok()?;
    let v: Vec<f32> = s
        .split_whitespace()
        .filter_map(|t| t.parse::<f32>().ok())
        .collect();
    if v.len() == 4 && v[2] >= 420.0 && v[3] >= 300.0 && v[2] < 20000.0 && v[3] < 20000.0 {
        Some((v[0], v[1], v[2], v[3]))
    } else {
        None
    }
}

impl eframe::App for QuickViewApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // 资源管理器“空格预览” / 单实例转交的打开请求
        if let Some((path, toggle)) = crate::explorer_watch::take_pending() {
            let same = self
                .current
                .as_ref()
                .and_then(|c| c.doc.path.as_ref())
                .map(|p| same_file(p, &path))
                .unwrap_or(false);
            if toggle && same && self.visible {
                // 再按一次空格：隐藏/关闭当前预览（QuickLook 的切换行为）
                self.dismiss(&ctx);
            } else {
                self.open(&ctx, &path);
                if !self.visible {
                    self.visible = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        }
        // 常驻模式下点击窗口关闭按钮 = 隐藏到后台而不是退出
        if ctx.input(|i| i.viewport().close_requested()) && self.resident {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.visible = false;
        }

        // 拖入文件
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if let Some(p) = dropped.into_iter().next() {
            self.open(&ctx, &p);
        }
        // 快捷键：类比 QuickLook —— 空格 / Esc 关闭，Enter 用默认程序打开，← / → 切换同目录文件
        if ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, egui::Key::Space)
                || i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
        }) {
            self.dismiss(&ctx);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
            self.open_externally(&ctx);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft)) {
            self.step_file(&ctx, -1);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)) {
            self.step_file(&ctx, 1);
        }
        // 复制（类 QuickLook）：
        //   Ctrl+Shift+C → 复制当前文件路径（egui-winit 不会把它转成 Event::Copy，需要看原始按键事件）；
        //   Ctrl+C / Ctrl+Insert → 有文字选区时交给 egui 复制选中文字，否则复制当前预览的文件（CF_HDROP）
        let (copy_evt, path_evt) = ctx.input(|i| {
            (
                i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                i.modifiers.command
                    && i.modifiers.shift
                    && i.key_pressed(egui::Key::C),
            )
        });
        if path_evt {
            self.copy_path(&ctx);
        } else if copy_evt {
            let has_selection = ctx
                .plugin::<egui::text_selection::LabelSelectionState>()
                .lock()
                .has_selection();
            if !has_selection {
                self.copy_file(&ctx);
            }
        }
        // Ctrl 组合键
        let (ctrl_o, ctrl_s, ctrl_plus, ctrl_minus, ctrl_0) = ctx.input(|i| {
            let cmd = i.modifiers.command;
            (
                cmd && i.key_pressed(egui::Key::O),
                cmd && i.key_pressed(egui::Key::S),
                cmd && (i.key_pressed(egui::Key::Equals) || i.key_pressed(egui::Key::Plus)),
                cmd && i.key_pressed(egui::Key::Minus),
                cmd && i.key_pressed(egui::Key::Num0),
            )
        });
        if ctrl_o {
            self.pick_and_open(&ctx);
        }
        if ctrl_s {
            self.save_as(&ctx);
        }
        if ctrl_plus {
            self.content_zoom = (self.content_zoom * 1.1).clamp(0.5, 4.0);
        }
        if ctrl_minus {
            self.content_zoom = (self.content_zoom / 1.1).clamp(0.5, 4.0);
        }
        if ctrl_0 {
            self.content_zoom = 1.0;
        }
        // Ctrl + 鼠标滚轮（或触控板捻合）：按 egui 的 zoom_delta 缩放内容
        // 带 Ctrl 的滚轮已被 egui 从普通滚动中剔除并计入 zoom_delta，不会同时滚动页面
        let wheel_zoom = ctx.input(|i| i.zoom_delta());
        if (wheel_zoom - 1.0).abs() > 0.0005 {
            self.content_zoom = (self.content_zoom * wheel_zoom).clamp(0.5, 4.0);
        }

        let pal = Palette::light();
        let ui_scale = ctx.zoom_factor();
        let top_pad = 9.0 * ui_scale;

        egui::Panel::top("top_bar")
            .frame(
                Frame::NONE
                    .fill(pal.header_bg)
                    .inner_margin(Margin::symmetric(16, 10)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    self.top_bar(ui, &ctx, &pal);
                });
            });
        egui::Panel::bottom("status_bar")
            .frame(
                Frame::NONE
                    .fill(pal.header_bg)
                    .inner_margin(Margin::symmetric(16, 6)),
            )
            .show(ui, |ui| {
                self.status_bar(ui, &pal);
            });
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(pal.bg).inner_margin(Margin::same(0)))
            .show(ui, |ui| {
                self.central(ui, &ctx, &pal);
            });

        let _ = top_pad;

        // 拖放提示遮罩
        if !ctx.input(|i| i.raw.hovered_files.is_empty()) {
            let rect = ctx.content_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("qv_drop_overlay"),
            ));
            painter.rect_filled(
                rect,
                0,
                Color32::from_rgba_unmultiplied(37, 99, 235, 40),
            );
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "松开鼠标即可预览",
                FontId::new(24.0 * ui_scale, render::bold_family()),
                pal.accent,
            );
        }

        // toast 自动消失
        if let Some((_, t)) = &self.toast {
            if t.elapsed().as_secs_f32() > 2.5 {
                self.toast = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
        self.last_rect = ctx.input(|i| i.viewport().outer_rect);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(r) = self.last_rect {
            save_window_bounds(r);
        }
    }
}

fn configure_style(ctx: &egui::Context) {
    let pal = Palette::light();
    ctx.set_theme(egui::ThemePreference::Light);
    let mut visuals = egui::Visuals::light();
    visuals.panel_fill = pal.bg;
    visuals.window_fill = pal.header_bg;
    visuals.extreme_bg_color = Color32::WHITE;
    visuals.faint_bg_color = Color32::from_rgb(244, 245, 247);
    visuals.override_text_color = Some(pal.text);
    visuals.hyperlink_color = pal.accent;
    visuals.selection.bg_fill = Color32::from_rgb(191, 219, 254);
    visuals.selection.stroke = Stroke::new(1.0, pal.accent);
    for w in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(7);
        w.bg_stroke = Stroke::NONE;
        w.fg_stroke = Stroke::new(1.0, pal.text);
    }
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(243, 244, 246);
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(243, 244, 246);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(229, 231, 235);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(229, 231, 235);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(209, 213, 219);
    visuals.widgets.active.bg_fill = Color32::from_rgb(209, 213, 219);
    visuals.widgets.noninteractive.bg_stroke = Stroke::NONE;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, pal.text);
    visuals.window_stroke = Stroke::new(1.0, pal.border);
    visuals.window_corner_radius = CornerRadius::same(10);
    ctx.set_visuals(visuals);

    ctx.all_styles_mut(|style| {
        use TextStyle::*;
        style.text_styles.insert(
            Body,
            FontId::new(16.0, FontFamily::Proportional),
        );
        style
            .text_styles
            .insert(Button, FontId::new(14.5, FontFamily::Proportional));
        style
            .text_styles
            .insert(Small, FontId::new(12.0, FontFamily::Proportional));
        style
            .text_styles
            .insert(Heading, FontId::new(20.0, render::bold_family()));
        style
            .text_styles
            .insert(Monospace, FontId::new(14.5, FontFamily::Monospace));
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    });
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

fn pill(ui: &mut Ui, text: &str, pal: &Palette, scale: f32) {
    Frame::NONE
        .fill(pal.code_bg)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(12.0 * scale).color(pal.muted));
        });
}

fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < KB * KB {
        format!("{:.1} KB", b / KB)
    } else if b < KB * KB * KB {
        format!("{:.2} MB", b / (KB * KB))
    } else {
        format!("{:.2} GB", b / (KB * KB * KB))
    }
}

fn default_md_name(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .map(|s| format!("{}.md", s.to_string_lossy()))
        .unwrap_or_else(|| "output.md".to_string())
}
