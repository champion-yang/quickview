//! XLSX 原生工作表网格渲染：直接解析 workbook / styles / sharedStrings / worksheet XML，
//! 按列宽行高、数字格式、边框、填充、对齐绘制网格（而不是把表格线性化成 Markdown）。

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};

use eframe::egui::{
    self, Align, Color32, FontId, Painter, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use eframe::egui::text::LayoutJob;
use eframe::egui::TextFormat;

use crate::render::{body_font, bold_font, Palette};
use crate::xml::{self, Element};
use zip::ZipArchive;

/// 工作表最多渲染的行列数（防御超大表）。
pub const MAX_RENDER_ROWS: u32 = 5000;
pub const MAX_RENDER_COLS: u32 = 200;

const GRID_LINE: Color32 = Color32::from_rgb(0xD9, 0xDD, 0xE3);
const DEFAULT_COL_WIDTH_CHARS: f32 = 8.43;
const DEFAULT_ROW_HEIGHT_PT: f32 = 15.0;
const PX_PER_PT: f32 = 96.0 / 72.0;
const PX_PER_CHAR: f32 = 7.0;

// ---------------------------------------------------------------------------
// 数据模型
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct XlsxDoc {
    pub sheets: Vec<Sheet>,
}

impl XlsxDoc {
    pub fn sheet_count(&self) -> usize {
        self.sheets.len()
    }
}

#[derive(Debug, Clone)]
pub struct Sheet {
    pub name: String,
    /// 单元格（0 基：(row, col)）
    pub cells: HashMap<(u32, u32), Cell>,
    /// 合并区域（0 基，闭区间），按 XML 顺序
    pub merges: Vec<Merge>,
    /// 属于任意合并区域的单元格（含起点），普通循环跳过
    pub merged_cells: HashSet<(u32, u32)>,
    /// 自定义列宽（0 基列号，单位：像素@1x）
    pub col_widths: HashMap<u32, f32>,
    pub default_col_width_px: f32,
    /// 自定义行高（0 基行号，单位：像素@1x）
    pub row_heights: HashMap<u32, f32>,
    pub default_row_height_px: f32,
    pub show_grid: bool,
    pub max_row: u32,
    pub max_col: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct Merge {
    pub r1: u32,
    pub c1: u32,
    pub r2: u32,
    pub c2: u32,
}

#[derive(Debug, Clone)]
pub struct Cell {
    pub text: String,
    pub style: CellStyle,
    /// 数值 / 日期单元格：默认右对齐
    pub is_numeric: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CellStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub font_size_pt: f32,
    pub color: Option<[u8; 3]>,
    pub fill: Option<[u8; 3]>,
    pub align_h: Option<HAlign>,
    pub align_v: Option<VAlign>,
    pub wrap: bool,
    pub indent: u8,
    pub borders: BorderSides,
}

impl CellStyle {
    fn default_font() -> Self {
        CellStyle {
            font_size_pt: 11.0,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VAlign {
    Top,
    Center,
    Bottom,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BorderSides {
    pub left: Option<BSide>,
    pub right: Option<BSide>,
    pub top: Option<BSide>,
    pub bottom: Option<BSide>,
}

#[derive(Debug, Clone, Copy)]
pub struct BSide {
    pub color: [u8; 3],
    /// 逻辑像素宽度（1x）
    pub width: f32,
}

impl Sheet {
    fn col_width_px(&self, col: u32) -> f32 {
        match self.col_widths.get(&col) {
            Some(w) => *w,
            None => self.default_col_width_px,
        }
    }

    fn row_height_px(&self, row: u32) -> f32 {
        match self.row_heights.get(&row) {
            Some(h) => *h,
            None => self.default_row_height_px,
        }
    }
}

// ---------------------------------------------------------------------------
// 解析入口
// ---------------------------------------------------------------------------

impl XlsxDoc {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("不是有效的 xlsx（zip）文件：{e}"))?;

        // 共享字符串
        let shared = match zip_str(&mut zip, "xl/sharedStrings.xml") {
            Some(s) => xml::parse(&s)
                .map(|r| parse_shared_strings(&r))
                .unwrap_or_default(),
            None => Vec::new(),
        };

        // 样式
        let styles = match zip_str(&mut zip, "xl/styles.xml") {
            Some(s) => xml::parse(&s).map(|r| parse_styles(&r)).unwrap_or_default(),
            None => Styles::default(),
        };

        // 工作簿（表单顺序 + rels）
        let wb_xml = zip_str(&mut zip, "xl/workbook.xml").ok_or_else(|| "缺少 xl/workbook.xml".to_string())?;
        let wb = xml::parse(&wb_xml).ok_or_else(|| "xl/workbook.xml 解析失败".to_string())?;
        let rels = zip_str(&mut zip, "xl/_rels/workbook.xml.rels")
            .and_then(|s| xml::parse(&s))
            .map(|r| parse_rels(&r))
            .unwrap_or_default();

        let sheets_el = wb.child("sheets").ok_or_else(|| "工作簿中没有 worksheets 列表".to_string())?;
        let mut sheets = Vec::new();
        for (idx, sh) in sheets_el.children_named("sheet").enumerate() {
            let state = sh.attr("state").unwrap_or("visible");
            if state == "hidden" || state == "veryHidden" {
                continue;
            }
            let name = sh.attr("name").unwrap_or("Sheet").to_string();
            let rid = sh
                .attr("r:id")
                .or_else(|| sh.attrs.iter().find(|(k, _)| k.ends_with(":id")).map(|(_, v)| v.as_str()))
                .map(|s| s.to_string());
            let target = rid
                .as_deref()
                .and_then(|id| rels.get(id).cloned())
                .or_else(|| Some(format!("worksheets/sheet{}.xml", idx + 1)));

            let mut parsed = None;
            if let Some(t) = target {
                let full = xl_path(&t);
                if let Some(s) = zip_str(&mut zip, &full) {
                    if let Some(root) = xml::parse(&s) {
                        parsed = Some(parse_worksheet(&root, &styles, &shared, name.clone()));
                    }
                }
            }
            if let Some(sheet) = parsed {
                sheets.push(sheet);
            }
        }
        if sheets.is_empty() {
            return Err("未能解析出任何工作表".to_string());
        }
        Ok(XlsxDoc { sheets })
    }
}

fn zip_str(zip: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Option<String> {
    let mut f = zip.by_name(name).ok()?;
    let mut s = String::new();
    f.read_to_string(&mut s).ok()?;
    Some(s)
}

/// 把 rels 里的相对路径（如 `worksheets/sheet1.xml`、`/xl/worksheets/sheet1.xml`、`../xl/...`）规整成 zip 内路径。
fn xl_path(target: &str) -> String {
    let t = target.replace('\\', "/");
    if let Some(rest) = t.strip_prefix('/') {
        return rest.to_string();
    }
    // 相对 xl/ 目录解析 `../`
    let mut parts: Vec<&str> = vec!["xl"];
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

fn parse_rels(root: &Element) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for rel in root.children_named("Relationship") {
        let id = rel.attr("Id").or_else(|| rel.attr("id"));
        let target = rel.attr("Target").or_else(|| rel.attr("target"));
        if let (Some(id), Some(t)) = (id, target) {
            map.insert(id.to_string(), t.to_string());
        }
    }
    map
}

// ---------------------------------------------------------------------------
// sharedStrings.xml
// ---------------------------------------------------------------------------

fn parse_shared_strings(root: &Element) -> Vec<String> {
    root.children_named("si")
        .map(|si| {
            let mut s = String::new();
            collect_text_nodes(si, &mut s);
            s
        })
        .collect()
}

fn collect_text_nodes(el: &Element, out: &mut String) {
    for c in &el.children {
        let local = c.name.rsplit(':').next().unwrap_or(&c.name);
        if local == "t" {
            out.push_str(&c.text);
        } else if local != "rPh" {
            // 跳过注音（rPh），其余（r / is 等）递归
            collect_text_nodes(c, out);
        }
    }
}

// ---------------------------------------------------------------------------
// styles.xml
// ---------------------------------------------------------------------------

const THEME_COLORS: [[u8; 3]; 12] = [
    [0xFF, 0xFF, 0xFF], // 0 lt1
    [0x00, 0x00, 0x00], // 1 dk1
    [0xE7, 0xE6, 0xE6], // 2 lt2
    [0x44, 0x54, 0x6A], // 3 dk2
    [0x44, 0x72, 0xC4], // 4 accent1
    [0xED, 0x7D, 0x31], // 5 accent2
    [0xA5, 0xA5, 0xA5], // 6 accent3
    [0xFF, 0xC0, 0x00], // 7 accent4
    [0x5B, 0x9B, 0xD5], // 8 accent5
    [0x70, 0xAD, 0x47], // 9 accent6
    [0x05, 0x63, 0xC1], // 10 hlink
    [0x95, 0x4F, 0x72], // 11 folHlink
];

/// 常用 indexed 调色板（0..=63 中常用项；64/65 = 自动黑/白）。
fn indexed_color(i: u32) -> Option<[u8; 3]> {
    match i {
        0 => Some([0, 0, 0]),
        1 => Some([255, 255, 255]),
        2 => Some([255, 0, 0]),
        3 => Some([0, 255, 0]),
        4 => Some([0, 0, 255]),
        5 => Some([255, 255, 0]),
        6 => Some([255, 0, 255]),
        7 => Some([0, 255, 255]),
        8 => Some([0, 0, 0]),
        9 => Some([255, 255, 255]),
        16 => Some([128, 0, 0]),
        17 => Some([0, 128, 0]),
        18 => Some([0, 0, 128]),
        19 => Some([128, 128, 0]),
        20 => Some([128, 0, 128]),
        21 => Some([0, 128, 128]),
        22 => Some([192, 192, 192]),
        23 => Some([128, 128, 128]),
        24 => Some([153, 153, 255]),
        25 => Some([153, 51, 102]),
        26 => Some([255, 255, 204]),
        43 => Some([204, 255, 255]),
        44 => Some([255, 153, 204]),
        51 => Some([204, 204, 255]),
        52 => Some([255, 204, 153]),
        53 => Some([204, 153, 102]),
        64 => Some([0, 0, 0]),
        65 => Some([255, 255, 255]),
        _ => None,
    }
}

fn parse_color(el: &Element) -> Option<[u8; 3]> {
    if el.attr_bool("auto") {
        return None;
    }
    let mut col = None;
    if let Some(rgb) = el.attr("rgb") {
        let hex = rgb.trim().trim_start_matches('#');
        let hex = if hex.len() == 8 { &hex[2..] } else { hex };
        if hex.len() == 6 {
            if let Ok(v) = u32::from_str_radix(hex, 16) {
                col = Some([(v >> 16) as u8, (v >> 8) as u8, v as u8]);
            }
        }
    }
    if col.is_none() {
        if let Some(th) = el.attr("theme").and_then(|t| t.trim().parse::<usize>().ok()) {
            col = THEME_COLORS.get(th).copied();
        }
    }
    if col.is_none() {
        if let Some(ix) = el.attr("indexed").and_then(|t| t.trim().parse::<u32>().ok()) {
            col = indexed_color(ix);
        }
    }
    if let Some(mut c) = col {
        if let Some(tint) = el.attr("tint").and_then(|t| t.trim().parse::<f32>().ok()) {
            for ch in &mut c {
                let f = *ch as f32;
                let v = if tint < 0.0 {
                    f * (1.0 + tint)
                } else {
                    f + (255.0 - f) * tint
                };
                *ch = v.clamp(0.0, 255.0) as u8;
            }
        }
        return Some(c);
    }
    None
}

#[derive(Debug, Clone, Copy, Default)]
struct FontDef {
    size_pt: f32,
    bold: bool,
    italic: bool,
    underline: bool,
    color: Option<[u8; 3]>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Xf {
    num_fmt_id: u32,
    font_id: usize,
    fill_id: usize,
    border_id: usize,
    align_h: Option<HAlign>,
    align_v: Option<VAlign>,
    wrap: bool,
    indent: u8,
}

#[derive(Debug, Clone, Default)]
struct Styles {
    num_fmts: HashMap<u32, String>,
    fonts: Vec<FontDef>,
    fills: Vec<Option<[u8; 3]>>,
    borders: Vec<BorderSides>,
    xfs: Vec<Xf>,
}

fn parse_styles(root: &Element) -> Styles {
    let mut st = Styles::default();

    if let Some(nfs) = root.child("numFmts") {
        for nf in nfs.children_named("numFmt") {
            if let (Some(id), Some(code)) = (nf.attr_i64("numFmtId"), nf.attr("formatCode")) {
                st.num_fmts.insert(id as u32, code.to_string());
            }
        }
    }

    if let Some(fonts) = root.child("fonts") {
        for f in fonts.children_named("font") {
            let sz = f
                .child("sz")
                .and_then(|e| e.attr("val"))
                .and_then(|v| v.trim().parse::<f32>().ok())
                .unwrap_or(11.0);
            let color = f.child("color").and_then(parse_color);
            let underline = f
                .child("u")
                .map(|u| {
                    let v = u.attr("val").unwrap_or("single");
                    v != "none"
                })
                .unwrap_or(false);
            st.fonts.push(FontDef {
                size_pt: sz,
                bold: f.child("b").is_some(),
                italic: f.child("i").is_some(),
                underline,
                color,
            });
        }
    }

    if let Some(fills) = root.child("fills") {
        for fill in fills.children_named("fill") {
            let mut c = None;
            if let Some(pf) = fill.child("patternFill") {
                let pt = pf.attr("patternType").unwrap_or("none");
                if pt == "solid" {
                    if let Some(fg) = pf.child("fgColor") {
                        c = parse_color(fg);
                    }
                    if c.is_none() {
                        if let Some(bg) = pf.child("bgColor") {
                            c = parse_color(bg);
                        }
                    }
                }
            }
            st.fills.push(c);
        }
    }

    if let Some(borders) = root.child("borders") {
        for b in borders.children_named("border") {
            let mut sides = BorderSides::default();
            for (name, slot) in [
                ("left", 0usize),
                ("right", 1),
                ("top", 2),
                ("bottom", 3),
            ] {
                if let Some(el) = b.child(name) {
                    if let Some(style) = el.attr("style") {
                        if style == "none" {
                            continue;
                        }
                        let width = match style {
                            "medium" => 2.0,
                            "thick" => 3.0,
                            "double" => 3.0,
                            _ => 1.0,
                        };
                        let color = el.child("color").and_then(parse_color).unwrap_or([0, 0, 0]);
                        let side = Some(BSide { color, width });
                        match slot {
                            0 => sides.left = side,
                            1 => sides.right = side,
                            2 => sides.top = side,
                            _ => sides.bottom = side,
                        }
                    }
                }
            }
            st.borders.push(sides);
        }
    }

    if let Some(xfs) = root.child("cellXfs") {
        for xf in xfs.children_named("xf") {
            let mut x = Xf {
                num_fmt_id: xf.attr_i64("numFmtId").unwrap_or(0) as u32,
                font_id: xf.attr_i64("fontId").unwrap_or(0) as usize,
                fill_id: xf.attr_i64("fillId").unwrap_or(0) as usize,
                border_id: xf.attr_i64("borderId").unwrap_or(0) as usize,
                ..Default::default()
            };
            if let Some(al) = xf.child("alignment") {
                x.align_h = match al.attr("horizontal") {
                    Some("left") => Some(HAlign::Left),
                    Some("center") => Some(HAlign::Center),
                    Some("right") => Some(HAlign::Right),
                    Some("centerContinuous") => Some(HAlign::Center),
                    _ => None,
                };
                x.align_v = match al.attr("vertical") {
                    Some("top") => Some(VAlign::Top),
                    Some("center") => Some(VAlign::Center),
                    Some("bottom") => Some(VAlign::Bottom),
                    _ => None,
                };
                x.wrap = al.attr_bool("wrapText");
                x.indent = al
                    .attr("indent")
                    .and_then(|v| v.trim().parse::<u8>().ok())
                    .unwrap_or(0);
            }
            st.xfs.push(x);
        }
    }
    st
}

impl Styles {
    fn xf(&self, idx: usize) -> Xf {
        if idx == 0 {
            return self.xfs.first().copied().unwrap_or(Xf {
                font_id: 0,
                ..Default::default()
            });
        }
        self.xfs.get(idx).copied().unwrap_or_else(|| self.xf(0))
    }

    fn fmt_code(&self, num_fmt_id: u32) -> String {
        if let Some(c) = self.num_fmts.get(&num_fmt_id) {
            return c.clone();
        }
        builtin_format(num_fmt_id).unwrap_or("General").to_string()
    }

    fn resolve(&self, xf: &Xf) -> CellStyle {
        let font = self.fonts.get(xf.font_id).copied().unwrap_or(FontDef {
            size_pt: 11.0,
            ..Default::default()
        });
        CellStyle {
            bold: font.bold,
            italic: font.italic,
            underline: font.underline,
            font_size_pt: if font.size_pt > 0.0 { font.size_pt } else { 11.0 },
            color: font.color,
            fill: self.fills.get(xf.fill_id).copied().flatten(),
            align_h: xf.align_h,
            align_v: xf.align_v,
            wrap: xf.wrap,
            indent: xf.indent,
            borders: self.borders.get(xf.border_id).copied().unwrap_or_default(),
        }
    }
}

fn builtin_format(id: u32) -> Option<&'static str> {
    Some(match id {
        0 => "General",
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 => "yyyy/m/d",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 => "yyyy/m/d h:mm",
        27 | 28 | 29 | 30 | 31 | 34 | 35 | 36 => "yyyy\"年\"m\"月\"d\"日\"",
        32 | 33 => "h\"时\"mm\"分\"",
        37 => "#,##0 ;(#,##0)",
        38 => "#,##0 ;[Red](#,##0)",
        39 => "#,##0.00;(#,##0.00)",
        40 => "#,##0.00;[Red](#,##0.00)",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mm:ss.0",
        48 => "##0.0E+0",
        49 => "@",
        50 | 51 | 52 | 53 | 54 => "yyyy/m/d",
        55 => "h:mm",
        56 => "h:mm:ss",
        57 => "yyyy/m/d",
        58 => "m\"月\"d\"日\"",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// worksheet.xml
// ---------------------------------------------------------------------------

fn parse_ref(r: &str) -> Option<(u32, u32)> {
    let mut col: u32 = 0;
    let mut row: u32 = 0;
    let mut seen_digit = false;
    for ch in r.chars() {
        match ch {
            'A'..='Z' => {
                if seen_digit {
                    return None;
                }
                col = col.checked_mul(26)?.checked_add(ch as u32 - 64)?;
            }
            'a'..='z' => {
                if seen_digit {
                    return None;
                }
                col = col
                    .checked_mul(26)?
                    .checked_add((ch as u32 - 97) + 65 - 64)?;
            }
            '0'..='9' => {
                seen_digit = true;
                row = row.checked_mul(10)?.checked_add(ch as u32 - 48)?;
            }
            '$' => {}
            _ => return None,
        }
    }
    if row == 0 || col == 0 || !seen_digit {
        None
    } else {
        Some((row - 1, col - 1))
    }
}

fn parse_range(s: &str) -> Option<Merge> {
    let (a, b) = match s.split_once(':') {
        Some((a, b)) => (a, b),
        None => (s, s),
    };
    let (r1, c1) = parse_ref(a)?;
    let (r2, c2) = parse_ref(b)?;
    Some(Merge {
        r1: r1.min(r2),
        c1: c1.min(c2),
        r2: r1.max(r2),
        c2: c1.max(c2),
    })
}

fn parse_worksheet(root: &Element, styles: &Styles, shared: &[String], name: String) -> Sheet {
    let mut sheet = Sheet {
        name,
        cells: HashMap::new(),
        merges: Vec::new(),
        merged_cells: HashSet::new(),
        col_widths: HashMap::new(),
        default_col_width_px: DEFAULT_COL_WIDTH_CHARS * PX_PER_CHAR + 5.0,
        row_heights: HashMap::new(),
        default_row_height_px: DEFAULT_ROW_HEIGHT_PT * PX_PER_PT,
        show_grid: true,
        max_row: 0,
        max_col: 0,
    };

    if let Some(fp) = root.child("sheetFormatPr") {
        if let Some(h) = fp.attr("defaultRowHeight").and_then(|v| v.parse::<f32>().ok()) {
            if h > 0.0 {
                sheet.default_row_height_px = h * PX_PER_PT;
            }
        }
        let chars = fp
            .attr("defaultColWidth")
            .and_then(|v| v.parse::<f32>().ok())
            .or_else(|| fp.attr("baseColWidth").and_then(|v| v.parse::<f32>().ok()))
            .unwrap_or(DEFAULT_COL_WIDTH_CHARS);
        if chars > 0.0 {
            sheet.default_col_width_px = chars * PX_PER_CHAR + 5.0;
        }
    }

    if let Some(sv) = root.find("sheetView") {
        if sv.attr("showGridLines") == Some("0") || sv.attr("showGridLines") == Some("false") {
            sheet.show_grid = false;
        }
    }

    if let Some(cols) = root.child("cols") {
        for col in cols.children_named("col") {
            let min = col.attr_i64("min").unwrap_or(1).max(1) as u32 - 1;
            let max = col.attr_i64("max").unwrap_or(1).max(1) as u32 - 1;
            let hidden = col.attr_bool("hidden");
            let w_px = if hidden {
                0.0
            } else {
                let chars = col.attr("width").and_then(|v| v.parse::<f32>().ok()).unwrap_or(DEFAULT_COL_WIDTH_CHARS);
                chars * PX_PER_CHAR + 5.0
            };
            // 防止巨大范围占用内存
            if max.saturating_sub(min) <= 1024 {
                for c in min..=max {
                    sheet.col_widths.insert(c, w_px);
                }
            }
        }
    }

    let mut max_row = 0u32;
    let mut max_col = 0u32;
    let mut has_any = false;

    if let Some(data) = root.child("sheetData") {
        for row in data.children_named("row") {
            let r_attr = row.attr("r").and_then(|v| v.parse::<u32>().ok());
            let mut cur_row = r_attr.map(|r| r.saturating_sub(1));

            if let Some(ht) = row.attr("ht").and_then(|v| v.parse::<f32>().ok()) {
                if let Some(r) = cur_row {
                    let h_px = if row.attr_bool("hidden") { 0.0 } else { ht * PX_PER_PT };
                    sheet.row_heights.insert(r, h_px);
                }
            } else if row.attr_bool("hidden") {
                if let Some(r) = cur_row {
                    sheet.row_heights.insert(r, 0.0);
                }
            }

            for c in row.children_named("c") {
                let pos = c
                    .attr("r")
                    .and_then(parse_ref)
                    .or_else(|| cur_row.map(|r| (r, 0)));
                let Some((r, col)) = pos else { continue };
                // 无 r 属性的 c 依次递增列号
                cur_row = Some(r);
                let cell = parse_cell(c, r, col, styles, shared);
                if cell.is_some() {
                    has_any = true;
                    max_row = max_row.max(r);
                    max_col = max_col.max(col);
                    if let Some(cell) = cell {
                        sheet.cells.insert((r, col), cell);
                    }
                }
            }
        }
    }

    if let Some(mcs) = root.child("mergeCells") {
        for mc in mcs.children_named("mergeCell") {
            if let Some(m) = mc.attr("ref").and_then(parse_range) {
                let span_cells = (m.r2 - m.r1 + 1).saturating_mul(m.c2 - m.c1 + 1);
                if span_cells <= 100_000 {
                    for r in m.r1..=m.r2 {
                        for c in m.c1..=m.c2 {
                            sheet.merged_cells.insert((r, c));
                        }
                    }
                    max_row = max_row.max(m.r2);
                    max_col = max_col.max(m.c2);
                    sheet.merges.push(m);
                }
            }
        }
    }

    // 空表也给个默认范围，避免画布是 0×0
    if !has_any && sheet.merges.is_empty() {
        max_row = 19;
        max_col = 9;
    }
    sheet.max_row = max_row;
    sheet.max_col = max_col;
    sheet
}

fn parse_cell(c: &Element, _r: u32, _col: u32, styles: &Styles, shared: &[String]) -> Option<Cell> {
    let style_idx = c.attr("s").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
    let xf = styles.xf(style_idx);
    let mut style = styles.resolve(&xf);
    if style.font_size_pt <= 0.0 {
        style.font_size_pt = 11.0;
    }

    let t = c.attr("t").unwrap_or("n");
    let v_text = c.child("v").map(|v| v.text.trim().to_string());

    // 计算展示文本 + 数值标记
    let mut is_numeric = false;
    let mut text = String::new();
    match t {
        "s" => {
            let idx = v_text.as_deref().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
            text = shared.get(idx).cloned().unwrap_or_default();
        }
        "inlineStr" => {
            if let Some(is) = c.child("is") {
                collect_text_nodes(is, &mut text);
            }
        }
        "str" => {
            text = v_text.clone().unwrap_or_default();
        }
        "b" => {
            text = match v_text.as_deref() {
                Some("1") | Some("true") | Some("TRUE") => "TRUE".to_string(),
                _ => "FALSE".to_string(),
            };
        }
        "e" => {
            text = v_text.clone().unwrap_or_default();
        }
        "d" => {
            text = v_text.clone().unwrap_or_default();
        }
        _ => {
            // 数值（默认）
            if let Some(vs) = &v_text {
                if let Ok(val) = vs.parse::<f64>() {
                    let code = styles.fmt_code(xf.num_fmt_id);
                    text = format_number(val, &code);
                    is_numeric = true;
                } else {
                    text = vs.clone();
                }
            } else if let Some(f) = c.child("f") {
                let _ = f; // 公式但没有缓存值：留空
            }
        }
    }

    if text.is_empty() && c.child("f").is_none() && t == "n" && v_text.is_none() {
        // 只有样式（无值）的空单元格：保留以便绘制填充 / 边框
        return Some(Cell {
            text: String::new(),
            style,
            is_numeric: false,
        });
    }

    Some(Cell {
        text,
        style,
        is_numeric,
    })
}

// ---------------------------------------------------------------------------
// 数字 / 日期格式
// ---------------------------------------------------------------------------

/// 按 Excel 数字格式码格式化一个数值。
fn format_number(v: f64, code: &str) -> String {
    if !v.is_finite() {
        return "#NUM!".to_string();
    }
    let sections = split_sections(code);
    if sections.is_empty() || sections.iter().all(|s| s.trim().is_empty()) {
        return general_number(v);
    }
    let n = sections.len();
    let (sec, val, minus) = if n >= 3 {
        if v > 0.0 {
            (sections[0].as_str(), v, false)
        } else if v < 0.0 {
            (sections[1].as_str(), -v, false)
        } else {
            (sections[2].as_str(), 0.0, false)
        }
    } else if n == 2 {
        if v < 0.0 {
            (sections[1].as_str(), -v, false)
        } else {
            (sections[0].as_str(), v, false)
        }
    } else if v < 0.0 {
        (sections[0].as_str(), -v, true)
    } else {
        (sections[0].as_str(), v, false)
    };
    format_section(sec, val, minus)
}

fn split_sections(code: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut in_bracket = false;
    let mut escape = false;
    for ch in code.chars() {
        if escape {
            cur.push(ch);
            escape = false;
            continue;
        }
        match ch {
            '\\' if !in_quotes => {
                cur.push(ch);
                escape = true;
            }
            '"' => {
                in_quotes = !in_quotes;
                cur.push(ch);
            }
            '[' if !in_quotes => {
                in_bracket = true;
                cur.push(ch);
            }
            ']' if in_bracket => {
                in_bracket = false;
                cur.push(ch);
            }
            ';' if !in_quotes && !in_bracket => {
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(ch),
        }
    }
    out.push(cur);
    out
}

fn general_number(v: f64) -> String {
    if v == 0.0 {
        return "0".to_string();
    }
    if v.fract().abs() < 1e-9 && v.abs() < 1e15 {
        return format!("{}", v.round() as i64);
    }
    let s = format!("{:.10}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" {
        "0".to_string()
    } else {
        s.to_string()
    }
}

/// 去掉格式码中的 `[...]`（颜色/条件）、引号字面量与转义后的可见字符，用于判断日期/时间格式。
fn sanitized_letters(sec: &str) -> String {
    let mut out = String::new();
    let mut chars = sec.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                // 跳过引号字面量
                for c in chars.by_ref() {
                    if c == '"' {
                        break;
                    }
                }
            }
            '[' => {
                for c in chars.by_ref() {
                    if c == ']' {
                        break;
                    }
                }
            }
            '\\' => {
                chars.next();
            }
            '_' | '*' => {
                chars.next();
            }
            c => out.push(c.to_ascii_lowercase()),
        }
    }
    out
}

fn is_date_format(sec: &str) -> bool {
    let low = sanitized_letters(sec);
    if low.contains("am/pm") || low.contains("a/p") {
        return true;
    }
    if low.contains('y') || low.contains('d') || low.contains('h') || low.contains('s') {
        return true;
    }
    low.contains('m') && !low.contains('0') && !low.contains('#')
}

fn format_section(sec: &str, v: f64, minus: bool) -> String {
    let trimmed = sec.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("general") {
        let s = general_number(v);
        return if minus { format!("-{s}") } else { s };
    }
    if is_date_format(sec) {
        let s = format_date_value(v, sec);
        return if minus { format!("-{s}") } else { s };
    }

    // 找到占位符区间（跳过引号 / 方括号 / 转义）
    let mut start: Option<usize> = None;
    let mut end: usize = 0;
    let mut in_q = false;
    let mut in_b = false;
    let mut esc = false;
    let mut percent_count = 0usize;
    for (i, ch) in sec.char_indices() {
        if esc {
            esc = false;
            continue;
        }
        match ch {
            '\\' if !in_q => {
                esc = true;
            }
            '"' => in_q = !in_q,
            '[' if !in_q => in_b = true,
            ']' if in_b => in_b = false,
            '%' if !in_q && !in_b => percent_count += 1,
            '0' | '#' | '?' if !in_q && !in_b => {
                if start.is_none() {
                    start = Some(i);
                }
                end = i;
            }
            _ => {}
        }
    }

    let val = v * 100f64.powi(percent_count as i32);
    if let Some(st) = start {
        let prefix = unquote_literals(&sec[..st]);
        let body = &sec[st..=end];
        let body_end = end + sec[end..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(0);
        let suffix = unquote_literals(&sec[body_end..]);

        let (int_part, frac_part) = match body.split_once('.') {
            Some((a, b)) => (a, Some(b)),
            None => (body, None),
        };
        let int_clean: String = int_part.chars().filter(|c| matches!(c, '0' | '#' | '?' | ',')).collect();
        let grouping = int_clean.contains(',');
        let min_int_zeros = int_clean.chars().filter(|&c| c == '0').count();
        let (min_dec, max_dec) = match frac_part {
            Some(f) => {
                let digits: Vec<char> = f.chars().filter(|c| matches!(c, '0' | '#' | '?')).collect();
                let mn = digits.iter().filter(|&&c| c == '0').count();
                (mn, digits.len())
            }
            None => (0, 0),
        };
        let max_dec = max_dec.min(10);
        let min_dec = min_dec.min(max_dec);

        let sci = body.to_ascii_lowercase().contains("e+") || body.to_ascii_lowercase().contains("e-");

        let num_str = if sci {
            let s = format!("{:.*e}", max_dec, val);
            let (m, e) = s.split_once('e').unwrap_or((s.as_str(), "0"));
            let e_num: i32 = e.parse().unwrap_or(0);
            let sign = if e_num >= 0 { '+' } else { '-' };
            format!("{m}E{sign}{:02}", e_num.abs())
        } else {
            let mut fixed = format_fixed(val, min_dec, max_dec);
            if min_int_zeros > 0 {
                let int_len = fixed.split('.').next().map(|s| s.trim_start_matches('-').len()).unwrap_or(0);
                if int_len < min_int_zeros {
                    let pad = "0".repeat(min_int_zeros - int_len);
                    fixed = format!("{pad}{fixed}");
                }
            }
            if grouping {
                apply_grouping(&fixed)
            } else {
                fixed
            }
        };

        let mut out = String::new();
        if minus {
            out.push('-');
        }
        out.push_str(&prefix);
        out.push_str(&num_str);
        out.push_str(&suffix);
        out
    } else {
        // 没有数字占位符：可能全是字面量 / '@'（文本格式）
        let mut out = unquote_literals(sec);
        if minus && !out.is_empty() {
            out.insert(0, '-');
        }
        out
    }
}

/// 处理引号字面量、反斜杠转义、`_`（留空一格）、`*`（重复填充）；去掉 `[...]`。
fn unquote_literals(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                for c in chars.by_ref() {
                    if c == '"' {
                        break;
                    }
                    out.push(c);
                }
            }
            '[' => {
                for c in chars.by_ref() {
                    if c == ']' {
                        break;
                    }
                }
            }
            '\\' => {
                if let Some(c) = chars.next() {
                    out.push(c);
                }
            }
            '_' => {
                chars.next();
                out.push(' ');
            }
            '*' => {
                chars.next();
            }
            c => out.push(c),
        }
    }
    out
}

fn format_fixed(val: f64, min_dec: usize, max_dec: usize) -> String {
    let s = format!("{:.*}", max_dec, val);
    let (int_part, frac_part) = match s.split_once('.') {
        Some((a, b)) => (a, b),
        None => (s.as_str(), ""),
    };
    let mut frac = frac_part.to_string();
    while frac.len() > min_dec && frac.ends_with('0') {
        frac.pop();
    }
    if frac.is_empty() {
        int_part.to_string()
    } else {
        format!("{int_part}.{frac}")
    }
}

fn apply_grouping(s: &str) -> String {
    let (int_part, rest) = match s.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    let (sign, digits) = if let Some(d) = int_part.strip_prefix('-') {
        ("-", d)
    } else {
        ("", int_part)
    };
    let mut grouped = String::new();
    let len = digits.len();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    match rest {
        Some(r) => format!("{sign}{grouped}.{r}"),
        None => format!("{sign}{grouped}"),
    }
}

// ------------------------------ 日期 / 时间 ------------------------------

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Excel 序列日期 → (年, 月, 日)，考虑 1900 闰年 bug。
fn excel_date(serial_days: i64) -> (i64, u32, u32) {
    if serial_days >= 61 {
        civil_from_days(serial_days - 25_569)
    } else {
        civil_from_days(serial_days - 25_568)
    }
}

fn format_date_value(v: f64, sec: &str) -> String {
    let days_f = v.floor();
    let mut days = days_f as i64;
    let frac = v - days_f;
    let mut secs = (frac * 86_400.0).round() as i64;
    if secs >= 86_400 {
        secs -= 86_400;
        days += 1;
    }
    let (year, month, day) = excel_date(days);
    let hour = (secs / 3600) as u32;
    let minute = ((secs % 3600) / 60) as u32;
    let second = (secs % 60) as u32;
    let weekday = ((days - 25_569 + 4).rem_euclid(7)) as usize; // 0=Sun
    const WD_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const WD_LONG: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    const MON_SHORT: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    const MON_LONG: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let mon_idx = (month.saturating_sub(1) as usize).min(11);

    let low = sanitized_letters(sec);
    let has_ampm = low.contains("am/pm") || low.contains("a/p");
    let hour12 = if has_ampm {
        let h = hour % 12;
        if h == 0 { 12 } else { h }
    } else {
        hour
    };

    let mut out = String::new();
    let chars: Vec<char> = sec.chars().collect();
    let mut i = 0;
    let mut last_was_hour = false;
    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '"' => {
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    out.push(chars[i]);
                    i += 1;
                }
                i += 1;
                last_was_hour = false;
            }
            '\\' => {
                if i + 1 < chars.len() {
                    out.push(chars[i + 1]);
                }
                i += 2;
                last_was_hour = false;
            }
            '[' => {
                i += 1;
                while i < chars.len() && chars[i] != ']' {
                    i += 1;
                }
                i += 1;
                last_was_hour = false;
            }
            '_' | '*' => {
                i += 2;
                last_was_hour = false;
            }
            c if c.is_ascii_alphabetic() => {
                let lower = c.to_ascii_lowercase();
                // AM/PM 处理
                let rest: String = chars[i..].iter().collect::<String>().to_ascii_lowercase();
                if rest.starts_with("am/pm") {
                    out.push_str(if hour < 12 { "AM" } else { "PM" });
                    i += 5;
                    last_was_hour = false;
                    continue;
                }
                if rest.starts_with("a/p") {
                    out.push_str(if hour < 12 { "A" } else { "P" });
                    i += 3;
                    last_was_hour = false;
                    continue;
                }
                // 统计连续相同字母
                let mut j = i;
                while j < chars.len() && chars[j].to_ascii_lowercase() == lower {
                    j += 1;
                }
                let run = j - i;
                match lower {
                    'y' => {
                        if run >= 3 {
                            out.push_str(&format!("{year:04}"));
                        } else {
                            out.push_str(&format!("{:02}", year.rem_euclid(100)));
                        }
                        last_was_hour = false;
                    }
                    'm' => {
                        // 判断是分钟还是月份：前一个 token 是小时，或后一个 token 是秒
                        let next_is_sec = {
                            let mut k = j;
                            while k < chars.len() && (chars[k] == ':' || chars[k] == ' ') {
                                k += 1;
                            }
                            k < chars.len() && chars[k].to_ascii_lowercase() == 's'
                        };
                        if last_was_hour || next_is_sec {
                            if run >= 2 {
                                out.push_str(&format!("{minute:02}"));
                            } else {
                                out.push_str(&minute.to_string());
                            }
                            if next_is_sec || !last_was_hour {
                                last_was_hour = false;
                            }
                        } else {
                            match run {
                                1 => out.push_str(&month.to_string()),
                                2 => out.push_str(&format!("{month:02}")),
                                3 => out.push_str(MON_SHORT[mon_idx]),
                                _ => out.push_str(MON_LONG[mon_idx]),
                            }
                            last_was_hour = false;
                        }
                    }
                    'd' => {
                        match run {
                            1 => out.push_str(&day.to_string()),
                            2 => out.push_str(&format!("{day:02}")),
                            3 => out.push_str(WD_SHORT[weekday]),
                            _ => out.push_str(WD_LONG[weekday]),
                        }
                        last_was_hour = false;
                    }
                    'h' => {
                        if run >= 2 {
                            out.push_str(&format!("{hour12:02}"));
                        } else {
                            out.push_str(&hour12.to_string());
                        }
                        last_was_hour = true;
                    }
                    's' => {
                        if run >= 2 {
                            out.push_str(&format!("{second:02}"));
                        } else {
                            out.push_str(&second.to_string());
                        }
                        last_was_hour = false;
                    }
                    _ => {
                        for _ in 0..run {
                            out.push(c);
                        }
                        last_was_hour = false;
                    }
                }
                i = j;
            }
            other => {
                out.push(other);
                i += 1;
                if !other.is_whitespace() {
                    last_was_hour = false;
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 渲染
// ---------------------------------------------------------------------------

/// 多工作表时的标签栏：全部 + 各个工作表名称（水平可滚动）。
pub fn render_sheet_tabs(
    ui: &mut Ui,
    doc: &XlsxDoc,
    active: &mut Option<usize>,
    ui_scale: f32,
    pal: &Palette,
) {
    let total = doc.sheets.len();
    if total <= 1 {
        return;
    }
    egui::Frame::NONE
        .fill(pal.header_bg)
        .inner_margin(egui::Margin::symmetric(16, 6))
        .show(ui, |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("qv_xlsx_tabs")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if ui
                            .selectable_label(
                                active.is_none(),
                                egui::RichText::new("全部").size(13.5 * ui_scale),
                            )
                            .on_hover_text("同时显示所有工作表")
                            .clicked()
                        {
                            *active = None;
                        }
                        for (i, sheet) in doc.sheets.iter().enumerate() {
                            let sel = *active == Some(i);
                            let name = if sheet.name.chars().count() > 16 {
                                format!("{}…", sheet.name.chars().take(16).collect::<String>())
                            } else {
                                sheet.name.clone()
                            };
                            let label = format!("{}  {}", i + 1, name);
                            if ui
                                .selectable_label(
                                    sel,
                                    egui::RichText::new(label).size(13.5 * ui_scale),
                                )
                                .on_hover_text(format!("{}（{} 行 × {} 列）", sheet.name, sheet.max_row + 1, sheet.max_col + 1))
                                .clicked()
                            {
                                *active = Some(i);
                            }
                        }
                    });
                });
        });
    ui.separator();
}

/// 在 app.rs 的纵向 ScrollArea 里调用：画标题 + 水平滚动的网格。
/// `active` 为 None 时显示全部工作表，否则只显示指定索引的工作表。
pub fn render_xlsx_view(
    ui: &mut Ui,
    doc: &XlsxDoc,
    zoom: f32,
    ui_scale: f32,
    pal: &Palette,
    serial: u64,
    active: Option<usize>,
) {
    let k = zoom * ui_scale;
    ui.add_space(12.0 * ui_scale);
    let total = doc.sheets.len();
    let indices: Vec<usize> = match active {
        Some(i) if i < total => vec![i],
        _ => (0..total).collect(),
    };
    for si in indices {
        let sheet = &doc.sheets[si];
        ui.horizontal(|ui| {
            ui.add_space(24.0 * ui_scale);
            ui.label(
                egui::RichText::new(format!("工作表 {} / {}：{}", si + 1, total, sheet.name))
                    .size(14.0 * ui_scale)
                    .strong()
                    .color(pal.strong),
            );
            ui.label(
                egui::RichText::new(format!(
                    "（{} 行 × {} 列）",
                    sheet.max_row + 1,
                    sheet.max_col + 1
                ))
                .size(12.0 * ui_scale)
                .color(pal.muted),
            );
        });
        ui.add_space(4.0 * ui_scale);
        egui::ScrollArea::horizontal()
            .id_salt(("xlsx_sheet", serial, si as u64))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(24.0 * ui_scale);
                    render_sheet(ui, sheet, k, pal);
                });
            });
        ui.add_space(18.0 * ui_scale);
    }
}

