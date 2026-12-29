//! PPTX 原生画布渲染：直接解析 OOXML（presentation.xml / slideN.xml / rels / theme），
//! 把每个 shape 按 EMU 坐标绘制到 egui 画布上，尽量保留 PowerPoint 的版面而不是“线性化”。
//!
//! 覆盖范围：文本框（对齐 / 字号 / 加粗 / 斜体 / 下划线 / 颜色 / 项目符号 / 多级缩进）、
//! 矩形 / 圆角矩形 / 椭圆 / 直线（填充、边框、翻转）、图片（r:embed → media）、
//! 表格（列宽、单元格填充、跨列、文本）、组合 shape（group 坐标变换）、页面背景色。

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::sync::Arc;

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align, Color32, Context, CornerRadius, FontFamily, FontId, Painter, Pos2, Rect, Sense,
    Stroke, StrokeKind, TextFormat, TextureHandle, TextureOptions, Ui, Vec2,
};

use crate::render::{Palette, bold_family};
use crate::xml::{self, Element};

const EMU_PER_PX: f32 = 9525.0; // 96 dpi 下 1 像素 = 9525 EMU
const DEFAULT_W: f32 = 12_192_000.0;
const DEFAULT_H: f32 = 6_858_000.0;
const MAX_TEX: u32 = 2048;

// ---------------------------------------------------------------------------
// 解析后的数据结构
// ---------------------------------------------------------------------------

pub struct PptxDoc {
    pub width_emu: f32,
    pub height_emu: f32,
    pub slides: Vec<Slide>,
}

#[derive(Clone)]
pub struct Slide {
    pub bg: Option<Color32>,
    pub shapes: Vec<Shape>,
}

#[derive(Clone)]
pub struct Shape {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub flip_h: bool,
    pub flip_v: bool,
    pub geom: GeomKind,
    pub fill: Option<Color32>,
    pub stroke: Option<(Color32, f32)>,
    pub content: Content,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GeomKind {
    Rect,
    RoundRect,
    Ellipse,
    Line,
}

#[derive(Clone)]
pub enum Content {
    None,
    Text(TextBody),
    Picture { media: String },
    Table(TableData),
}

#[derive(Clone)]
pub struct TableData {
    pub cols: Vec<f32>,
    pub rows: Vec<TableRow>,
}

#[derive(Clone)]
pub struct TableRow {
    pub h: f32,
    pub cells: Vec<TableCell>,
}

#[derive(Clone)]
pub struct TableCell {
    pub grid_span: usize,
    pub skip: bool,
    pub fill: Option<Color32>,
    pub text: TextBody,
}

#[derive(Clone)]
pub struct TextBody {
    pub anchor: VAnchor,
    pub wrap: bool,
    pub paragraphs: Vec<Para>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum VAnchor {
    Top,
    Middle,
    Bottom,
}

#[derive(Clone)]
pub struct Para {
    pub align: Align,
    pub level: u8,
    pub bullet: Option<String>,
    pub runs: Vec<Run>,
}

#[derive(Clone)]
pub struct Run {
    pub text: String,
    pub size_pt: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub color: Option<Color32>,
}

pub struct PptxState {
    pub doc: PptxDoc,
    bytes: Arc<Vec<u8>>,
    textures: HashMap<String, Option<TextureHandle>>,
}

// ---------------------------------------------------------------------------
// 解析
// ---------------------------------------------------------------------------

impl PptxState {
    pub fn new(bytes: Vec<u8>) -> Result<Self, String> {
        let doc = parse_doc(&bytes)?;
        Ok(Self { doc, bytes: Arc::new(bytes), textures: HashMap::new() })
    }

    pub fn slide_count(&self) -> usize {
        self.doc.slides.len()
    }

