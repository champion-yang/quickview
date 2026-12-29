//! 图片解码与纹理缓存：文档内嵌图片、Markdown 相对路径图片都经由这里变成 egui 纹理。
//!
//! 为控制内存，所有用于“预览”的图片都会在最长边超过 `MAX_TEX_DIM` 时等比缩小后再上传纹理；
//! 解码失败或远端图片（不联网）不缓存失败结果以外的任何东西。

use std::collections::HashMap;
use std::path::Path;

use anydoc::model::{AssetId, Document};
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};

/// 预览纹理的最大边长（像素）。窗口内显示的列宽一般 ≤ 900pt，1600px 足够清晰。
const MAX_TEX_DIM: u32 = 1600;

#[derive(Default)]
pub struct ImageStore {
    map: HashMap<String, Option<TextureHandle>>,
    counter: u64,
}

impl ImageStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// 文档模型里的内嵌图片（docx / pptx / xlsx / epub / odt 等）。
    pub fn asset(&mut self, ctx: &egui::Context, doc: &Document, id: AssetId) -> Option<TextureHandle> {
        let key = format!("asset:{}", id.0);
        if let Some(existing) = self.map.get(&key) {
            return existing.clone();
        }
        let tex = doc
            .assets
            .get(id.0)
            .and_then(|asset| build_texture(ctx, &asset.bytes, &mut self.counter));
        self.map.insert(key, tex.clone());
        tex
    }

    /// Markdown 里的图片地址：仅加载本机相对/绝对路径，http(s) 与 data URI 不联网加载。
    pub fn local_image(
        &mut self,
        ctx: &egui::Context,
        base_dir: Option<&Path>,
        source: &str,
    ) -> Option<TextureHandle> {
        let src = source.trim();
        if src.is_empty()
            || src.starts_with("http://")
            || src.starts_with("https://")
            || src.starts_with("data:")
            || src.starts_with("//")
        {
            return None;
        }
        let decoded = percent_decode(src);
        let p = Path::new(&decoded);
        let path = if p.is_absolute() {
            p.to_path_buf()
        } else {
            base_dir?.join(p)
        };
        let key = format!("file:{}", path.display());
        if let Some(existing) = self.map.get(&key) {
            return existing.clone();
        }
        let tex = std::fs::read(&path)
            .ok()
            .and_then(|bytes| build_texture(ctx, &bytes, &mut self.counter));
        self.map.insert(key, tex.clone());
        tex
    }
}

/// 把任意受支持的图片字节解码为纹理（过大时等比缩小）。
pub fn build_texture(ctx: &egui::Context, bytes: &[u8], counter: &mut u64) -> Option<TextureHandle> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width() > MAX_TEX_DIM || img.height() > MAX_TEX_DIM {
        img.thumbnail(MAX_TEX_DIM, MAX_TEX_DIM)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width() as usize, rgba.height() as usize);
    if w == 0 || h == 0 {
        return None;
    }
    let color = ColorImage::from_rgba_unmultiplied([w, h], rgba.as_raw());
    *counter += 1;
    Some(ctx.load_texture(
        format!("qv_img_{}", *counter),
        color,
        TextureOptions::LINEAR,
    ))
}

/// 根据纹理原始像素与可用宽度计算显示尺寸：`fit` 适配列宽，`zoom` 为内容缩放。
pub fn fit_image_size(tex: &TextureHandle, max_w: f32, zoom: f32, natural: f32) -> egui::Vec2 {
    let [pw, ph] = tex.resolution();
    let (w, h) = (pw.max(1) as f32, ph.max(1) as f32);
    let zoom = zoom.max(0.1);
    let fit = (max_w / zoom / w).min(1.0);
    let s = fit * zoom * natural;
    egui::vec2((w * s).max(12.0), (h * s).max(12.0))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(a), Some(b)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push(a * 16 + b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