fn render_sheet(ui: &mut Ui, sheet: &Sheet, k: f32, pal: &Palette) {
    let ncols = (sheet.max_col + 3).min(MAX_RENDER_COLS) as usize;
    let nrows = (sheet.max_row + 3).min(MAX_RENDER_ROWS) as usize;
    if ncols == 0 || nrows == 0 {
        return;
    }
    // 列/行累积坐标（逻辑像素）
    let mut col_x: Vec<f32> = Vec::with_capacity(ncols + 1);
    col_x.push(0.0);
    for c in 0..ncols as u32 {
        let w = (sheet.col_width_px(c) * k).max(0.0);
        col_x.push(col_x[c as usize] + w);
    }
    let mut row_y: Vec<f32> = Vec::with_capacity(nrows + 1);
    row_y.push(0.0);
    for r in 0..nrows as u32 {
        let h = (sheet.row_height_px(r) * k).max(0.0);
        row_y.push(row_y[r as usize] + h);
    }
    let total_w = *col_x.last().unwrap_or(&0.0);
    let total_h = *row_y.last().unwrap_or(&0.0);
    if total_w <= 1.0 || total_h <= 1.0 {
        return;
    }

    let (rect, _resp) = ui.allocate_exact_size(Vec2::new(total_w, total_h), Sense::hover());
    let viewport = ui.clip_rect().intersect(rect);
    if !viewport.is_positive() {
        return;
    }
    let painter = ui.painter().with_clip_rect(viewport);
    painter.rect_filled(rect, 0.0, Color32::WHITE);

    let vis_l = viewport.left() - rect.left();
    let vis_r = viewport.right() - rect.left();
    let vis_t = viewport.top() - rect.top();
    let vis_b = viewport.bottom() - rect.top();

    let first_col = col_x
        .partition_point(|&x| x <= vis_l)
        .saturating_sub(1)
        .min(ncols - 1);
    let last_col = col_x.partition_point(|&x| x < vis_r).min(ncols);
    let first_row = row_y
        .partition_point(|&y| y <= vis_t)
        .saturating_sub(1)
        .min(nrows - 1);
    let last_row = row_y.partition_point(|&y| y < vis_b).min(nrows);

    let cell_rect = |r1: usize, c1: usize, r2: usize, c2: usize| -> Rect {
        Rect::from_min_max(
            rect.min + Vec2::new(col_x[c1], row_y[r1]),
            rect.min + Vec2::new(col_x[(c2 + 1).min(ncols)], row_y[(r2 + 1).min(nrows)]),
        )
    };

    // 1) 合并单元格（起点可能已滚出视口，但区域仍与视口相交）
    for m in &sheet.merges {
        let (r1, c1, r2, c2) = (m.r1 as usize, m.c1 as usize, m.r2 as usize, m.c2 as usize);
        if r1 >= nrows || c1 >= ncols {
            continue;
        }
        let r2 = r2.min(nrows - 1);
        let c2 = c2.min(ncols - 1);
        let cr = cell_rect(r1, c1, r2, c2);
        if !cr.intersects(viewport) || cr.width() <= 0.01 || cr.height() <= 0.01 {
            continue;
        }
        let cell = sheet.cells.get(&(m.r1, m.c1));
        draw_cell(
            &painter,
            cr,
            cell,
            sheet.show_grid,
            false, // 合并单元格不加普通网格线
            k,
            pal,
        );
    }

    // 2) 普通单元格（跳过属于合并区域的格子）
    for r in first_row..last_row {
        let rh = row_y[r + 1] - row_y[r];
        if rh <= 0.01 {
            continue;
        }
        for c in first_col..last_col {
            if sheet.merged_cells.contains(&(r as u32, c as u32)) {
                continue;
            }
            let cw = col_x[c + 1] - col_x[c];
            if cw <= 0.01 {
                continue;
            }
            let cr = cell_rect(r, c, r, c);
            let cell = sheet.cells.get(&(r as u32, c as u32));
            draw_cell(&painter, cr, cell, sheet.show_grid, true, k, pal);
        }
    }

    // 外框
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, pal.border),
        StrokeKind::Outside,
    );
}