    fn texture(&mut self, ctx: &Context, media: &str) -> Option<TextureHandle> {
        if let Some(t) = self.textures.get(media) {
            return t.clone();
        }
        let handle = load_media_texture(&self.bytes, media, ctx);
        self.textures.insert(media.to_string(), handle.clone());
        handle
    }
}

type Zip<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;

fn read_zip(zip: &mut Zip<'_>, name: &str) -> Option<Vec<u8>> {
    let mut f = zip.by_name(name).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    Some(buf)
}

fn read_zip_str(zip: &mut Zip<'_>, name: &str) -> Option<String> {
    read_zip(zip, name).map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn parse_doc(bytes: &[u8]) -> Result<PptxDoc, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| format!("不是有效的 pptx 压缩包：{e}"))?;
    let pres_xml = read_zip_str(&mut zip, "ppt/presentation.xml")
        .ok_or_else(|| "缺少 ppt/presentation.xml".to_string())?;
    let pres = xml::parse(&pres_xml).ok_or_else(|| "presentation.xml 解析失败".to_string())?;
    let (w, h) = pres
        .find("sldSz")
        .map(|e| {
            (
                e.attr_i64("cx").map(|v| v as f32).unwrap_or(DEFAULT_W),
                e.attr_i64("cy").map(|v| v as f32).unwrap_or(DEFAULT_H),
            )
        })
        .unwrap_or((DEFAULT_W, DEFAULT_H));
    let theme = read_zip_str(&mut zip, "ppt/theme/theme1.xml")
        .and_then(|s| xml::parse(&s))
        .map(|t| parse_theme(&t))
        .unwrap_or_else(default_theme);
    let pres_rels = parse_rels(&mut zip, "ppt/_rels/presentation.xml.rels");
    let mut slide_paths: Vec<String> = Vec::new();
    if let Some(lst) = pres.find("sldIdLst") {
        for sld in lst.children_named("sldId") {
            if let Some(rid) = sld.attr_exact("r:id").or_else(|| sld.attr("rid")) {
                if let Some(p) = pres_rels.get(rid) {
                    slide_paths.push(p.clone());
                }
            }
        }
    }
    if slide_paths.is_empty() {
        let mut names: Vec<String> = zip
            .file_names()
            .filter_map(|n| n.ok().map(|s| s.to_string()))
            .filter(|n| {
                n.starts_with("ppt/slides/slide") && n.ends_with(".xml") && !n.contains("/_rels/")
            })
            .collect();
        names.sort_by_key(|n| slide_number(n));
        slide_paths = names;
    }
    let mut slides = Vec::new();
    for sp in &slide_paths {
        if let Some(xmls) = read_zip_str(&mut zip, sp) {
            if let Some(root) = xml::parse(&xmls) {
                let rels = parse_rels(&mut zip, &rels_path_for(sp));
                // 占位符 shape（标题/正文）自身常常没有 xfrm：先从 slideMaster 兑底，再用 slideLayout 覆盖
                let mut layout_phs = HashMap::new();
                if let Some(lp) = rels
                    .values()
                    .find(|p| p.contains("slideLayouts/") && p.ends_with(".xml"))
                    .cloned()
                {
                    let lrels = parse_rels(&mut zip, &rels_path_for(&lp));
                    if let Some(mp) = lrels
                        .values()
                        .find(|p| p.contains("slideMasters/") && p.ends_with(".xml"))
                    {
                        if let Some(root) = read_zip_str(&mut zip, mp).and_then(|s| xml::parse(&s)) {
                            layout_phs = parse_layout_placeholders(&root);
                        }
                    }
                    if let Some(root) = read_zip_str(&mut zip, &lp).and_then(|s| xml::parse(&s)) {
                        layout_phs.extend(parse_layout_placeholders(&root));
                    }
                }
                slides.push(parse_slide(&root, &rels, &theme, &layout_phs));
            }
        }
    }
    if slides.is_empty() {
        return Err("未能解析出任何幻灯片".to_string());
    }
    Ok(PptxDoc { width_emu: w, height_emu: h, slides })
}

fn slide_number(name: &str) -> u32 {
    let tail = name.rsplit('/').next().unwrap_or(name);
    let digits: String = tail.chars().filter(|c| c.is_ascii_digit()).collect();
    digits.parse().unwrap_or(0)
}

fn rels_path_for(part: &str) -> String {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    if dir.is_empty() {
        format!("_rels/{file}.rels")
    } else {
        format!("{dir}/_rels/{file}.rels")
    }
}

fn normalize_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn parse_rels(zip: &mut Zip<'_>, rels_path: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let base = match rels_path.rfind("/_rels/") {
        Some(idx) => &rels_path[..idx],
        None => "",
    };
    let Some(xmls) = read_zip_str(zip, rels_path) else {
        return map;
    };
    let Some(root) = xml::parse(&xmls) else {
        return map;
    };
    for rel in root.children_named("Relationship") {
        let id = rel.attr_exact("Id").or_else(|| rel.attr("Id"));
        let target = rel.attr_exact("Target").or_else(|| rel.attr("Target"));
        let (Some(id), Some(target)) = (id, target) else {
            continue;
        };
        if target.starts_with("http://") || target.starts_with("https://") || target.starts_with("mailto:") {
            continue;
        }
        let joined = if let Some(stripped) = target.strip_prefix('/') {
            stripped.to_string()
        } else if base.is_empty() {
            target.to_string()
        } else {
            format!("{base}/{target}")
        };
        map.insert(id.to_string(), normalize_path(&joined));
    }
    map
}

fn hex_color(s: &str) -> Option<Color32> {
    let s = s.trim();
    if s.len() != 6 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some(Color32::from_rgb(r, g, b))
}

fn default_theme() -> HashMap<String, Color32> {
    let mut m = HashMap::new();
    for (k, v) in [
        ("dk1", "000000"),
        ("lt1", "FFFFFF"),
        ("dk2", "44546A"),
        ("lt2", "E7E6E6"),
        ("accent1", "4472C4"),
        ("accent2", "ED7D31"),
        ("accent3", "A5A5A5"),
        ("accent4", "FFC000"),
        ("accent5", "5B9BD5"),
        ("accent6", "70AD47"),
        ("hlink", "0563C1"),
        ("folHlink", "954F72"),
    ] {
        if let Some(c) = hex_color(v) {
            m.insert(k.to_string(), c);
        }
    }
    for (alias, target) in [("tx1", "dk1"), ("bg1", "lt1"), ("tx2", "dk2"), ("bg2", "lt2")] {
        if let Some(c) = m.get(target).copied() {
            m.insert(alias.to_string(), c);
        }
    }
    m
}

