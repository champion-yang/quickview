//! PDF 原始版面预览：用 hayro（纯 Rust 的 PDF 光栅化器）把每页渲染成位图，
//! 按“接近视口的页面才渲染、最多缓存 6 页”的懒加载策略控制内存。
//!
//! 这样 PDF 的版式、字体、矢量图、表格、图片都与原文件一致，而不是转成 Markdown 文本。

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Rect, TextureHandle, TextureOptions, Ui,
};
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_interpret::font::{FontData, FontQuery};
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderSettings, render};

use crate::render::Palette;

/// 最多同时缓存的已渲染页面数（每页纹理约 3–8 MB）
const MAX_CACHED_PAGES: usize = 6;
/// 单页渲染目标宽度（像素）上限
const MAX_PAGE_W_PX: u32 = 2600;
/// 单页渲染目标高度（像素）上限（超长页面自动缩小，避免超出 GPU 纹理上限）
const MAX_PAGE_H_PX: f32 = 6000.0;

struct CachedPage {
    tex: TextureHandle,
    #[allow(dead_code)]
    width_px: u32,
}

pub struct PdfCache {
    sizes: Vec<(f32, f32)>,
    pages: HashMap<(usize, u32), CachedPage>,
    order: Vec<(usize, u32)>,
    settings: InterpreterSettings,
    tex_counter: u64,
}

impl PdfCache {
    pub fn new(pdf: &Pdf) -> Self {
        let sizes: Vec<(f32, f32)> = pdf
            .pages()
            .iter()
            .map(|p| {
                let (w, h) = p.render_dimensions();
                (w.max(1.0), h.max(1.0))
            })
            .collect();
        Self {
            sizes,
            pages: HashMap::new(),
            order: Vec::new(),
            settings: build_settings(),
            tex_counter: 0,
        }
    }

    pub fn page_count(&self) -> usize {
        self.sizes.len()
    }

    pub fn page_size(&self, idx: usize) -> (f32, f32) {
        self.sizes.get(idx).copied().unwrap_or((595.0, 842.0))
    }

    fn touch(&mut self, key: (usize, u32)) {
        self.order.retain(|k| *k != key);
        self.order.push(key);
    }

    fn evict(&mut self) {
        while self.pages.len() > MAX_CACHED_PAGES {
            let Some(oldest) = self.order.first().copied() else {
                break;
            };
            self.order.remove(0);
            self.pages.remove(&oldest);
        }
    }

    /// 取得（必要时渲染）指定页在目标像素宽度下的纹理。
    pub fn texture(
        &mut self,
        ctx: &egui::Context,
        pdf: &Pdf,
        idx: usize,
        target_w_px: u32,
    ) -> Option<TextureHandle> {
        let key = (idx, target_w_px);
        if let Some(cached) = self.pages.get(&key) {
            let tex = cached.tex.clone();
            self.touch(key);
            return Some(tex);
        }
        let page = pdf.pages().get(idx)?;
        let (pw, ph) = self.page_size(idx);
        let mut scale = target_w_px as f32 / pw;
        if ph * scale > MAX_PAGE_H_PX {
            scale = MAX_PAGE_H_PX / ph;
        }
        let pixmap_settings = PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        };
        let cache = hayro::RenderCache::new();
        let render_settings = RenderSettings::default();
        let pixmap = render(page, &cache, &self.settings, &render_settings, &pixmap_settings);
        let (w, h) = (pixmap.width() as usize, pixmap.height() as usize);
        if w == 0 || h == 0 {
            return None;
        }
        // 背景为纯白不透明，预乘 RGBA 与未预乘一致
        let color = egui::ColorImage::from_rgba_unmultiplied([w, h], pixmap.data_as_u8_slice());
        self.tex_counter += 1;
        let tex = ctx.load_texture(
            format!("pdf_{}_{}", idx, self.tex_counter),
            color,
            TextureOptions::LINEAR,
        );
        self.pages.insert(
            key,
            CachedPage {
                tex: tex.clone(),
                width_px: w as u32,
            },
        );
        self.touch(key);
        self.evict();
        Some(tex)
    }
}