fn draw_cell(
    painter: &Painter,
    rect: Rect,
    cell: Option<&Cell>,
    show_grid: bool,
    draw_grid: bool,
    k: f32,
    pal: &Palette,
) {
    let default_style = CellStyle::default_font();
    let style = cell.map(|c| &c.style).unwrap_or(&default_style);
    let borders = style.borders;

    // 背景
    if let Some(fill) = style.fill {
        painter.rect_filled(rect, 0.0, Color32::from_rgb(fill[0], fill[1], fill[2]));
    }

    // 网格线（仅普通单元格；未覆盖自定义边框的边）
    if show_grid && draw_grid {
        let gs = Stroke::new(1.0, GRID_LINE);
        if borders.right.is_none() {
            let x = rect.right();
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                gs,
            );
        }
        if borders.bottom.is_none() {
            let y = rect.bottom();
            painter.line_segment(
                [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
                gs,
            );
        }
    }

    // 自定义边框
    let bstroke = |b: &BSide| {
        Stroke::new(
            (b.width * k).max(0.75),
            Color32::from_rgb(b.color[0], b.color[1], b.color[2]),
        )
    };
    if let Some(b) = borders.left {
        painter.line_segment(
            [rect.left_top(), rect.left_bottom()],
            bstroke(&b),
        );
    }
    if let Some(b) = borders.right {
        painter.line_segment(
            [rect.right_top(), rect.right_bottom()],
            bstroke(&b),
        );
    }
    if let Some(b) = borders.top {
        painter.line_segment(
            [rect.left_top(), rect.right_top()],
            bstroke(&b),
        );
    }
    if let Some(b) = borders.bottom {
        painter.line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            bstroke(&b),
        );
    }

    // 文本
    let Some(cell) = cell else { return };
    if cell.text.is_empty() {
        return;
    }
    let pad_x = 3.0 * k;
    let pad_y = 1.0 * k;
    let inner = Rect::from_min_max(
        Pos2::new(
            rect.left() + pad_x + style.indent as f32 * 9.0 * k,
            rect.top() + pad_y,
        ),
        Pos2::new(rect.right() - pad_x, rect.bottom() - pad_y),
    );
    if inner.width() <= 3.0 || inner.height() <= 3.0 {
        return;
    }
    let font_px = style.font_size_pt * PX_PER_PT;
    let font: FontId = if style.bold {
        bold_font(k, font_px)
    } else {
        body_font(k, font_px)
    };
    let color = style
        .color
        .map(|c| Color32::from_rgb(c[0], c[1], c[2]))
        .unwrap_or(pal.text);
    let h = style
        .align_h
        .unwrap_or(if cell.is_numeric { HAlign::Right } else { HAlign::Left });
    let v = style.align_v.unwrap_or(VAlign::Bottom);
    let wrap_w = inner.width().max(8.0);
    let mut job = LayoutJob::default();
    if style.wrap {
        job.wrap.max_width = wrap_w;
        job.halign = match h {
            HAlign::Left => Align::LEFT,
            HAlign::Center => Align::Center,
            HAlign::Right => Align::RIGHT,
        };
    } else {
        job.wrap.max_width = f32::INFINITY;
    }
    let fmt = TextFormat {
        font_id: font,
        color,
        underline: if style.underline {
            Stroke::new(1.0, color)
        } else {
            Stroke::NONE
        },
        italics: style.italic,
        line_height: Some(font_px * k * 1.3),
        ..Default::default()
    };
    job.append(&cell.text, 0.0, fmt);

    let cp = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let g = cp.layout_job(job);
    let gs = g.size();
    let pos = if style.wrap {
        let shift = match h {
            HAlign::Left => 0.0,
            HAlign::Center => wrap_w * 0.5,
            HAlign::Right => wrap_w,
        };
        let x = inner.left() + shift;
        let y = match v {
            VAlign::Top => inner.top(),
            VAlign::Center => inner.top() + (inner.height() - gs.y).max(0.0) * 0.5,
            VAlign::Bottom => inner.bottom() - gs.y,
        };
        Pos2::new(x, y)
    } else {
        let x = match h {
            HAlign::Left => inner.left(),
            HAlign::Center => inner.left() + (inner.width() - gs.x).max(0.0) * 0.5,
            HAlign::Right => inner.right() - gs.x,
        };
        let y = match v {
            VAlign::Top => inner.top(),
            VAlign::Center => inner.top() + (inner.height() - gs.y).max(0.0) * 0.5,
            VAlign::Bottom => inner.bottom() - gs.y,
        };
        Pos2::new(x, y)
    };
    cp.galley(pos, g, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cell_refs() {
        assert_eq!(parse_ref("A1"), Some((0, 0)));
        assert_eq!(parse_ref("Z1"), Some((0, 25)));
        assert_eq!(parse_ref("AA10"), Some((9, 26)));
        assert_eq!(parse_ref("$B$3"), Some((2, 1)));
        assert_eq!(parse_ref("bad"), None);
        let m = parse_range("B2:D5").unwrap();
        assert_eq!((m.r1, m.c1, m.r2, m.c2), (1, 1, 4, 3));
    }

    #[test]
    fn formats_numbers() {
        assert_eq!(format_number(1234.5, "General"), "1234.5");
        assert_eq!(format_number(1234.5, "#,##0.00"), "1,234.50");
        assert_eq!(format_number(0.256, "0.0%"), "25.6%");
        assert_eq!(format_number(-1234.5, "#,##0.00;[Red](#,##0.00)"), "(1,234.50)");
        assert_eq!(format_number(1234.5, "\"¥\"#,##0.00"), "¥1,234.50");
        assert_eq!(format_number(3.0, "0.00"), "3.00");
        assert_eq!(format_number(45000.0, "yyyy/m/d"), "2023/3/15");
        assert_eq!(format_number(45000.5, "h:mm"), "12:00");
    }

    #[test]
    fn formats_excel_epoch() {
        assert_eq!(excel_date(1), (1900, 1, 1));
        assert_eq!(excel_date(61), (1900, 3, 1));
        assert_eq!(excel_date(45000), (2023, 3, 15));
    }
}