fn parse_theme(root: &Element) -> HashMap<String, Color32> {
    let mut map = default_theme();
    if let Some(cs) = root.find("clrScheme") {
        for slot in &cs.children {
            let key = local(&slot.name).to_string();
            let color = slot.children.iter().find_map(|c| match local(&c.name) {
                "srgbClr" => c.attr("val").and_then(hex_color),
                "sysClr" => c.attr("lastClr").and_then(hex_color),
                _ => None,
            });
            if let Some(c) = color {
                map.insert(key, c);
            }
        }
    }
    for (alias, target) in [("tx1", "dk1"), ("bg1", "lt1"), ("tx2", "dk2"), ("bg2", "lt2")] {
        if let Some(c) = map.get(target).copied() {
            map.insert(alias.to_string(), c);
        }
    }
    map
}

/// 从包含 srgbClr / schemeClr / sysClr / prstClr 的容器里取颜色。
fn solid_fill(el: &Element, theme: &HashMap<String, Color32>) -> Option<Color32> {
    fn inner(e: &Element, theme: &HashMap<String, Color32>, depth: usize) -> Option<Color32> {
        for c in &e.children {
            match local(&c.name) {
                "srgbClr" => {
                    if let Some(col) = c.attr("val").and_then(hex_color) {
                        return Some(col);
                    }
                }
                "schemeClr" => {
                    if let Some(col) = c.attr("val").and_then(|v| theme.get(v).copied()) {
                        return Some(col);
                    }
                }
                "sysClr" => {
                    if let Some(col) = c.attr("lastClr").and_then(hex_color) {
                        return Some(col);
                    }
                }
                "prstClr" => {
                    if let Some(col) = c.attr("val").and_then(preset_color) {
                        return Some(col);
                    }
                }
                _ if depth < 2 => {
                    if let Some(col) = inner(c, theme, depth + 1) {
                        return Some(col);
                    }
                }
                _ => {}
            }
        }
        None
    }
    inner(el, theme, 0)
}

fn preset_color(v: &str) -> Option<Color32> {
    let c = match v {
        "black" => 0x000000,
        "white" => 0xFFFFFF,
        "red" => 0xFF0000,
        "green" => 0x008000,
        "blue" => 0x0000FF,
        "yellow" => 0xFFFF00,
        "gray" | "grey" => 0x808080,
        "ltGray" => 0xD3D3D3,
        "dkGray" => 0xA9A9A9,
        "orange" => 0xFFA500,
        _ => return None,
    };
    Some(Color32::from_rgb(
        ((c >> 16) & 0xFF) as u8,
        ((c >> 8) & 0xFF) as u8,
        (c & 0xFF) as u8,
    ))
}

#[derive(Clone, Copy)]
struct Xf {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    flip_h: bool,
    flip_v: bool,
}

fn parse_xfrm(el: &Element) -> Option<Xf> {
    let off = el.child("off")?;
    let ext = el.child("ext")?;
    Some(Xf {
        x: off.attr("x")?.trim().parse().ok()?,
        y: off.attr("y")?.trim().parse().ok()?,
        w: ext.attr("cx")?.trim().parse().ok()?,
        h: ext.attr("cy")?.trim().parse().ok()?,
        flip_h: el.attr_bool("flipH"),
        flip_v: el.attr_bool("flipV"),
    })
}

/// 组合 shape 的坐标变换（子坐标 → 绝对 EMU）。
#[derive(Clone, Copy)]
struct Aff {
    ax: f32,
    ay: f32,
    tx: f32,
    ty: f32,
}

impl Aff {
    fn identity() -> Self {
        Self { ax: 1.0, ay: 1.0, tx: 0.0, ty: 0.0 }
    }
    fn apply(&self, xf: &Xf) -> Xf {
        Xf {
            x: self.tx + self.ax * xf.x,
            y: self.ty + self.ay * xf.y,
            w: self.ax * xf.w,
            h: self.ay * xf.h,
            flip_h: xf.flip_h,
            flip_v: xf.flip_v,
        }
    }
    /// 叠加一个 grpSp 的 xfrm（off/ext = 组在父坐标中的框，chOff/chExt = 子坐标空间）。
    fn compose_group(&self, g: &Element) -> Option<Aff> {
        let off = g.child("off")?;
        let ext = g.child("ext")?;
        let gx: f32 = off.attr("x")?.trim().parse().ok()?;
        let gy: f32 = off.attr("y")?.trim().parse().ok()?;
        let gw: f32 = ext.attr("cx")?.trim().parse().ok()?;
        let gh: f32 = ext.attr("cy")?.trim().parse().ok()?;
        let (cx, cy, cw, ch) = match (g.child("chOff"), g.child("chExt")) {
            (Some(co), Some(ce)) => (
                co.attr("x").and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(gx),
                co.attr("y").and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(gy),
                ce.attr("cx").and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(gw),
                ce.attr("cy").and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(gh),
            ),
            _ => (gx, gy, gw, gh),
        };
        let sx = if cw.abs() > 0.01 { gw / cw } else { 1.0 };
        let sy = if ch.abs() > 0.01 { gh / ch } else { 1.0 };
        let local = Aff { ax: sx, ay: sy, tx: gx - cx * sx, ty: gy - cy * sy };
        Some(Aff {
            ax: self.ax * local.ax,
            ay: self.ay * local.ay,
            tx: self.tx + self.ax * local.tx,
            ty: self.ty + self.ay * local.ty,
        })
    }
}

