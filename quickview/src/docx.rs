//! DOCX 原生排版渲染：直接解析 document.xml / styles.xml / numbering.xml，
//! 按字母字号、字体粗细、文字颜色/高亮、对齐、缩进、行距、段间距、图片尺寸、表格列宽与边框，
//! 在 egui 里以“白色纸张 + 页边距”的连续版式绘制（不做真实分页）。

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::sync::Arc;

use eframe::egui::{
    self, Align, Color32, Context, CornerRadius, FontId, Painter, Pos2, Rect, Sense, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
};
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{Galley, TextFormat};

use crate::render::{body_font, bold_font, Palette};
use crate::xml::{self, Element};
use zip::ZipArchive;

const PX_PER_PT: f32 = 96.0 / 72.0;
const TWIPS_PER_PX: f32 = 15.0;
const EMU_PER_PX: f32 = 9525.0;
const LINK_COLOR: [u8; 3] = [0x05, 0x63, 0xC1];
const HEADING_FALLBACK: [u8; 3] = [0x2F, 0x54, 0x96];

// ---------------------------------------------------------------------------
// 数据模型
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct DocxDoc {
    /// 纸张宽度（逻辑像素 @1x，96dpi）
    pub page_w_px: f32,
    /// 页边距 [左, 上, 右, 下]（逻辑像素 @1x）
    pub margins_px: [f32; 4],
    pub blocks: Vec<DBlock>,
}

#[derive(Debug, Clone)]
pub enum DBlock {
    Para(Para),
    Table(DTable),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DAlign {
    #[default]
    Left,
    Center,
    Right,
    Both,
}

#[derive(Debug, Clone, Default)]
pub struct RunProps {
    pub font_size_pt: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: Option<[u8; 3]>,
    pub highlight: Option<[u8; 3]>,
    pub superscript: bool,
    pub subscript: bool,
}

#[derive(Debug, Clone)]
pub enum DInline {
    Text { text: String, props: RunProps },
    Break,
    Image { rid: String, w: f32, h: f32, alt: String },
}

#[derive(Debug, Clone)]
pub struct Para {
    #[allow(dead_code)]
    pub heading: Option<u8>,
    pub align: DAlign,
    /// 左/右缩进、首行缩进（逻辑像素 @1x）
    pub left: f32,
    pub right: f32,
    pub first: f32,
    pub space_before: f32,
    pub space_after: f32,
    pub line_mult: f32,
    pub line_exact: Option<f32>,
    /// 列表编号/项目符号与标记位置（相对内容区左侧的逻辑像素 @1x）
    pub marker: Option<String>,
    pub marker_x: f32,
    pub shading: Option<[u8; 3]>,
    pub inlines: Vec<DInline>,
    pub max_font_pt: f32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BSide {
    pub color: [u8; 3],
    pub width: f32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BorderSides {
    pub left: Option<BSide>,
    pub right: Option<BSide>,
    pub top: Option<BSide>,
    pub bottom: Option<BSide>,
}

#[derive(Debug, Clone)]
pub struct DTCell {
    pub start_col: u32,
    pub col_span: u32,
    pub row_span: u32,
    /// vMerge 的延续格（不重复绘制）
    pub cover: bool,
    pub fill: Option<[u8; 3]>,
    /// 0 上 / 1 中 / 2 下
    pub valign: u8,
    pub borders: BorderSides,
    pub paras: Vec<Para>,
}

#[derive(Debug, Clone)]
pub struct DTRow {
    pub cells: Vec<DTCell>,
    pub height: Option<f32>,
    #[allow(dead_code)]
    pub header: bool,
}

#[derive(Debug, Clone)]
pub struct DTable {
    /// 列宽（逻辑像素 @1x）
    pub grid: Vec<f32>,
    pub rows: Vec<DTRow>,
    /// 单元格内边距 [左, 上, 右, 下]
    pub cell_mar: [f32; 4],
}

#[derive(Debug, Clone, Default)]
struct TableBorders {
    top: Option<BSide>,
    bottom: Option<BSide>,
    left: Option<BSide>,
    right: Option<BSide>,
    inside_h: Option<BSide>,
    inside_v: Option<BSide>,
}

// ---------------------------------------------------------------------------
// 中间解析态（原始属性，Option 表示“未指定”）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct RProps {
    sz: Option<f32>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    color: Option<[u8; 3]>,
    highlight: Option<[u8; 3]>,
    valign: Option<i8>,
}

fn merge_rp(base: &RProps, over: &RProps) -> RProps {
    RProps {
        sz: over.sz.or(base.sz),
        bold: over.bold.or(base.bold),
        italic: over.italic.or(base.italic),
        underline: over.underline.or(base.underline),
        strike: over.strike.or(base.strike),
        color: over.color.or(base.color),
        highlight: over.highlight.or(base.highlight),
        valign: over.valign.or(base.valign),
    }
}

#[derive(Debug, Clone, Default)]
struct PProps {
    jc: Option<DAlign>,
    left: Option<f32>,
    right: Option<f32>,
    first: Option<f32>,
    hanging: Option<f32>,
    before: Option<f32>,
    after: Option<f32>,
    line_mult: Option<f32>,
    line_exact: Option<f32>,
    num: Option<(u32, u8)>,
    outline: Option<u8>,
    shading: Option<[u8; 3]>,
    pstyle: Option<String>,
}

fn merge_pp(base: &PProps, over: &PProps) -> PProps {
    PProps {
        jc: over.jc.or(base.jc),
        left: over.left.or(base.left),
        right: over.right.or(base.right),
        first: over.first.or(base.first),
        hanging: over.hanging.or(base.hanging),
        before: over.before.or(base.before),
        after: over.after.or(base.after),
        line_mult: over.line_mult.or(base.line_mult),
        line_exact: over.line_exact.or(base.line_exact),
        num: over.num.or(base.num),
        outline: over.outline.or(base.outline),
        shading: over.shading.or(base.shading),
        pstyle: over.pstyle.clone().or_else(|| base.pstyle.clone()),
    }
}

#[derive(Debug, Clone, Default)]
struct StyleDef {
    name: String,
    based_on: Option<String>,
    p: PProps,
    r: RProps,
}

#[derive(Debug, Default)]
struct Styles {
    doc_p: PProps,
    doc_r: RProps,
    paras: HashMap<String, StyleDef>,
    chars: HashMap<String, RProps>,
    tables: HashMap<String, TableBorders>,
}

impl Styles {
    fn resolve_para(&self, style_id: Option<&str>, depth: u8) -> (PProps, RProps, String) {
        if depth > 8 {
            return (PProps::default(), RProps::default(), String::new());
        }
        let Some(id) = style_id else {
            return (PProps::default(), RProps::default(), String::new());
        };
        let Some(def) = self.paras.get(id) else {
            return (PProps::default(), RProps::default(), String::new());
        };
        if let Some(base) = &def.based_on {
            let (bp, br, _) = self.resolve_para(Some(base.as_str()), depth + 1);
            (merge_pp(&bp, &def.p), merge_rp(&br, &def.r), def.name.clone())
        } else {
            (def.p.clone(), def.r.clone(), def.name.clone())
        }
    }