/// 构造 PDF 解释器设置：嵌入字体照常使用，未嵌入的标准字体用内置字体，
/// 其它需要回退的字体（尤其是中文 PDF 常见的 Adobe-GB1）用系统黑体兜底。
fn build_settings() -> InterpreterSettings {
    let cjk: Option<FontData> = [
        "C:/Windows/Fonts/simhei.ttf",
        "C:/Windows/Fonts/Deng.ttf",
        "C:/Windows/Fonts/msyh.ttc",
        "C:/Windows/Fonts/simsun.ttc",
    ]
    .iter()
    .find_map(|p| std::fs::read(p).ok())
    .map(|bytes| {
        let data: FontData = Arc::new(bytes);
        data
    });

    InterpreterSettings {
        font_resolver: Arc::new(move |query| match query {
            FontQuery::Standard(s) => Some(s.get_font_data()),
            FontQuery::Fallback(f) => {
                if let Some(cjk) = &cjk {
                    return Some((cjk.clone(), 0));
                }
                Some(f.pick_standard_font().get_font_data())
            }
        }),
        ..Default::default()
    }
}

/// 纵向滚动、按页渲染的 PDF 视图。`col_w` 为可用列宽（点），`content_zoom` 为内容缩放。
#[allow(clippy::too_many_arguments)]
pub fn render_pdf_view(
    ui: &mut Ui,
    ctx: &egui::Context,
    pdf: &Pdf,
    cache: &mut PdfCache,
    col_w: f32,
    content_zoom: f32,
    scale: f32,
    pal: &Palette,
) {
    let page_count = cache.page_count();
    let viewer_bg = Color32::from_rgb(232, 234, 238);
    let bg_rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(bg_rect, 0, viewer_bg);

    if page_count == 0 {
        ui.centered_and_justified(|ui| {
            ui.label(
                egui::RichText::new("该 PDF 没有可显示的页面")
                    .size(15.0 * scale)
                    .color(pal.muted),
            );
        });
        return;
    }

    let gap = 16.0 * scale;
    let top_pad = 22.0 * scale;
    let bottom_pad = 20.0 * scale;
    let base_w = col_w.clamp(160.0, 880.0);

    // 预排：每页的显示宽高与纵向位置（内容坐标系）
    let mut layout: Vec<(f32, f32, f32)> = Vec::with_capacity(page_count);
    let mut y = top_pad;
    for i in 0..page_count {
        let (pw, ph) = cache.page_size(i);
        let w = (base_w * content_zoom).clamp(140.0, base_w * 4.0);
        let h = (w * (ph / pw)).max(40.0);
        layout.push((w, h, y));
        y += h + gap;
    }
    let total_h = y + bottom_pad;
    let widest = layout
        .iter()
        .map(|l| l.0)
        .fold(base_w, f32::max)
        .max(base_w);
    let content_w = widest.max(ui.available_width());

    egui::ScrollArea::both()
        .id_salt("qv_pdf_scroll")
        .auto_shrink([false, false])
        .show_viewport(ui, |ui, viewport| {
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(content_w, total_h.max(viewport.height())),
                egui::Sense::hover(),
            );
            let origin = rect.min;
            let ppp = ctx.pixels_per_point();
            let view_top = viewport.min.y;
            let view_bottom = viewport.max.y;
            let mut rendered = 0;

            for (i, &(w, h, py)) in layout.iter().enumerate() {
                let page_bottom = py + h;
                // 视口 + 半页余量内的页面才渲染
                let near = page_bottom >= view_top - h * 0.35 && py <= view_bottom + h * 0.35;
                if !near {
                    continue;
                }
                let x = origin.x + ((content_w - w) / 2.0).max(0.0);
                let top = origin.y + py;
                let page_rect = Rect::from_min_size(egui::pos2(x, top), egui::vec2(w, h));
                let painter = ui.painter();
                // 页面阴影与白底
                painter.rect_filled(
                    page_rect.expand(2.0),
                    CornerRadius::same(3),
                    Color32::from_rgb(206, 210, 217),
                );
                painter.rect_filled(page_rect, CornerRadius::same(2), Color32::WHITE);

                // 页码（页面上方间隙）
                if rendered < 3 {
                    painter.text(
                        egui::pos2(page_rect.center().x, top - gap * 0.45),
                        Align2::CENTER_CENTER,
                        format!("第 {} / {} 页", i + 1, page_count),
                        FontId::proportional(11.0 * scale),
                        pal.muted,
                    );
                }

                let target_px = ((w * ppp).round() as u32).clamp(160, MAX_PAGE_W_PX);
                // 对齐到 32 像素，减少缩放/滚动过程中的重渲染
                let target_px = (target_px + 31) / 32 * 32;
                if let Some(tex) = cache.texture(ctx, pdf, i, target_px) {
                    let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                    painter.image(tex.id(), page_rect, uv, Color32::WHITE);
                } else {
                    painter.text(
                        page_rect.center(),
                        Align2::CENTER_CENTER,
                        "该页渲染失败",
                        FontId::proportional(13.0 * scale),
                        pal.muted,
                    );
                }
                rendered += 1;
                if rendered >= 4 {
                    break;
                }
            }
        });
}