fn parse_layout_placeholders(root: &Element) -> HashMap<String, Xf> {
    let mut map = HashMap::new();
    if let Some(tree) = root.find("spTree") {
        for sp in tree.children_named("sp") {
            let ph = sp
                .child("nvSpPr")
                .and_then(|n| n.child("nvPr"))
                .and_then(|n| n.child("ph"));
            let xf = sp.child("spPr").and_then(|p| p.child("xfrm")).and_then(parse_xfrm);
            let (Some(ph), Some(xf)) = (ph, xf) else {
                continue;
            };
            if let Some(idx) = ph.attr("idx") {
                map.insert(format!("idx:{idx}"), xf);
            }
            if let Some(ty) = ph.attr("type") {
                map.insert(format!("type:{ty}"), xf);
            }
        }
    }
    map
}

fn parse_slide(
    root: &Element,
    rels: &HashMap<String, String>,
    theme: &HashMap<String, Color32>,
    layout: &HashMap<String, Xf>,
) -> Slide {
    let mut slide = Slide { bg: None, shapes: Vec::new() };
    if let Some(bg) = root.find("bg") {
        if let Some(bg_pr) = bg.child("bgPr") {
            if let Some(sf) = bg_pr.child("solidFill") {
                slide.bg = solid_fill(sf, theme);
            }
        }
    }
    if let Some(tree) = root.find("spTree") {
        walk_shapes(tree, Aff::identity(), rels, theme, layout, &mut slide.shapes);
    }
    slide
}

fn walk_shapes(
    container: &Element,
    aff: Aff,
    rels: &HashMap<String, String>,
    theme: &HashMap<String, Color32>,
    layout: &HashMap<String, Xf>,
    out: &mut Vec<Shape>,
) {
    for child in &container.children {
        match local(&child.name) {
            "sp" => {
                if let Some(s) = parse_sp(child, aff, theme, layout) {
                    out.push(s);
                }
            }
            "pic" => {
                if let Some(s) = parse_pic(child, aff, rels) {
                    out.push(s);
                }
            }
            "cxnSp" => {
                if let Some(s) = parse_cxn(child, aff, theme) {
                    out.push(s);
                }
            }
            "graphicFrame" => {
                if let Some(s) = parse_graphic_frame(child, aff, theme) {
                    out.push(s);
                }
            }
            "grpSp" => {
                let new_aff = child
                    .child("grpSpPr")
                    .and_then(|p| p.child("xfrm"))
                    .and_then(|x| aff.compose_group(x))
                    .unwrap_or(aff);
                walk_shapes(child, new_aff, rels, theme, layout, out);
            }
            _ => {}
        }
    }
}

fn geom_kind(prst: &str) -> GeomKind {
    match prst {
        "ellipse" => GeomKind::Ellipse,
        "roundRect" | "flowChartAlternateProcess" => GeomKind::RoundRect,
        p if p.starts_with("line") || p.contains("Connector") => GeomKind::Line,
        _ => GeomKind::Rect,
    }
}

fn parse_sp(
    sp: &Element,
    aff: Aff,
    theme: &HashMap<String, Color32>,
    layout: &HashMap<String, Xf>,
) -> Option<Shape> {
    let sp_pr = sp.child("spPr")?;
    let ph = sp
        .child("nvSpPr")
        .and_then(|n| n.child("nvPr"))
        .and_then(|n| n.child("ph"));
    let ph_type = ph.and_then(|p| p.attr("type")).unwrap_or("body").to_string();
    let raw_xf = sp_pr.child("xfrm").and_then(parse_xfrm).or_else(|| {
        let ph = ph?;
        ph.attr("idx")
            .and_then(|i| layout.get(&format!("idx:{i}")).copied())
            .or_else(|| ph.attr("type").and_then(|t| layout.get(&format!("type:{t}")).copied()))
            .or_else(|| layout.get("type:body").copied())
    })?;
    let xf = aff.apply(&raw_xf);
    let geom = sp_pr
        .child("prstGeom")
        .and_then(|g| g.attr("prst"))
        .map(geom_kind)
        .unwrap_or(GeomKind::Rect);
    let fill = if sp_pr.child("noFill").is_some() {
        None
    } else {
        sp_pr.child("solidFill").and_then(|f| solid_fill(f, theme))
    };
    let stroke = sp_pr.child("ln").and_then(|ln| {
        if ln.child("noFill").is_some() {
            return None;
        }
        let col = ln.child("solidFill").and_then(|f| solid_fill(f, theme))?;
        let w = ln.attr_i64("w").unwrap_or(12700) as f32;
        Some((col, w))
    });
    let content = match sp.child("txBody") {
        Some(tx) => Content::Text(parse_txbody(tx, theme, &ph_type)),
        None => Content::None,
    };
    Some(Shape {
        x: xf.x,
        y: xf.y,
        w: xf.w,
        h: xf.h,
        flip_h: xf.flip_h,
        flip_v: xf.flip_v,
        geom,
        fill,
        stroke,
        content,
    })
}