    fn fmt_code_pt(&self) -> f32 {
        self.doc_r.sz.unwrap_or(11.0)
    }
}

#[derive(Debug, Clone, Default)]
struct LvlDef {
    fmt: String,
    text: String,
    start: u32,
    ind_left: Option<f32>,
    hanging: Option<f32>,
}

#[derive(Debug, Default)]
struct Numbering {
    abstracts: HashMap<u32, HashMap<u8, LvlDef>>,
    nums: HashMap<u32, u32>,
}

impl Numbering {
    fn level(&self, num_id: u32, ilvl: u8) -> Option<LvlDef> {
        let abs = self.nums.get(&num_id)?;
        self.abstracts.get(abs)?.get(&ilvl).cloned()
    }
}

#[derive(Default)]
struct NumState {
    counters: HashMap<(u32, u8), u32>,
}

impl NumState {
    fn next_marker(&mut self, num: &Numbering, num_id: u32, ilvl: u8) -> String {
        let lower: Vec<(u32, u8)> = self
            .counters
            .keys()
            .filter(|(n, l)| *n == num_id && *l > ilvl)
            .cloned()
            .collect();
        for k in lower {
            self.counters.remove(&k);
        }
        let Some(abs_id) = num.nums.get(&num_id).copied() else {
            return "•".to_string();
        };
        let lvl = num
            .abstracts
            .get(&abs_id)
            .and_then(|m| m.get(&ilvl))
            .cloned()
            .unwrap_or_default();
        let start = lvl.start.max(1);
        let c = self.counters.entry((num_id, ilvl)).or_insert(start - 1);
        *c += 1;
        let current = *c;
        if lvl.fmt == "bullet" {
            return bullet_char(&lvl.text);
        }
        let text = if lvl.text.is_empty() {
            format!("%{}.", ilvl + 1)
        } else {
            lvl.text.clone()
        };
        let mut out = String::new();
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '%' {
                if let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
                    chars.next();
                    let l = d.saturating_sub(1) as u8;
                    let def = num.abstracts.get(&abs_id).and_then(|m| m.get(&l));
                    let fmt = def.map(|x| x.fmt.as_str()).unwrap_or("decimal");
                    let v = if l == ilvl {
                        current
                    } else {
                        *self
                            .counters
                            .get(&(num_id, l))
                            .unwrap_or(&def.map(|x| x.start).unwrap_or(1))
                    };
                    out.push_str(&format_counter(v, fmt));
                    continue;
                }
            }
            out.push(ch);
        }
        out
    }
}

fn bullet_char(text: &str) -> String {
    let ch = text.chars().next().unwrap_or('•');
    // Symbol / Wingdings 字体的私用区字符统一映射成通用圆点
    if ('\u{E000}'..='\u{F8FF}').contains(&ch) {
        "•".to_string()
    } else if ch == 'o' || ch == 'O' {
        "◦".to_string()
    } else {
        ch.to_string()
    }
}

fn format_counter(v: u32, fmt: &str) -> String {
    match fmt {
        "lowerLetter" => letters(v, false),
        "upperLetter" => letters(v, true),
        "lowerRoman" => roman(v).to_lowercase(),
        "upperRoman" => roman(v),
        "decimalZero" => format!("{v:02}"),
        "none" => String::new(),
        _ => v.to_string(),
    }
}

fn letters(mut n: u32, upper: bool) -> String {
    let mut s = String::new();
    while n > 0 {
        n -= 1;
        s.insert(0, (b'a' + (n % 26) as u8) as char);
        n /= 26;
    }
    if upper {
        s.to_uppercase()
    } else {
        s
    }
}