fn parse_cxn(cxn: &Element, aff: Aff, theme: &HashMap<String, Color32>) -> Option<Shape> {
    let sp_pr = cxn.child("spPr")?;
    let xf = aff.apply(&parse_xfrm(sp_pr.child("xfrm")?)?);
    let stroke = sp_pr.child("ln").and_then(|ln| {
        if ln.child("noFill").is_some() {
            return None;
        }
        let col = ln.child("solidFill").and_then(|f| solid_fill(f, theme))?;
        let w = ln.attr_i64("w").unwrap_or(12700) as f32;
        Some((col, w))
    });
    Some(Shape {
        x: xf.x,
        y: xf.y,
        w: xf.w,
        h: xf.h,
        flip_h: xf.flip_h,
        flip_v: xf.flip_v,
        geom: GeomKind::Line,
        fill: None,
        stroke: stroke.or(Some((Color32::from_gray(80), 12700.0))),
        content: Content::None,
    })
}

fn parse_pic(pic: &Element, aff: Aff, rels: &HashMap<String, String>) -> Option<Shape> {
    let sp_pr = pic.child("spPr")?;
    let xf = aff.apply(&parse_xfrm(sp_pr.child("xfrm")?)?);
    let blip = pic.child("blipFill")?.child("blip")?;
    let rid = blip.attr("embed")?;
    let media = rels.get(rid)?.clone();
    Some(Shape {
        x: xf.x,
        y: xf.y,
        w: xf.w,
        h: xf.h,
        flip_h: xf.flip_h,
        flip_v: xf.flip_v,
        geom: GeomKind::Rect,
        fill: None,
        stroke: None,
        content: Content::Picture { media },
    })
}

fn parse_graphic_frame(gf: &Element, aff: Aff, theme: &HashMap<String, Color32>) -> Option<Shape> {
    let xf = aff.apply(&parse_xfrm(gf.child("xfrm")?)?);
    let tbl = gf.find("tbl")?;
    let cols: Vec<f32> = tbl
        .child("tblGrid")?
        .children_named("gridCol")
        .filter_map(|c| c.attr("w").and_then(|v| v.trim().parse::<f32>().ok()))
        .collect();
    let mut rows = Vec::new();
    for tr in tbl.children_named("tr") {
        let h = tr
            .attr("h")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .unwrap_or(457200.0);
        let mut cells = Vec::new();
        for tc in tr.children_named("tc") {
            let skip = tc.attr_bool("hMerge") || tc.attr_bool("vMerge");
            let grid_span = tc
                .attr("gridSpan")
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(1)
                .max(1);
            let fill = tc
                .child("tcPr")
                .and_then(|p| p.child("solidFill"))
                .and_then(|f| solid_fill(f, theme));
            let text = tc
                .child("txBody")
                .map(|tx| parse_txbody(tx, theme, ""))
                .unwrap_or_else(empty_text_body);
            cells.push(TableCell { grid_span, skip, fill, text });
        }
        rows.push(TableRow { h, cells });
    }
    Some(Shape {
        x: xf.x,
        y: xf.y,
        w: xf.w,
        h: xf.h,
        flip_h: false,
        flip_v: false,
        geom: GeomKind::Rect,
        fill: None,
        stroke: None,
        content: Content::Table(TableData { cols, rows }),
    })
}

fn empty_text_body() -> TextBody {
    TextBody {
        anchor: VAnchor::Top,
        wrap: true,
        paragraphs: vec![Para { align: Align::LEFT, level: 0, bullet: None, runs: vec![default_run()] }],
    }
}

fn default_run() -> Run {
    Run {
        text: String::new(),
        size_pt: 18.0,
        bold: false,
        italic: false,
        underline: false,
        color: None,
    }
}

fn parse_txbody(tx: &Element, theme: &HashMap<String, Color32>, ph_type: &str) -> TextBody {
    // 占位符默认字号：标题/副标题/正文（真实 pptx 的字号来自 layout/master 的 lstStyle，这里做启发式）
    let (default_pt, default_bold) = match ph_type {
        "title" | "ctrTitle" => (36.0f32, true),
        "subTitle" => (20.0, false),
        _ => (18.0, false),
    };
    let body_pr = tx.child("bodyPr");
    let anchor = match body_pr.and_then(|b| b.attr("anchor")) {
        Some("ctr") => VAnchor::Middle,
        Some("b") => VAnchor::Bottom,
        _ => VAnchor::Top,
    };
    let wrap = body_pr.and_then(|b| b.attr("wrap")) != Some("none");
    let mut paragraphs = Vec::new();
    for p in tx.children_named("p") {
        let ppr = p.child("pPr");
        let align = match ppr.and_then(|x| x.attr("algn")) {
            Some("ctr") => Align::Center,
            Some("r") => Align::RIGHT,
            _ => Align::LEFT,
        };
        let level = ppr
            .and_then(|x| x.attr("lvl"))
            .and_then(|v| v.trim().parse::<u8>().ok())
            .unwrap_or(0);
        let bu_none = ppr.map(|x| x.child("buNone").is_some()).unwrap_or(true);
        let bullet = if bu_none {
            None
        } else {
            ppr.and_then(|x| x.child("buChar"))
                .and_then(|b| b.attr("char"))
                .map(|s| s.to_string())
                .or_else(|| ppr.and_then(|x| x.child("buAutoNum")).map(|_| "•".to_string()))
        };
        let def_rpr = ppr.and_then(|x| x.child("defRPr"));
        let mut runs = Vec::new();
        for child in &p.children {
            match local(&child.name) {
                "r" => {
                    if let Some(t) = child.child("t") {
                        let run = parse_run(&t.text, child.child("rPr"), def_rpr, theme, default_pt, default_bold);
                        if run.text.is_empty() {
                            continue;
                        }
                        runs.push(run);
                    }
                }
                "br" => {
                    let mut r = default_run();
                    r.text = "\n".to_string();
                    runs.push(r);
                }
                "fld" => {
                    if let Some(t) = child.child("t") {
                        let run = parse_run(&t.text, child.child("rPr"), def_rpr, theme, default_pt, default_bold);
                        if !run.text.is_empty() {
                            runs.push(run);
                        }
                    }
                }
                _ => {}
            }
        }
        if runs.is_empty() {
            runs.push(default_run());
        }
        paragraphs.push(Para { align, level, bullet, runs });
    }
    if paragraphs.is_empty() {
        paragraphs.push(Para { align: Align::LEFT, level: 0, bullet: None, runs: vec![default_run()] });
    }
    TextBody { anchor, wrap, paragraphs }
}

fn parse_run(
    text: &str,
    rpr: Option<&Element>,
    def_rpr: Option<&Element>,
    theme: &HashMap<String, Color32>,
    default_pt: f32,
    default_bold: bool,
) -> Run {
    let attr_i = |name: &str| -> Option<i64> {
        rpr.and_then(|r| r.attr_i64(name)).or_else(|| def_rpr.and_then(|r| r.attr_i64(name)))
    };
    let attr_s = |name: &str| -> Option<&str> {
        rpr.and_then(|r| r.attr(name)).or_else(|| def_rpr.and_then(|r| r.attr(name)))
    };
    let sz = attr_i("sz").map(|v| v as f32 / 100.0).unwrap_or(default_pt);
    let bold = match attr_s("b") {
        Some("1") | Some("true") => true,
        Some("0") | Some("false") => false,
        _ => default_bold,
    };
    let italic = matches!(attr_s("i"), Some("1") | Some("true"));
    let underline = matches!(attr_s("u"), Some("sng") | Some("dbl") | Some("heavy") | Some("dotDash") | Some("dash"));
    let color = rpr
        .and_then(|r| r.child("solidFill"))
        .and_then(|f| solid_fill(f, theme))
        .or_else(|| def_rpr.and_then(|r| r.child("solidFill")).and_then(|f| solid_fill(f, theme)))
        .or_else(|| theme.get("tx1").copied())
        .unwrap_or(Color32::BLACK);
    Run {
        text: text.to_string(),
        size_pt: sz.clamp(4.0, 200.0),
        bold,
        italic,
        underline,
        color: Some(color),
    }
}

fn load_media_texture(bytes: &[u8], media: &str, ctx: &Context) -> Option<TextureHandle> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let data = read_zip(&mut zip, media)?;
    let img = image::load_from_memory(&data).ok()?;
    let img = if img.width() > MAX_TEX || img.height() > MAX_TEX {
        img.resize(MAX_TEX, MAX_TEX, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let color = egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    );
    Some(ctx.load_texture(format!("qv_pptx_{media}"), color, TextureOptions::LINEAR))
}

// ---------------------------------------------------------------------------
// 绘制
// ---------------------------------------------------------------------------

struct DrawCtx<'a> {
    painter: &'a Painter,
    state: &'a mut PptxState,
    ctx: &'a Context,
    /// 逻辑点 / EMU
    k: f32,
    origin: Pos2,
}

impl DrawCtx<'_> {
    fn pt(&self, x: f32, y: f32) -> Pos2 {
        Pos2::new(
            self.origin.x + x / EMU_PER_PX * self.k,
            self.origin.y + y / EMU_PER_PX * self.k,
        )
    }
    /// EMU 长度换算为逻辑像素
    fn len(&self, emu: f32) -> f32 {
        emu / EMU_PER_PX * self.k
    }
    fn rect_of(&self, s: &Shape) -> Rect {
        Rect::from_min_size(
            self.pt(s.x, s.y),
            Vec2::new(self.len(s.w).max(0.0), self.len(s.h).max(0.0)),
        )
    }
}