fn roman(mut n: u32) -> String {
    const T: &[(u32, &str)] = &[
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut s = String::new();
    for &(v, t) in T {
        while n >= v {
            s.push_str(t);
            n -= v;
        }
    }
    s
}

// ---------------------------------------------------------------------------
// 基础解析
// ---------------------------------------------------------------------------

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn twips_to_px(v: f32) -> f32 {
    v / TWIPS_PER_PX
}

fn parse_hex_color(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() < 6 {
        return None;
    }
    let v = u32::from_str_radix(&s[..6], 16).ok()?;
    Some([(v >> 16) as u8, ((v >> 8) & 255) as u8, (v & 255) as u8])
}

fn theme_color(name: &str) -> Option<[u8; 3]> {
    Some(match name {
        "text1" | "dk1" | "dark1" => [0, 0, 0],
        "background1" | "lt1" | "light1" => [255, 255, 255],
        "text2" | "dk2" | "dark2" => [0x1F, 0x39, 0x64],
        "background2" | "lt2" | "light2" => [0xEE, 0xEC, 0xE1],
        "accent1" => [0x44, 0x72, 0xC4],
        "accent2" => [0xED, 0x7D, 0x31],
        "accent3" => [0xA5, 0xA5, 0xA5],
        "accent4" => [0xFF, 0xC0, 0x00],
        "accent5" => [0x5B, 0x9B, 0xD5],
        "accent6" => [0x70, 0xAD, 0x47],
        "hyperlink" => LINK_COLOR,
        _ => return None,
    })
}

fn highlight_color(name: &str) -> Option<[u8; 3]> {
    Some(match name {
        "yellow" => [0xFF, 0xFF, 0x00],
        "green" => [0x00, 0xFF, 0x00],
        "cyan" => [0x00, 0xFF, 0xFF],
        "magenta" => [0xFF, 0x00, 0xFF],
        "blue" => [0x00, 0x00, 0xFF],
        "red" => [0xFF, 0x00, 0x00],
        "darkBlue" => [0x00, 0x00, 0x80],
        "darkCyan" => [0x00, 0x80, 0x80],
        "darkGreen" => [0x00, 0x80, 0x00],
        "darkMagenta" => [0x80, 0x00, 0x80],
        "darkRed" => [0x80, 0x00, 0x00],
        "darkYellow" => [0x80, 0x80, 0x00],
        "darkGray" => [0x80, 0x80, 0x80],
        "lightGray" => [0xC0, 0xC0, 0xC0],
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        _ => return None,
    })
}

fn toggle(el: &Element) -> Option<bool> {
    match el.attr("val") {
        None => Some(true),
        Some(v) => Some(!matches!(v, "0" | "false" | "off")),
    }
}

fn parse_rpr(el: &Element) -> RProps {
    let mut r = RProps::default();
    for c in &el.children {
        match local(&c.name) {
            "sz" => {
                if let Some(v) = c.attr("val").and_then(|v| v.parse::<f32>().ok()) {
                    r.sz = Some(v / 2.0);
                }
            }
            "b" => r.bold = toggle(c),
            "i" => r.italic = toggle(c),
            "u" => {
                let v = c.attr("val").unwrap_or("single");
                r.underline = Some(v != "none");
            }
            "strike" | "dstrike" => r.strike = toggle(c),
            "color" => {
                if let Some(v) = c.attr("val") {
                    if !v.eq_ignore_ascii_case("auto") {
                        if let Some(col) = parse_hex_color(v) {
                            r.color = Some(col);
                        }
                    }
                } else if let Some(tc) = c.attr("themeColor") {
                    if let Some(col) = theme_color(tc) {
                        r.color = Some(col);
                    }
                }
            }
            "highlight" => {
                if let Some(v) = c.attr("val") {
                    r.highlight = highlight_color(v);
                }
            }
            "shd" => {
                if let Some(v) = c.attr("fill") {
                    if !v.eq_ignore_ascii_case("auto") {
                        if let Some(col) = parse_hex_color(v) {
                            r.highlight = Some(col);
                        }
                    }
                }
            }
            "vertAlign" => {
                r.valign = match c.attr("val") {
                    Some("superscript") => Some(1),
                    Some("subscript") => Some(-1),
                    _ => None,
                };
            }
            _ => {}
        }
    }
    r
}

fn parse_ppr(el: &Element) -> PProps {
    let mut p = PProps::default();
    for c in &el.children {
        match local(&c.name) {
            "pStyle" => p.pstyle = c.attr("val").map(|s| s.to_string()),
            "jc" => {
                p.jc = match c.attr("val") {
                    Some("center") => Some(DAlign::Center),
                    Some("right") | Some("end") => Some(DAlign::Right),
                    Some("both") | Some("distribute") => Some(DAlign::Both),
                    _ => Some(DAlign::Left),
                };
            }
            "ind" => {
                if let Some(v) = c
                    .attr("left")
                    .or_else(|| c.attr("start"))
                    .and_then(|v| v.parse::<f32>().ok())
                {
                    p.left = Some(twips_to_px(v));
                }
                if let Some(v) = c
                    .attr("right")
                    .or_else(|| c.attr("end"))
                    .and_then(|v| v.parse::<f32>().ok())
                {
                    p.right = Some(twips_to_px(v));
                }
                if let Some(v) = c.attr("firstLine").and_then(|v| v.parse::<f32>().ok()) {
                    p.first = Some(twips_to_px(v));
                    p.hanging = None;
                }
                if let Some(v) = c.attr("hanging").and_then(|v| v.parse::<f32>().ok()) {
                    p.hanging = Some(twips_to_px(v));
                    p.first = None;
                }
            }
            "spacing" => {
                if let Some(v) = c.attr("before").and_then(|v| v.parse::<f32>().ok()) {
                    p.before = Some(twips_to_px(v));
                }
                if let Some(v) = c.attr("after").and_then(|v| v.parse::<f32>().ok()) {
                    p.after = Some(twips_to_px(v));
                }
                if let Some(v) = c.attr("line").and_then(|v| v.parse::<f32>().ok()) {
                    match c.attr("lineRule").unwrap_or("auto") {
                        "auto" => p.line_mult = Some((v / 240.0).max(0.5)),
                        _ => p.line_exact = Some(twips_to_px(v)),
                    }
                }
            }
            "numPr" => {
                let ilvl = c
                    .child("ilvl")
                    .and_then(|e| e.attr("val"))
                    .and_then(|v| v.parse::<u8>().ok())
                    .unwrap_or(0);
                let num_id = c
                    .child("numId")
                    .and_then(|e| e.attr("val"))
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(0);
                if num_id != 0 {
                    p.num = Some((num_id, ilvl));
                }
            }
            "outlineLvl" => {
                p.outline = c.attr("val").and_then(|v| v.parse::<u8>().ok());
            }
            "shd" => {
                if let Some(fill) = c.attr("fill") {
                    if !fill.eq_ignore_ascii_case("auto") {
                        if let Some(col) = parse_hex_color(fill) {
                            p.shading = Some(col);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    p
}

fn parse_border_el(el: &Element) -> Option<Option<BSide>> {
    let val = el.attr("val")?;
    if val == "none" || val == "nil" {
        return Some(None);
    }
    let sz = el
        .attr("sz")
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(4.0);
    let width = (sz / 8.0 * PX_PER_PT).max(0.75);
    let color = el
        .attr("color")
        .and_then(parse_hex_color)
        .unwrap_or([0, 0, 0]);
    Some(Some(BSide { color, width }))
}

fn parse_tbl_borders(el: &Element) -> TableBorders {
    let mut b = TableBorders::default();
    for c in &el.children {
        let slot = match local(&c.name) {
            "top" => &mut b.top,
            "bottom" => &mut b.bottom,
            "left" | "start" => &mut b.left,
            "right" | "end" => &mut b.right,
            "insideH" => &mut b.inside_h,
            "insideV" => &mut b.inside_v,
            _ => continue,
        };
        if let Some(v) = parse_border_el(c) {
            *slot = v;
        }
    }
    b
}

fn parse_styles(root: &Element) -> Styles {
    let mut st = Styles::default();
    if let Some(dd) = root.child("docDefaults") {
        if let Some(rpr) = dd.child("rPrDefault").and_then(|x| x.child("rPr")) {
            st.doc_r = parse_rpr(rpr);
        }
        if let Some(ppr) = dd.child("pPrDefault").and_then(|x| x.child("pPr")) {
            st.doc_p = parse_ppr(ppr);
        }
    }
    for s in root.children_named("style") {
        let ty = s.attr("type").unwrap_or("paragraph");
        let id = s.attr("styleId").unwrap_or("").to_string();
        if id.is_empty() {
            continue;
        }
        let name = s
            .child("name")
            .and_then(|n| n.attr("val"))
            .unwrap_or("")
            .to_string();
        let based_on = s
            .child("basedOn")
            .and_then(|b| b.attr("val"))
            .map(|v| v.to_string());
        match ty {
            "table" => {
                if let Some(tb) = s.child("tblPr").and_then(|tp| tp.child("tblBorders")) {
                    st.tables.insert(id, parse_tbl_borders(tb));
                }
            }
            "character" => {
                if let Some(rpr) = s.child("rPr") {
                    st.chars.insert(id, parse_rpr(rpr));
                }
            }
            "paragraph" | "numbering" => {
                let p = s.child("pPr").map(parse_ppr).unwrap_or_default();
                let r = s.child("rPr").map(parse_rpr).unwrap_or_default();
                st.paras.insert(
                    id,
                    StyleDef {
                        name,
                        based_on,
                        p,
                        r,
                    },
                );
            }
            _ => {}
        }
    }
    st
}

fn parse_numbering(root: &Element) -> Numbering {
    let mut n = Numbering::default();
    for abs in root.children_named("abstractNum") {
        let Some(abs_id) = abs.attr("abstractNumId").and_then(|v| v.parse::<u32>().ok()) else {
            continue;
        };
        let mut lvls = HashMap::new();
        for lvl in abs.children_named("lvl") {
            let ilvl = lvl
                .attr("ilvl")
                .and_then(|v| v.parse::<u8>().ok())
                .unwrap_or(0);
            let mut def = LvlDef::default();
            for c in &lvl.children {
                match local(&c.name) {
                    "start" => {
                        def.start = c
                            .attr("val")
                            .and_then(|v| v.parse::<u32>().ok())
                            .unwrap_or(1);
                    }
                    "numFmt" => def.fmt = c.attr("val").unwrap_or("decimal").to_string(),
                    "lvlText" => def.text = c.attr("val").unwrap_or("").to_string(),
                    "pPr" => {
                        if let Some(ind) = c.child("ind") {
                            if let Some(v) = ind
                                .attr("left")
                                .or_else(|| ind.attr("start"))
                                .and_then(|v| v.parse::<f32>().ok())
                            {
                                def.ind_left = Some(twips_to_px(v));
                            }
                            if let Some(v) = ind.attr("hanging").and_then(|v| v.parse::<f32>().ok()) {
                                def.hanging = Some(twips_to_px(v));
                            }
                        }
                    }
                    _ => {}
                }
            }
            lvls.insert(ilvl, def);
        }
        n.abstracts.insert(abs_id, lvls);
    }
    for num in root.children_named("num") {
        let Some(num_id) = num.attr("numId").and_then(|v| v.parse::<u32>().ok()) else {
            continue;
        };
        if let Some(abs_id) = num
            .child("abstractNumId")
            .and_then(|e| e.attr("val"))
            .and_then(|v| v.parse::<u32>().ok())
        {
            n.nums.insert(num_id, abs_id);
        }
    }
    n
}

fn heading_level_from_name(name: &str) -> Option<u8> {
    let lower = name.to_ascii_lowercase();
    if lower == "title" {
        return Some(1);
    }
    if let Some(rest) = lower.strip_prefix("heading ") {
        if let Ok(n) = rest.trim().parse::<u8>() {
            if (1..=9).contains(&n) {
                return Some(n);
            }
        }
    }
    // 中文版 Word 的样式名可能是“标题 1”
    if let Some(rest) = name.strip_prefix("标题") {
        if let Ok(n) = rest.trim().parse::<u8>() {
            if (1..=9).contains(&n) {
                return Some(n);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// DocxState：解析入口 + 图片纹理缓存
// ---------------------------------------------------------------------------

pub struct DocxState {
    pub doc: DocxDoc,
    media: HashMap<String, Vec<u8>>,
    textures: HashMap<String, Option<TextureHandle>>,
}

impl DocxState {
    pub fn new(bytes: &[u8]) -> Result<Self, String> {
        let mut zip = ZipArchive::new(Cursor::new(bytes))
            .map_err(|e| format!("不是有效的 docx（zip）文件：{e}"))?;
        let doc_xml = zip_str(&mut zip, "word/document.xml")
            .ok_or_else(|| "缺少 word/document.xml".to_string())?;
        let doc_root = xml::parse(&doc_xml).ok_or_else(|| "document.xml 解析失败".to_string())?;
        let body = doc_root
            .child("body")
            .ok_or_else(|| "document.xml 中没有 body".to_string())?;

        let styles = zip_str(&mut zip, "word/styles.xml")
            .and_then(|s| xml::parse(&s))
            .map(|r| parse_styles(&r))
            .unwrap_or_default();
        let numbering = zip_str(&mut zip, "word/numbering.xml")
            .and_then(|s| xml::parse(&s))
            .map(|r| parse_numbering(&r))
            .unwrap_or_default();

        // rels → 媒体文件
        let mut media = HashMap::new();
        if let Some(rels_root) =
            zip_str(&mut zip, "word/_rels/document.xml.rels").and_then(|s| xml::parse(&s))
        {
            for rel in rels_root.children_named("Relationship") {
                let id = rel.attr("Id").map(|s| s.to_string());
                let target = rel.attr("Target").map(|s| s.to_string());
                let (Some(id), Some(target)) = (id, target) else {
                    continue;
                };
                let path = word_path(&target);
                if path.contains("media/") {
                    let mut buf = Vec::new();
                    if let Ok(mut f) = zip.by_name(&path) {
                        if f.read_to_end(&mut buf).is_ok() {
                            media.insert(id, buf);
                        }
                    }
                }
            }
        }

        // 页面尺寸与页边距（取 body 末尾的 sectPr）
        let mut page_w_px = 11906.0 / TWIPS_PER_PX; // A4 宽 210mm
        let mut margins_px = [1440.0 / TWIPS_PER_PX; 4]; // 默认 1 英寸
        let mut sect = None;
        for c in &body.children {
            if local(&c.name) == "sectPr" {
                sect = Some(c);
            }
        }
        if let Some(sect) = sect {
            if let Some(sz) = sect.child("pgSz") {
                if let Some(w) = sz.attr("w").and_then(|v| v.parse::<f32>().ok()) {
                    if w > 1000.0 {
                        page_w_px = twips_to_px(w);
                    }
                }
            }
            if let Some(m) = sect.child("pgMar") {
                for (name, idx) in [("left", 0usize), ("top", 1), ("right", 2), ("bottom", 3)] {
                    if let Some(v) = m.attr(name).and_then(|v| v.parse::<f32>().ok()) {
                        margins_px[idx] = twips_to_px(v).max(0.0);
                    }
                }
            }
        }

        let mut ctx = PCtx {
            styles: &styles,
            numbering: &numbering,
            num_state: NumState::default(),
            media_ids: media.keys().cloned().collect(),
            default_pt: styles.fmt_code_pt(),
        };
        let mut blocks = Vec::new();
        parse_block_children(body, &mut ctx, &mut blocks);

        let doc = DocxDoc {
            page_w_px: page_w_px.max(120.0),
            margins_px,
            blocks,
        };
        Ok(DocxState {
            doc,
            media,
            textures: HashMap::new(),
        })
    }

    #[allow(dead_code)]
    pub fn block_count(&self) -> usize {
        self.doc.blocks.len()
    }

    fn ensure_texture(&mut self, ctx: &Context, rid: &str) {
        if self.textures.contains_key(rid) {
            return;
        }
        let tex = self.media.get(rid).and_then(|bytes| {
            let img = image::load_from_memory(bytes).ok()?;
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            if w == 0 || h == 0 || w > 6000 || h > 6000 {
                return None;
            }
            let color = egui::ColorImage::from_rgba_unmultiplied(
                [w as usize, h as usize],
                rgba.as_raw(),
            );
            Some(ctx.load_texture(
                format!("qv_docx_img_{rid}"),
                color,
                TextureOptions::LINEAR,
            ))
        });
        self.textures.insert(rid.to_string(), tex);
    }
}

fn zip_str(zip: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Option<String> {
    let mut f = zip.by_name(name).ok()?;
    let mut s = String::new();
    f.read_to_string(&mut s).ok()?;
    Some(s)
}

fn word_path(target: &str) -> String {
    let t = target.replace('\\', "/");
    if let Some(rest) = t.strip_prefix('/') {
        return rest.to_string();
    }
    let mut parts: Vec<&str> = vec!["word"];
    for seg in t.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

// ---------------------------------------------------------------------------
// 文档解析（段落 / 表格 / 列表 / 图片）
// ---------------------------------------------------------------------------

struct PCtx<'a> {
    styles: &'a Styles,
    numbering: &'a Numbering,
    num_state: NumState,
    media_ids: std::collections::HashSet<String>,
    default_pt: f32,
}

fn parse_block_children(parent: &Element, ctx: &mut PCtx, out: &mut Vec<DBlock>) {
    for c in &parent.children {
        match local(&c.name) {
            "p" => out.push(DBlock::Para(parse_para(c, ctx))),
            "tbl" => {
                if let Some(t) = parse_table(c, ctx) {
                    out.push(DBlock::Table(t));
                }
            }
            "sdt" => {
                if let Some(sc) = c.child("sdtContent") {
                    parse_block_children(sc, ctx, out);
                }
            }
            "customXml" => parse_block_children(c, ctx, out),
            _ => {}
        }
    }
}

fn resolve_run(r: &RProps, base: &RProps, default_pt: f32, heading: Option<u8>) -> RunProps {
    let m = merge_rp(base, r);
    let size = m.sz.unwrap_or(default_pt).max(1.0);
    let bold = m.bold.unwrap_or(heading.is_some());
    let color = m.color.or(if heading.is_some() {
        Some(HEADING_FALLBACK)
    } else {
        None
    });
    RunProps {
        font_size_pt: size,
        bold,
        italic: m.italic.unwrap_or(false),
        underline: m.underline.unwrap_or(false),
        strike: m.strike.unwrap_or(false),
        color,
        highlight: m.highlight,
        superscript: m.valign == Some(1),
        subscript: m.valign == Some(-1),
    }
}

fn push_text(inlines: &mut Vec<DInline>, text: String, props: RunProps) {
    if text.is_empty() {
        return;
    }
    if let Some(DInline::Text { text: last, props: lp }) = inlines.last_mut() {
        if same_run_props(lp, &props) {
            last.push_str(&text);
            return;
        }
    }
    inlines.push(DInline::Text { text, props });
}

fn same_run_props(a: &RunProps, b: &RunProps) -> bool {
    a.font_size_pt == b.font_size_pt
        && a.bold == b.bold
        && a.italic == b.italic
        && a.underline == b.underline
        && a.strike == b.strike
        && a.color == b.color
        && a.highlight == b.highlight
        && a.superscript == b.superscript
        && a.subscript == b.subscript
}

fn parse_para(p_el: &Element, ctx: &mut PCtx) -> Para {
    let direct = p_el
        .child("pPr")
        .map(parse_ppr)
        .unwrap_or_default();
    let (style_p, style_r, style_name) =
        ctx.styles.resolve_para(direct.pstyle.as_deref(), 0);
    let pp = merge_pp(&merge_pp(&ctx.styles.doc_p, &style_p), &direct);
    let base_r = merge_rp(&ctx.styles.doc_r, &style_r);

    let heading = heading_level_from_name(&style_name).or_else(|| {
        pp.outline.and_then(|o| if o < 9 { Some(o + 1) } else { None })
    });

    // 列表编号 / 项目符号
    let mut marker = None;
    let marker_x: f32;
    let mut num_left = None;
    let mut num_hanging = None;
    if let Some((num_id, ilvl)) = pp.num {
        let lvl = ctx.numbering.level(num_id, ilvl);
        if let Some(l) = &lvl {
            num_left = l.ind_left;
            num_hanging = l.hanging;
        }
        let text = ctx.num_state.next_marker(ctx.numbering, num_id, ilvl);
        marker = Some(format!("{text} "));
    }

    // 列表层级未定义缩进时给一个默认缩进，避免标记与正文重叠
    let fallback_indent = marker.is_some() && num_left.is_none() && pp.left.is_none();
    let left = pp
        .left
        .or(num_left)
        .unwrap_or(if fallback_indent { 24.0 } else { 0.0 })
        .max(0.0);
    let right = pp.right.unwrap_or(0.0).max(0.0);
    let hanging = num_hanging.unwrap_or(if fallback_indent { 18.0 } else { 0.0 });
    let (first, marker_xv) = if marker.is_some() {
        // 列表：标记在 left-hanging 处，正文从 left 开始
        (0.0, (left - hanging).max(0.0))
    } else {
        (pp.first.unwrap_or(0.0), 0.0)
    };
    marker_x = marker_xv;

    let mut inlines = Vec::new();
    parse_inline_container(p_el, &base_r, ctx, heading, false, &mut inlines);

    let mut max_font_pt = base_r.sz.unwrap_or(ctx.default_pt);
    for inl in &inlines {
        if let DInline::Text { props, .. } = inl {
            max_font_pt = max_font_pt.max(props.font_size_pt);
        }
    }
    if heading.is_some() {
        max_font_pt = max_font_pt.max(16.0);
    }

    Para {
        heading,
        align: pp.jc.unwrap_or(DAlign::Left),
        left,
        right,
        first,
        space_before: pp.before.unwrap_or(0.0),
        space_after: pp.after.unwrap_or(0.0),
        line_mult: pp.line_mult.unwrap_or(1.0),
        line_exact: pp.line_exact,
        marker,
        marker_x,
        shading: pp.shading,
        inlines,
        max_font_pt,
    }
}

fn parse_inline_container(
    parent: &Element,
    base_r: &RProps,
    ctx: &PCtx,
    heading: Option<u8>,
    link: bool,
    inlines: &mut Vec<DInline>,
) {
    for c in &parent.children {
        match local(&c.name) {
            "r" => {
                let rpr_direct = c.child("rPr").map(parse_rpr).unwrap_or_default();
                let rstyle = c
                    .child("rPr")
                    .and_then(|rp| rp.child("rStyle"))
                    .and_then(|s| s.attr("val"))
                    .and_then(|id| ctx.styles.chars.get(id));
                let mut base = base_r.clone();
                if let Some(cs) = rstyle {
                    base = merge_rp(&base, cs);
                }
                let mut props = resolve_run(&rpr_direct, &base, ctx.default_pt, heading);
                if link {
                    if props.color.is_none() {
                        props.color = Some(LINK_COLOR);
                    }
                    props.underline = true;
                }
                for rc in &c.children {
                    match local(&rc.name) {
                        "t" => push_text(inlines, rc.text.clone(), props.clone()),
                        "tab" => push_text(inlines, "    ".to_string(), props.clone()),
                        "br" | "cr" => inlines.push(DInline::Break),
                        "noBreakHyphen" => push_text(inlines, "\u{2011}".to_string(), props.clone()),
                        "drawing" => parse_drawing(rc, ctx, inlines),
                        "pict" => parse_pict(rc, ctx, inlines),
                        _ => {}
                    }
                }
            }
            "hyperlink" => {
                parse_inline_container(c, base_r, ctx, heading, true, inlines);
            }
            "fldSimple" => {
                parse_inline_container(c, base_r, ctx, heading, true, inlines);
            }
            "sdt" => {
                if let Some(sc) = c.child("sdtContent") {
                    parse_inline_container(sc, base_r, ctx, heading, link, inlines);
                }
            }
            "smartTag" | "ins" | "moveTo" | "customXml" => {
                parse_inline_container(c, base_r, ctx, heading, link, inlines);
            }
            _ => {}
        }
    }
}

fn parse_drawing(el: &Element, ctx: &PCtx, inlines: &mut Vec<DInline>) {
    let Some(blip) = el.find("blip") else {
        // 也可能是 VML 图片（imagedata）
        if let Some(img) = el.find("imagedata") {
            push_image_ref(img, ctx, inlines, None, None);
        }
        return;
    };
    let Some(rid) = blip
        .attr("embed")
        .or_else(|| blip.attr("link"))
        .map(|s| s.to_string())
    else {
        return;
    };
    let extent = el.find("extent");
    let w = extent
        .and_then(|e| e.attr("cx"))
        .and_then(|v| v.parse::<f64>().ok())
        .map(|v| (v as f32 / EMU_PER_PX).max(8.0));
    let h = extent
        .and_then(|e| e.attr("cy"))
        .and_then(|v| v.parse::<f64>().ok())
        .map(|v| (v as f32 / EMU_PER_PX).max(8.0));
    let alt = el
        .find("docPr")
        .and_then(|d| d.attr("descr").or_else(|| d.attr("name")))
        .unwrap_or("")
        .to_string();
    push_image_by_id(rid, w, h, alt, ctx, inlines);
}

fn parse_pict(el: &Element, ctx: &PCtx, inlines: &mut Vec<DInline>) {
    if let Some(img) = el.find("imagedata") {
        push_image_ref(img, ctx, inlines, None, None);
    }
}

fn push_image_ref(
    imagedata: &Element,
    ctx: &PCtx,
    inlines: &mut Vec<DInline>,
    w: Option<f32>,
    h: Option<f32>,
) {
    if let Some(rid) = imagedata
        .attr("id")
        .or_else(|| imagedata.attrs.iter().find(|(k, _)| k.ends_with(":id")).map(|(_, v)| v.as_str()))
        .map(|s| s.to_string())
    {
        push_image_by_id(rid, w, h, String::new(), ctx, inlines);
    }
}

fn push_image_by_id(
    rid: String,
    w: Option<f32>,
    h: Option<f32>,
    alt: String,
    ctx: &PCtx,
    inlines: &mut Vec<DInline>,
) {
    if !ctx.media_ids.contains(&rid) {
        return;
    }
    let (w, h) = match (w, h) {
        (Some(w), Some(h)) => (w, h),
        _ => (220.0, 160.0),
    };
    inlines.push(DInline::Image { rid, w, h, alt });
}

fn parse_table(tbl_el: &Element, ctx: &mut PCtx) -> Option<DTable> {
    let tbl_pr = tbl_el.child("tblPr");
    let mut borders = tbl_pr
        .and_then(|tp| tp.child("tblBorders"))
        .map(parse_tbl_borders);
    if borders.is_none() {
        if let Some(style_id) = tbl_pr
            .and_then(|tp| tp.child("tblStyle"))
            .and_then(|s| s.attr("val"))
        {
            borders = ctx.styles.tables.get(style_id).cloned();
        }
    }
    let tb = borders.unwrap_or_default();

    // 单元格默认边距（Word 默认左右 108 twips、上下 0）
    let mut mar = [twips_to_px(108.0), 0.0, twips_to_px(108.0), 0.0];
    if let Some(cm) = tbl_pr.and_then(|tp| tp.child("tblCellMar")) {
        for (name, idx) in [
            ("left", 0usize),
            ("start", 0),
            ("top", 1),
            ("right", 2),
            ("end", 2),
            ("bottom", 3),
        ] {
            if let Some(el) = cm.child(name) {
                if let Some(w) = el.attr("w").and_then(|v| v.parse::<f32>().ok()) {
                    mar[idx] = twips_to_px(w);
                }
            }
        }
    }

    // 列宽
    let mut grid: Vec<f32> = Vec::new();
    if let Some(g) = tbl_el.child("tblGrid") {
        for gc in g.children_named("gridCol") {
            grid.push(
                gc.attr("w")
                    .and_then(|v| v.parse::<f32>().ok())
                    .map(twips_to_px)
                    .unwrap_or(0.0),
            );
        }
    }

    let mut rows: Vec<DTRow> = Vec::new();
    // vMerge restart 的起点：列号 → (行下标, 单元格下标)
    let mut active: HashMap<u32, (usize, usize)> = HashMap::new();

    for tr in tbl_el.children_named("tr") {
        let tr_pr = tr.child("trPr");
        let height = tr_pr
            .and_then(|p| p.child("trHeight"))
            .and_then(|h| h.attr("val"))
            .and_then(|v| v.parse::<f32>().ok())
            .map(twips_to_px)
            .filter(|h| *h > 0.0);
        let header = tr_pr
            .map(|p| p.child("tblHeader").is_some())
            .unwrap_or(false);

        let mut cells: Vec<DTCell> = Vec::new();
        let mut col_cursor: u32 = 0;

        for tc in tr.children_named("tc") {
            let tc_pr = tc.child("tcPr");
            let grid_span = tc_pr
                .and_then(|p| p.child("gridSpan"))
                .and_then(|g| g.attr("val"))
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(1)
                .max(1);
            let vmerge_el = tc_pr.and_then(|p| p.child("vMerge"));
            let vmerge_restart = vmerge_el
                .map(|v| v.attr("val") == Some("restart"))
                .unwrap_or(false);
            let vmerge_continue = vmerge_el.is_some() && !vmerge_restart;

            // 行高
            let tc_w = tc_pr
                .and_then(|p| p.child("tcW"))
                .and_then(|w| w.attr("w"))
                .and_then(|v| v.parse::<f32>().ok())
                .map(twips_to_px);

            // 覆写边框
            let mut cell_borders = BorderSides {
                left: tb.left,
                right: tb.right,
                top: tb.top,
                bottom: tb.bottom,
            };
            if let Some(tcb) = tc_pr.and_then(|p| p.child("tcBorders")) {
                for side in &tcb.children {
                    let slot = match local(&side.name) {
                        "left" | "start" => &mut cell_borders.left,
                        "right" | "end" => &mut cell_borders.right,
                        "top" => &mut cell_borders.top,
                        "bottom" => &mut cell_borders.bottom,
                        _ => continue,
                    };
                    if let Some(v) = parse_border_el(side) {
                        *slot = v;
                    }
                }
            }
            // 表格内部横线/竖线覆盖：内部右/左边用 insideV，上下用 insideH
            if grid_span > 0 {
                if cell_borders.right.is_none() && col_cursor > 0 {
                    // 保持表格左侧/右侧外框，中间列使用 insideV
                }
            }

            let fill = tc_pr
                .and_then(|p| p.child("shd"))
                .and_then(|s| s.attr("fill"))
                .filter(|f| !f.eq_ignore_ascii_case("auto"))
                .and_then(parse_hex_color);
            let valign = match tc_pr.and_then(|p| p.child("vAlign")).and_then(|v| v.attr("val")) {
                Some("center") => 1,
                Some("bottom") => 2,
                _ => 0,
            };

            if vmerge_continue {
                if let Some(&(ri, ci)) = active.get(&col_cursor) {
                    if let Some(row) = rows.get_mut(ri) {
                        if let Some(origin) = row.cells.get_mut(ci) {
                            origin.row_span += 1;
                        }
                    }
                }
                cells.push(DTCell {
                    start_col: col_cursor,
                    col_span: grid_span,
                    row_span: 1,
                    cover: true,
                    fill: None,
                    valign,
                    borders: BorderSides::default(),
                    paras: Vec::new(),
                });
                col_cursor += grid_span;
                continue;
            }

            let mut paras = Vec::new();
            parse_cell_blocks(tc, ctx, &mut paras);

            let cell_idx = cells.len();
            if vmerge_restart {
                active.insert(col_cursor, (rows.len(), cell_idx));
            } else {
                // 普通单元格：清除被它覆盖列上的 vMerge 延续
                for c in col_cursor..col_cursor + grid_span {
                    active.remove(&c);
                }
            }

            cells.push(DTCell {
                start_col: col_cursor,
                col_span: grid_span,
                row_span: 1,
                cover: false,
                fill,
                valign,
                borders: cell_borders,
                paras,
            });
            // 若网格缺失列宽，用 tcW 记录
            if grid.len() < (col_cursor + grid_span) as usize {
                if let Some(w) = tc_w {
                    grid.resize((col_cursor + grid_span) as usize, 0.0);
                    grid[(col_cursor + grid_span - 1) as usize] = w;
                }
            }
            col_cursor += grid_span;
        }
        rows.push(DTRow {
            cells,
            height,
            header,
        });
    }

    if rows.is_empty() {
        return None;
    }

    // 修正列宽：grid 缺失/为 0 时按平均宽度补齐
    let max_cols = rows
        .iter()
        .flat_map(|r| r.cells.iter().map(|c| c.start_col + c.col_span))
        .max()
        .unwrap_or(1)
        .max(1) as usize;
    if grid.len() < max_cols {
        grid.resize(max_cols, 0.0);
    }
    let zero_count = grid.iter().filter(|w| **w <= 0.0).count();
    if zero_count > 0 {
        let known: f32 = grid.iter().filter(|w| **w > 0.0).sum();
        let fill = if known > 0.0 {
            known / (grid.len() - zero_count) as f32
        } else {
            120.0
        };
        for w in grid.iter_mut() {
            if *w <= 0.0 {
                *w = fill;
            }
        }
    }

    Some(DTable {
        grid,
        rows,
        cell_mar: mar,
    })
}

fn parse_cell_blocks(tc: &Element, ctx: &mut PCtx, out: &mut Vec<Para>) {
    for c in &tc.children {
        match local(&c.name) {
            "p" => out.push(parse_para(c, ctx)),
            "tbl" => {
                // 嵌套表格：把其中的文本段落拍平
                let mut inner = Vec::new();
                parse_cell_blocks(c, ctx, &mut inner);
                out.extend(inner);
            }
            "sdt" => {
                if let Some(sc) = c.child("sdtContent") {
                    parse_cell_blocks(sc, ctx, out);
                }
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// 布局与绘制
// ---------------------------------------------------------------------------

enum LKind {
    Text {
        galley: Arc<Galley>,
        x: f32,
        color: Color32,
        anchor: f32,
    },
    Image {
        tex: Option<TextureHandle>,
        x: f32,
        w: f32,
        h: f32,
        alt: String,
    },
    Shape {
        x: f32,
        w: f32,
        h: f32,
        fill: Color32,
    },
    Table(TableLayout),
}

struct LItem {
    y: f32,
    #[allow(dead_code)]
    h: f32,
    kind: LKind,
}

struct TableCellLayout {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    fill: Option<Color32>,
    borders: BorderSides,
    galleys: Vec<(Arc<Galley>, f32, f32)>, // (galley, dx, dy) 相对单元格左上
    valign: u8,
    content_h: f32,
}

struct TableLayout {
    total_w: f32,
    total_h: f32,
    cells: Vec<TableCellLayout>,
}

fn docx_color(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn inline_font(props: &RunProps, k: f32) -> FontId {
    let mut pt = props.font_size_pt;
    if props.superscript || props.subscript {
        pt *= 0.62;
    }
    let px = pt * PX_PER_PT;
    if props.bold {
        bold_font(k, px)
    } else {
        body_font(k, px)
    }
}

fn inline_format(props: &RunProps, k: f32, pal: &Palette, line_px: f32) -> TextFormat {
    let color = props.color.map(docx_color).unwrap_or(pal.text);
    TextFormat {
        font_id: inline_font(props, k),
        color,
        background: props
            .highlight
            .map(docx_color)
            .unwrap_or(Color32::TRANSPARENT),
        italics: props.italic,
        underline: if props.underline {
            Stroke::new(1.0, color)
        } else {
            Stroke::NONE
        },
        strikethrough: if props.strike {
            Stroke::new(1.0, color)
        } else {
            Stroke::NONE
        },
        line_height: Some(line_px),
        ..Default::default()
    }
}

/// 段落内联构建成 LayoutJob（图片在 layout_para 中单独拆分）。
fn build_text_job(
    inlines: &[DInline],
    k: f32,
    pal: &Palette,
    wrap_w: f32,
    align: DAlign,
    line_exact: Option<f32>,
    line_mult: f32,
    default_pt: f32,
) -> (LayoutJob, f32) {
    let mut job = LayoutJob::default();
    job.wrap = TextWrapping {
        max_width: wrap_w.max(20.0),
        ..Default::default()
    };
    match align {
        DAlign::Left => job.halign = Align::LEFT,
        DAlign::Center => job.halign = Align::Center,
        DAlign::Right => job.halign = Align::RIGHT,
        DAlign::Both => {
            job.halign = Align::LEFT;
            job.justify = true;
        }
    }
    let mut max_pt = default_pt;
    for inl in inlines {
        match inl {
            DInline::Text { text, props } => {
                max_pt = max_pt.max(props.font_size_pt);
                let line_px = line_exact
                    .map(|lx| lx * k)
                    .unwrap_or(props.font_size_pt * PX_PER_PT * 1.38 * line_mult * k);
                let fmt = inline_format(props, k, pal, line_px);
                job.append(text, 0.0, fmt);
            }
            DInline::Break => {
                let line_px = line_exact
                    .map(|lx| lx * k)
                    .unwrap_or(default_pt * PX_PER_PT * 1.38 * line_mult * k);
                let fmt = TextFormat {
                    line_height: Some(line_px),
                    font_id: body_font(k, default_pt * PX_PER_PT),
                    ..Default::default()
                };
                job.append("\n", 0.0, fmt);
            }
            DInline::Image { .. } => {}
        }
    }
    (job, max_pt)
}

fn text_anchor(align: DAlign, wrap_w: f32) -> f32 {
    match align {
        DAlign::Center => wrap_w * 0.5,
        DAlign::Right => wrap_w,
        _ => 0.0,
    }
}

fn layout_para(
    p: &Para,
    content_w: f32,
    k: f32,
    painter: &Painter,
    state: &DocxState,
    pal: &Palette,
    y: &mut f32,
    items: &mut Vec<LItem>,
) {
    *y += p.space_before * k;
    let para_top = *y;
    let mut temp: Vec<LItem> = Vec::new();
    let mut cy = para_top;

    let left = p.left * k;
    let right = p.right * k;
    let wrap_w = (content_w - left - right).max(40.0);

    // 列表标记
    if let Some(marker) = &p.marker {
        let mut mj = LayoutJob::default();
        mj.wrap = TextWrapping {
            max_width: f32::INFINITY,
            ..Default::default()
        };
        let pt = 11.0f32.max(p.max_font_pt.min(12.0));
        let line_px = pt * PX_PER_PT * 1.38 * p.line_mult * k;
        let fmt = TextFormat {
            font_id: body_font(k, pt * PX_PER_PT),
            color: pal.text,
            line_height: Some(line_px),
            ..Default::default()
        };
        mj.append(marker.trim_end(), 0.0, fmt);
        let g = painter.layout_job(mj);
        let h = g.size().y;
        temp.push(LItem {
            y: cy,
            h,
            kind: LKind::Text {
                galley: g,
                x: p.marker_x,
                color: pal.text,
                anchor: 0.0,
            },
        });
    }

    // 按图片切分文本段
    let mut seg_start = 0usize;
    let flush_text = |inlines: &[DInline],
                      cy: &mut f32,
                      temp: &mut Vec<LItem>| {
        if inlines.is_empty() {
            return;
        }
        let any_non_image = inlines.iter().any(|i| !matches!(i, DInline::Image { .. }));
        if !any_non_image {
            return;
        }
        let (mut job, max_pt) = build_text_job(
            inlines,
            k,
            pal,
            wrap_w,
            p.align,
            p.line_exact,
            p.line_mult,
            p.max_font_pt,
        );
        // 首行缩进：TextFormat 没有 leading_space，用全角空格前缀近似（随同一段落换行）
        if p.first > 0.0 && p.marker.is_none() {
            let ch_px = (p.max_font_pt * PX_PER_PT * k).max(1.0);
            let n = ((p.first * k) / ch_px).round().clamp(1.0, 8.0) as usize;
            if let Some(first_sec) = job.sections.first() {
                let fmt0 = first_sec.format.clone();
                let prefix = "　".repeat(n);
                let mut nj = LayoutJob::default();
                nj.wrap = job.wrap;
                nj.halign = job.halign;
                nj.justify = job.justify;
                nj.append(&prefix, 0.0, fmt0);
                let offset = prefix.len();
                for mut sec in job.sections.drain(..) {
                    sec.byte_range.start += offset;
                    sec.byte_range.end += offset;
                    nj.sections.push(sec);
                }
                nj.text = format!("{prefix}{}", job.text);
                job = nj;
            }
        }
        let g = painter.layout_job(job);
        let h = g.size().y.max(max_pt * PX_PER_PT * k);
        temp.push(LItem {
            y: *cy,
            h,
            kind: LKind::Text {
                galley: g,
                x: left,
                color: pal.text,
                anchor: text_anchor(p.align, wrap_w),
            },
        });
        *cy += h;
    };

    for (i, inl) in p.inlines.iter().enumerate() {
        if let DInline::Image { rid, w, h, alt } = inl {
            flush_text(&p.inlines[seg_start..i], &mut cy, &mut temp);
            seg_start = i + 1;
            let zoom_k = k;
            let iw = (w * zoom_k).min(wrap_w.max(60.0));
            let ih = (h * zoom_k) * (iw / (w * zoom_k).max(1.0));
            let x = match p.align {
                DAlign::Center => left + (wrap_w - iw).max(0.0) * 0.5,
                DAlign::Right => left + (wrap_w - iw).max(0.0),
                _ => left,
            };
            let tex = state.textures.get(rid).cloned().flatten();
            temp.push(LItem {
                y: cy,
                h: ih,
                kind: LKind::Image {
                    tex,
                    x,
                    w: iw,
                    h: ih,
                    alt: alt.clone(),
                },
            });
            cy += ih + 4.0 * k;
        }
    }
    flush_text(&p.inlines[seg_start..], &mut cy, &mut temp);

    if temp.is_empty() {
        // 空段落：保留一行高度
        let line_h = p.max_font_pt * PX_PER_PT * 1.38 * p.line_mult * k;
        cy += line_h;
    }
    let para_bottom = cy.max(para_top + 1.0);

    if let Some(sh) = p.shading {
        items.push(LItem {
            y: para_top,
            h: para_bottom - para_top,
            kind: LKind::Shape {
                x: 0.0,
                w: content_w,
                h: para_bottom - para_top,
                fill: docx_color(sh),
            },
        });
    }
    items.extend(temp);
    *y = para_bottom + p.space_after * k;
}

fn layout_table(
    t: &DTable,
    content_w: f32,
    k: f32,
    painter: &Painter,
    state: &DocxState,
    pal: &Palette,
    y: &mut f32,
    items: &mut Vec<LItem>,
) {
    *y += 4.0 * k;
    let table_top = *y;

    // 列宽：@1x 像素 → 缩放
    let ncols = t.grid.len().max(1);
    let sum_w: f32 = t.grid.iter().sum();
    let target_at1x = content_w / k;
    let scale = if sum_w > target_at1x && sum_w > 0.0 {
        target_at1x / sum_w
    } else {
        1.0
    };
    let col_w: Vec<f32> = t
        .grid
        .iter()
        .map(|w| (w * scale * k).max(4.0))
        .collect();
    let mut col_x: Vec<f32> = Vec::with_capacity(ncols + 1);
    col_x.push(0.0);
    for w in &col_w {
        col_x.push(col_x.last().unwrap() + w);
    }
    let total_w = *col_x.last().unwrap_or(&0.0);

    let mar = [
        t.cell_mar[0] * k,
        t.cell_mar[1] * k,
        t.cell_mar[2] * k,
        t.cell_mar[3] * k,
    ];

    // 每个单元格先排好文本 galley
    struct PendingCell {
        start_col: u32,
        col_span: u32,
        row_span: u32,
        fill: Option<Color32>,
        valign: u8,
        borders: BorderSides,
        galleys: Vec<(Arc<Galley>, f32, f32)>,
        content_h: f32,
        cover: bool,
    }
    let mut pending: Vec<Vec<PendingCell>> = Vec::new();
    for row in &t.rows {
        let mut pcells = Vec::new();
        for cell in &row.cells {
            let c1 = cell.start_col as usize;
            let c2 = ((cell.start_col + cell.col_span) as usize).min(ncols);
            let span_w = if c1 < col_x.len() && c2 < col_x.len() {
                col_x[c2] - col_x[c1]
            } else {
                col_w[0]
            };
            let inner_w = (span_w - mar[0] - mar[2]).max(10.0);
            let mut galleys: Vec<(Arc<Galley>, f32, f32)> = Vec::new();
            let mut ch = 0.0f32;
            if !cell.cover {
                for p in &cell.paras {
                    let has_text = p
                        .inlines
                        .iter()
                        .any(|i| matches!(i, DInline::Text { .. } | DInline::Break));
                    if !has_text {
                        ch += p.max_font_pt * PX_PER_PT * 1.38 * p.line_mult * k;
                        continue;
                    }
                    let (job, max_pt) = build_text_job(
                        &p.inlines,
                        k,
                        pal,
                        inner_w,
                        p.align,
                        p.line_exact,
                        p.line_mult,
                        p.max_font_pt,
                    );
                    let g = painter.layout_job(job);
                    let h = g.size().y.max(max_pt * PX_PER_PT * k);
                    let anchor = text_anchor(p.align, inner_w);
                    galleys.push((g, anchor, ch));
                    ch += h;
                    ch += p.space_after * k;
                }
            }
            let _ = state;
            pcells.push(PendingCell {
                start_col: cell.start_col,
                col_span: cell.col_span,
                row_span: cell.row_span,
                fill: cell.fill.map(docx_color),
                valign: cell.valign,
                borders: cell.borders,
                galleys,
                content_h: ch,
                cover: cell.cover,
            });
        }
        pending.push(pcells);
    }

    // 计算行高
    let mut row_h: Vec<f32> = vec![0.0; t.rows.len()];
    for (ri, row) in t.rows.iter().enumerate() {
        let mut h = row.height.map(|h| h * k).unwrap_or(0.0);
        for pc in &pending[ri] {
            if !pc.cover {
                h = h.max(pc.content_h + mar[1] + mar[3]);
            }
        }
        row_h[ri] = h.max(14.0 * k);
    }
    let mut row_y: Vec<f32> = Vec::with_capacity(row_h.len() + 1);
    row_y.push(0.0);
    for h in &row_h {
        row_y.push(row_y.last().unwrap() + h);
    }
    let total_h = *row_y.last().unwrap_or(&0.0);

    // 组装最终单元格布局
    let mut cells: Vec<TableCellLayout> = Vec::new();
    for (ri, pcells) in pending.iter().enumerate() {
        for pc in pcells {
            if pc.cover {
                continue;
            }
            let c1 = pc.start_col as usize;
            let c2 = ((pc.start_col + pc.col_span) as usize).min(ncols);
            let r2 = ((ri + pc.row_span as usize).min(row_y.len() - 1)).max(ri + 1);
            let x = col_x.get(c1).copied().unwrap_or(0.0);
            let w = col_x.get(c2).copied().unwrap_or(total_w) - x;
            let cy = row_y[ri];
            let h = row_y[r2] - cy;
            cells.push(TableCellLayout {
                x,
                y: cy,
                w,
                h,
                fill: pc.fill,
                borders: pc.borders,
                galleys: pc.galleys.clone(),
                valign: pc.valign,
                content_h: pc.content_h,
            });
        }
    }

    items.push(LItem {
        y: table_top,
        h: total_h,
        kind: LKind::Table(TableLayout {
            total_w,
            total_h,
            cells,
        }),
    });

    *y = table_top + total_h + 6.0 * k;
}

fn paint_table(
    painter: &Painter,
    origin: Pos2,
    tl: &TableLayout,
    k: f32,
) {
    let _ = tl.total_w;
    let _ = tl.total_h;
    for cell in &tl.cells {
        let rect = Rect::from_min_size(
            Pos2::new(origin.x + cell.x, origin.y + cell.y),
            Vec2::new(cell.w, cell.h),
        );
        if let Some(fill) = cell.fill {
            painter.rect_filled(rect, 0.0, fill);
        }
        let bstroke = |b: &BSide| {
            Stroke::new(
                (b.width * k).max(0.75),
                Color32::from_rgb(b.color[0], b.color[1], b.color[2]),
            )
        };
        if let Some(b) = cell.borders.left {
            painter.line_segment([rect.left_top(), rect.left_bottom()], bstroke(&b));
        }
        if let Some(b) = cell.borders.right {
            painter.line_segment([rect.right_top(), rect.right_bottom()], bstroke(&b));
        }
        if let Some(b) = cell.borders.top {
            painter.line_segment([rect.left_top(), rect.right_top()], bstroke(&b));
        }
        if let Some(b) = cell.borders.bottom {
            painter.line_segment([rect.left_bottom(), rect.right_bottom()], bstroke(&b));
        }
        if cell.galleys.is_empty() {
            continue;
        }
        let pad_l = 0.0;
        let pad_t = 0.0;
        let inner_h = cell.h;
        let v_off = match cell.valign {
            1 => ((inner_h - cell.content_h) * 0.5).max(0.0),
            2 => (inner_h - cell.content_h - pad_t).max(0.0),
            _ => 0.0,
        };
        let cp = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
        for (g, anchor, dy) in &cell.galleys {
            let pos = Pos2::new(rect.left() + pad_l + *anchor, rect.top() + v_off + *dy);
            cp.galley(pos, g.clone(), Color32::PLACEHOLDER);
        }
    }
}

fn paint_item(painter: &Painter, it: &LItem, x0: f32, y0: f32, k: f32) {
    match &it.kind {
        LKind::Text {
            galley,
            x,
            color,
            anchor,
        } => {
            let pos = Pos2::new(x0 + x + anchor, y0 + it.y);
            painter.galley(pos, galley.clone(), *color);
        }
        LKind::Shape { x, w, h, fill } => {
            let rect = Rect::from_min_size(
                Pos2::new(x0 + x, y0 + it.y),
                Vec2::new(*w, *h),
            );
            painter.rect_filled(rect, 0.0, *fill);
        }
        LKind::Image {
            tex,
            x,
            w,
            h,
            alt,
        } => {
            let rect = Rect::from_min_size(Pos2::new(x0 + x, y0 + it.y), Vec2::new(*w, *h));
            if let Some(tex) = tex {
                painter.image(
                    tex.id(),
                    rect,
                    Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            } else {
                painter.rect_filled(rect, 2.0, Color32::from_rgb(0xF3, 0xF4, 0xF6));
                painter.rect_stroke(
                    rect,
                    2.0,
                    Stroke::new(1.0, Color32::from_rgb(0xD1, 0xD5, 0xDB)),
                    StrokeKind::Inside,
                );
                let label = if alt.is_empty() {
                    "[图片无法解码]".to_string()
                } else {
                    format!("[图片：{alt}]")
                };
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    label,
                    body_font(k, 12.0 * PX_PER_PT),
                    Color32::from_rgb(0x6B, 0x72, 0x80),
                );
            }
        }
        LKind::Table(tl) => {
            paint_table(painter, Pos2::new(x0, y0 + it.y), tl, k);
        }
    }
}

/// 入口：在 app.rs 的横向/纵向滚动容器里调用。
pub fn render_docx_view(
    ui: &mut Ui,
    ctx: &Context,
    state: &mut DocxState,
    zoom: f32,
    ui_scale: f32,
    pal: &Palette,
    _serial: u64,
) {
    let k = zoom * ui_scale;

    // 确保所有图片纹理已加载
    let mut rids: Vec<String> = Vec::new();
    collect_image_rids(&state.doc.blocks, &mut rids);
    for rid in rids {
        state.ensure_texture(ctx, &rid);
    }

    let doc = &state.doc;
    let page_w = doc.page_w_px * k;
    let ml = doc.margins_px[0] * k;
    let mt = doc.margins_px[1] * k;
    let mr = doc.margins_px[2] * k;
    let mb = doc.margins_px[3] * k;
    let content_w = (page_w - ml - mr).max(120.0);

    let probe_painter = ui.painter().clone();
    let mut items: Vec<LItem> = Vec::new();
    let mut y = mt + 4.0 * k;
    for block in &doc.blocks {
        match block {
            DBlock::Para(p) => {
                layout_para(p, content_w, k, &probe_painter, state, pal, &mut y, &mut items);
            }
            DBlock::Table(t) => {
                layout_table(t, content_w, k, &probe_painter, state, pal, &mut y, &mut items);
            }
        }
    }
    let total_h = y + mb + 12.0 * k;

    ui.add_space(12.0 * k);
    let (sheet_rect, _resp) = ui.allocate_exact_size(Vec2::new(page_w, total_h), Sense::hover());
    let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(sheet_rect));
    painter.rect_filled(sheet_rect, CornerRadius::same(2), Color32::WHITE);
    painter.rect_stroke(
        sheet_rect,
        CornerRadius::same(2),
        Stroke::new(1.0, pal.border),
        StrokeKind::Inside,
    );
    let x0 = sheet_rect.left() + ml;
    let y0 = sheet_rect.top();
    for it in &items {
        paint_item(&painter, it, x0, y0, k);
    }
    ui.add_space(12.0 * k);
}

fn collect_image_rids(blocks: &[DBlock], out: &mut Vec<String>) {
    for b in blocks {
        match b {
            DBlock::Para(p) => collect_para_rids(p, out),
            DBlock::Table(t) => {
                for row in &t.rows {
                    for cell in &row.cells {
                        for p in &cell.paras {
                            collect_para_rids(p, out);
                        }
                    }
                }
            }
        }
    }
}

fn collect_para_rids(p: &Para, out: &mut Vec<String>) {
    for inl in &p.inlines {
        if let DInline::Image { rid, .. } = inl {
            if !out.contains(rid) {
                out.push(rid.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twips_and_colors() {
        assert!((twips_to_px(1440.0) - 96.0).abs() < 0.01);
        assert_eq!(parse_hex_color("2F5496"), Some([0x2F, 0x54, 0x96]));
        assert_eq!(heading_level_from_name("heading 2"), Some(2));
        assert_eq!(heading_level_from_name("标题 3"), Some(3));
        assert_eq!(heading_level_from_name("Normal"), None);
    }

    #[test]
    fn counters() {
        assert_eq!(letters(1, false), "a");
        assert_eq!(letters(27, true), "AA");
        assert_eq!(roman(4), "IV");
    }
}