/// 渲染 PPTX：每张幻灯片按画布宽度等比缩放成一页白纸，垂直堆叠，可横向/纵向滚动。
pub fn render_pptx_view(
    ui: &mut Ui,
    ctx: &Context,
    state: &mut PptxState,
    col_w: f32,
    zoom: f32,
    ui_scale: f32,
    pal: &Palette,
) {
    let slide_count = state.doc.slides.len();
    let aspect = (state.doc.height_emu / state.doc.width_emu.max(1.0)).clamp(0.2, 3.0);
    let doc_w_emu = state.doc.width_emu.max(1.0);
    let base_w = col_w.clamp(320.0, 1000.0);
    let slide_w = (base_w * zoom).clamp(320.0, 4096.0);
    let slide_h = (slide_w * aspect).clamp(180.0, 4096.0);

    egui::ScrollArea::both()
        .id_salt("qv_pptx_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let view_w = ui.available_width();
            ui.add_space(10.0 * ui_scale);
            for i in 0..slide_count {
                let slide = state.doc.slides[i].clone();
                let pad = ((view_w - slide_w) * 0.5).max(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    ui.vertical(|ui| {
                        let label = format!("幻灯片 {} / {}", i + 1, slide_count);
                        ui.label(egui::RichText::new(label).size(12.0 * ui_scale).color(pal.muted));
                        ui.add_space(4.0);
                        let (rect, _resp) =
                            ui.allocate_exact_size(Vec2::new(slide_w, slide_h), Sense::hover());
                        let painter = ui.painter().with_clip_rect(rect);
                        painter.rect_filled(rect, CornerRadius::ZERO, Color32::WHITE);
                        if let Some(bg) = slide.bg {
                            painter.rect_filled(rect, CornerRadius::ZERO, bg);
                        }
                        painter.rect_stroke(
                            rect,
                            CornerRadius::ZERO,
                            Stroke::new(1.0, pal.border),
                            StrokeKind::Inside,
                        );
                        let k = slide_w / (doc_w_emu / EMU_PER_PX);
                        let mut d = DrawCtx { painter: &painter, state: &mut *state, ctx, k, origin: rect.min };
                        draw_shapes(&mut d, &slide.shapes);
                    });
                });
                ui.add_space(18.0 * ui_scale);
            }
        });
}

fn draw_shapes(d: &mut DrawCtx, shapes: &[Shape]) {
    for s in shapes {
        draw_shape(d, s);
    }
}

fn draw_shape(d: &mut DrawCtx, s: &Shape) {
    let rect = d.rect_of(s);
    if rect.width() <= 0.05 && rect.height() <= 0.05 && s.geom != GeomKind::Line {
        return;
    }
    match s.geom {
        GeomKind::Rect | GeomKind::RoundRect => {
            if s.fill.is_some() || s.stroke.is_some() {
                let radius = if s.geom == GeomKind::RoundRect {
                    CornerRadius::same((rect.width().min(rect.height()) * 0.08).clamp(2.0, 24.0) as u8)
                } else {
                    CornerRadius::ZERO
                };
                let fill = s.fill.unwrap_or(Color32::TRANSPARENT);
                let stroke = s
                    .stroke
                    .map(|(c, w)| Stroke::new(d.len(w).max(0.75), c))
                    .unwrap_or(Stroke::NONE);
                d.painter.rect(rect, radius, fill, stroke, StrokeKind::Inside);
            }
        }
        GeomKind::Ellipse => {
            let center = rect.center();
            let radius = rect.size() * 0.5;
            if let Some(f) = s.fill {
                d.painter
                    .add(egui::Shape::ellipse_filled(center, radius, f));
            }
            if let Some((c, w)) = s.stroke {
                d.painter.add(egui::Shape::ellipse_stroke(
                    center,
                    radius,
                    Stroke::new(d.len(w).max(0.75), c),
                ));
            }
        }
        GeomKind::Line => {
            if let Some((c, w)) = s.stroke.or_else(|| s.fill.map(|c| (c, 12700.0))) {
                let mut p1 = d.pt(s.x, s.y);
                let mut p2 = d.pt(s.x + s.w, s.y + s.h);
                if s.flip_h {
                    let tx = p1.x;
                    p1.x = p2.x;
                    p2.x = tx;
                }
                if s.flip_v {
                    let ty = p1.y;
                    p1.y = p2.y;
                    p2.y = ty;
                }
                d.painter
                    .line_segment([p1, p2], Stroke::new(d.len(w).max(0.75), c));
            }
        }
    }
    match &s.content {
        Content::None => {}
        Content::Text(tb) => draw_text_body(d, tb, rect),
        Content::Picture { media } => match d.state.texture(d.ctx, media) {
            Some(tex) => {
                d.painter.image(
                    tex.id(),
                    rect,
                    Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            None => {
                d.painter
                    .rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(236, 238, 242));
                d.painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "[图片]",
                    FontId::new(12.0, FontFamily::Proportional),
                    Color32::from_gray(120),
                );
            }
        },
        Content::Table(tbl) => draw_table(d, tbl, rect),
    }
}

fn run_format(d: &DrawCtx, size_pt: f32, color: Color32, bold: bool, italic: bool, underline: bool) -> TextFormat {
    let px = (size_pt * (96.0 / 72.0) * d.k).clamp(4.0, 500.0);
    let font_id = FontId::new(px, if bold { bold_family() } else { FontFamily::Proportional });
    TextFormat {
        font_id,
        color,
        italics: italic,
        underline: if underline { Stroke::new((px * 0.07).max(1.0), color) } else { Stroke::NONE },
        line_height: Some(px * 1.24),
        ..Default::default()
    }
}

fn para_job(d: &DrawCtx, para: &Para, wrap_w: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_w.max(8.0);
    job.halign = para.align;
    let default_color = Color32::from_rgb(30, 30, 36);
    if let Some(b) = &para.bullet {
        let r0 = para.runs.first();
        let size = r0.map(|r| r.size_pt).unwrap_or(18.0);
        let color = r0.and_then(|r| r.color).unwrap_or(default_color);
        let fmt = run_format(d, size, color, false, false, false);
        job.append(&format!("{b} "), 0.0, fmt);
    }
    for run in &para.runs {
        if run.text == "\n" {
            let fmt = run_format(d, run.size_pt, default_color, false, false, false);
            job.append("\n", 0.0, fmt);
            continue;
        }
        let fmt = run_format(
            d,
            run.size_pt,
            run.color.unwrap_or(default_color),
            run.bold,
            run.italic,
            run.underline,
        );
        job.append(&run.text, 0.0, fmt);
    }
    job
}

fn draw_text_body(d: &mut DrawCtx, tb: &TextBody, rect: Rect) {
    if rect.width() < 4.0 || rect.height() < 4.0 {
        return;
    }
    let inset_x = d.len(91440.0);
    let inset_y = d.len(45720.0);
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + inset_x, rect.top() + inset_y),
        Pos2::new(rect.right() - inset_x, rect.bottom() - inset_y),
    );
    if inner.width() < 8.0 || inner.height() < 4.0 {
        return;
    }
    let base_wrap = if tb.wrap { inner.width() } else { 100_000.0 };
    let mut galleys: Vec<(f32, Arc<egui::Galley>)> = Vec::new();
    let mut total_h = 0.0f32;
    for para in &tb.paragraphs {
        let offset = para.level as f32 * 0.35 * d.len(914400.0);
        let wrap_w = (base_wrap - offset).max(40.0);
        let job = para_job(d, para, wrap_w);
        let g = d.painter.layout_job(job);
        total_h += g.size().y;
        // egui 的居中/右对齐相对 galley 原点（x=0）计算，需要把原点移到对应的对齐线
        let align_w = if tb.wrap { wrap_w } else { inner.width().max(40.0) };
        let shift = match para.align {
            Align::LEFT => 0.0,
            Align::Center => align_w * 0.5,
            Align::RIGHT => align_w,
        };
        galleys.push((offset + shift, g));
    }
    let mut y = match tb.anchor {
        VAnchor::Top => inner.top(),
        VAnchor::Middle => inner.top() + ((inner.height() - total_h) * 0.5).max(0.0),
        VAnchor::Bottom => inner.bottom() - total_h,
    };
    let clip = d.painter.with_clip_rect(rect.expand(1.0));
    for (offset, g) in galleys {
        let h = g.size().y;
        clip.galley(Pos2::new(inner.left() + offset, y), g, Color32::BLACK);
        y += h;
    }
}

fn draw_table(d: &mut DrawCtx, tbl: &TableData, rect: Rect) {
    if tbl.rows.is_empty() {
        return;
    }
    let ncols = tbl.cols.len().max(1);
    let total_w: f32 = tbl.cols.iter().copied().sum::<f32>();
    let total_w = if total_w > 1.0 { total_w } else { ncols as f32 };
    let mut xs: Vec<f32> = Vec::with_capacity(ncols + 1);
    let mut acc = rect.left();
    for i in 0..ncols {
        xs.push(acc);
        let cw = tbl.cols.get(i).copied().unwrap_or(total_w / ncols as f32);
        acc += rect.width() * (cw / total_w);
    }
    xs.push(rect.right());
    let grid_color = Color32::from_rgb(120, 130, 145);
    let mut y = rect.top();
    for row in &tbl.rows {
        let row_h = d.len(row.h).max(1.0);
        let mut col = 0usize;
        for cell in &row.cells {
            if col >= ncols {
                break;
            }
            let span = cell.grid_span.min(ncols - col).max(1);
            let x0 = xs[col];
            let x1 = xs.get(col + span).copied().unwrap_or(rect.right());
            let cell_rect = Rect::from_min_size(Pos2::new(x0, y), Vec2::new((x1 - x0).max(0.5), row_h));
            if !cell.skip {
                if let Some(f) = cell.fill {
                    d.painter.rect_filled(cell_rect, CornerRadius::ZERO, f);
                }
                d.painter.rect_stroke(
                    cell_rect,
                    CornerRadius::ZERO,
                    Stroke::new(1.0, grid_color),
                    StrokeKind::Inside,
                );
                draw_text_body(d, &cell.text, cell_rect);
            }
            col += span;
        }
        y += row_h;
    }
}
