//! 轻量 Markdown 解析：把 anydoc 输出的 GFM 拆成可渲染的块与内联样式。
//!
//! 只覆盖查看场景需要的语法：标题、段落、围栏代码块、列表 / 任务列表、引用、
//! 表格、分隔线、图片占位，以及内联的粗体 / 斜体 / 行内代码 / 删除线 / 链接。

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Flags {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub flags: Flags,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading { level: u8, text: String },
    Paragraph { text: String },
    Code { lang: String, code: String },
    ListItem { indent: usize, marker: String, text: String },
    Quote { text: String },
    Table { rows: Vec<Vec<String>> },
    Rule,
    Image { alt: String, url: String },
}

pub fn parse_blocks(md: &str) -> Vec<Block> {
    let lines: Vec<&str> = md.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let raw = lines[i];
        let trimmed = raw.trim_start();

        // 围栏代码块
        if let Some(fence) = fence_marker(trimmed) {
            let lang = trimmed[3..].trim().trim_matches('`').trim().to_string();
            i += 1;
            let mut code = String::new();
            while i < lines.len() {
                if lines[i].trim_start().starts_with(fence) {
                    i += 1;
                    break;
                }
                if !code.is_empty() {
                    code.push('\n');
                }
                code.push_str(lines[i]);
                i += 1;
            }
            blocks.push(Block::Code { lang, code });
            continue;
        }
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        // HTML 注释整段跳过
        if trimmed.starts_with("<!--") {
            while i < lines.len() && !lines[i].contains("-->") {
                i += 1;
            }
            i += 1;
            continue;
        }
        // 单独成行的 HTML 标签（例如标题锚点 <a id="..."></a>）
        if is_lone_html_tag(trimmed) {
            i += 1;
            continue;
        }
        if is_rule(trimmed) {
            blocks.push(Block::Rule);
            i += 1;
            continue;
        }
        if let Some((level, text)) = heading(trimmed) {
            blocks.push(Block::Heading {
                level,
                text: text.to_string(),
            });
            i += 1;
            continue;
        }
        if is_table_start(&lines, i) {
            let header = split_row(lines[i]);
            let ncols = header.len().max(1);
            let mut rows = vec![normalize_row(header, ncols)];
            i += 2; // 跳过表头与分隔行
            while i < lines.len() {
                let l = lines[i];
                if l.trim().is_empty() || !l.contains('|') {
                    break;
                }
                let t = l.trim_start();
                if fence_marker(t).is_some() || heading(t).is_some() {
                    break;
                }
                rows.push(normalize_row(split_row(l), ncols));
                i += 1;
            }
            blocks.push(Block::Table { rows });
            continue;
        }
        if trimmed.starts_with('>') {
            let mut text_lines: Vec<String> = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim_start();
                if !t.starts_with('>') {
                    break;
                }
                let mut rest = &t[1..];
                if let Some(r) = rest.strip_prefix(' ') {
                    rest = r;
                }
                text_lines.push(rest.to_string());
                i += 1;
            }
            blocks.push(Block::Quote {
                text: text_lines.join("\n"),
            });
            continue;
        }
        if let Some((indent, marker, text)) = list_item(raw) {
            blocks.push(Block::ListItem {
                indent,
                marker,
                text,
            });
            i += 1;
            continue;
        }
        // 独占一段的图片
        if let Some((alt, url)) = image_only(trimmed) {
            blocks.push(Block::Image { alt, url });
            i += 1;
            continue;
        }
        // 段落：合并连续的非空行，遇到其他块起始标记则停止
        let mut para = String::new();
        while i < lines.len() {
            let l = lines[i];
            let t = l.trim_start();
            if t.is_empty() {
                break;
            }
            if !para.is_empty() {
                if fence_marker(t).is_some()
                    || is_rule(t)
                    || heading(t).is_some()
                    || t.starts_with('>')
                    || list_item(l).is_some()
                    || is_table_start(&lines, i)
                    || is_lone_html_tag(t)
                    || t.starts_with("<!--")
                {
                    break;
                }
            }
            if !para.is_empty() {
                para.push('\n');
            }
            para.push_str(t.trim_end());
            i += 1;
        }
        if !para.is_empty() {
            blocks.push(Block::Paragraph { text: para });
        }
    }
    blocks
}

fn fence_marker(t: &str) -> Option<&'static str> {
    if t.starts_with("```") {
        Some("```")
    } else if t.starts_with("~~~") {
        Some("~~~")
    } else {
        None
    }
}

fn heading(t: &str) -> Option<(u8, &str)> {
    let level = t.bytes().take_while(|&b| b == b'#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = &t[level..];
    if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let text = rest.trim().trim_end_matches('#').trim_end();
    Some((level as u8, text))
}

fn is_rule(t: &str) -> bool {
    let compact: String = t.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() < 3 {
        return false;
    }
    let first = compact.chars().next().unwrap();
    matches!(first, '-' | '*' | '_') && compact.chars().all(|c| c == first)
}

fn is_table_start(lines: &[&str], i: usize) -> bool {
    if i + 1 >= lines.len() {
        return false;
    }
    let head = lines[i];
    let delim = lines[i + 1];
    if head.trim().is_empty() || !head.contains('|') || !delim.contains('|') {
        return false;
    }
    let compact: String = delim.chars().filter(|c| !c.is_whitespace()).collect();
    !compact.is_empty()
        && compact.contains('-')
        && compact
            .chars()
            .all(|c| matches!(c, '-' | ':' | '|'))
}

fn split_row(line: &str) -> Vec<String> {
    let mut s = line.trim();
    if let Some(r) = s.strip_prefix('|') {
        s = r;
    }
    if s.ends_with('|') {
        let escaped = s.len() >= 2 && s.as_bytes()[s.len() - 2] == b'\\';
        if !escaped {
            s = &s[..s.len() - 1];
        }
    }
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(&n) = chars.peek() {
                if n == '|' {
                    cur.push('|');
                    chars.next();
                    continue;
                }
            }
            cur.push(c);
        } else if c == '|' {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

fn normalize_row(mut cells: Vec<String>, ncols: usize) -> Vec<String> {
    cells.truncate(ncols);
    while cells.len() < ncols {
        cells.push(String::new());
    }
    cells
}

fn leading_indent(line: &str) -> usize {
    let mut indent = 0usize;
    for ch in line.chars() {
        match ch {
            ' ' => indent += 1,
            '\t' => indent += 4,
            _ => break,
        }
    }
    indent
}

fn ordered_marker(rest: &str) -> Option<(String, &str)> {
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() && i < 4 {
        i += 1;
    }
    if i == 0 || i >= rest.len() {
        return None;
    }
    let after = &rest[i..];
    let delim = after.chars().next()?;
    if delim != '.' && delim != ')' {
        return None;
    }
    let content = after[1..].strip_prefix(' ')?;
    Some((format!("{}{}", &rest[..i], delim), content))
}

fn list_item(line: &str) -> Option<(usize, String, String)> {
    let indent = leading_indent(line);
    let rest = line.trim_start();
    let (marker, content): (String, &str) = if let Some(r) = rest.strip_prefix("- ") {
        ("•".to_string(), r)
    } else if let Some(r) = rest.strip_prefix("* ") {
        ("•".to_string(), r)
    } else if let Some(r) = rest.strip_prefix("+ ") {
        ("•".to_string(), r)
    } else if let Some((marker, r)) = ordered_marker(rest) {
        (marker, r)
    } else if matches!(rest, "-" | "*" | "+") {
        ("•".to_string(), "")
    } else {
        return None;
    };
    // 任务列表（用 GB2312 内就有的字形，避免中文字体缺字变豆腐块）
    let (marker, content) = if let Some(r) = content.strip_prefix("[ ] ") {
        ("□".to_string(), r)
    } else if let Some(r) = content
        .strip_prefix("[x] ")
        .or_else(|| content.strip_prefix("[X] "))
    {
        ("√".to_string(), r)
    } else {
        (marker, content)
    };
    Some((indent, marker, content.to_string()))
}

fn is_lone_html_tag(t: &str) -> bool {
    let mut rest = t.trim();
    if rest.is_empty() {
        return false;
    }
    let mut any = false;
    while !rest.is_empty() {
        if !rest.starts_with('<') {
            return false;
        }
        let Some(end) = rest.find('>') else {
            return false;
        };
        let tag = rest[1..end].trim_start_matches('/').trim();
        if tag.is_empty() || !tag.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
            return false;
        }
        rest = rest[end + 1..].trim_start();
        any = true;
    }
    any
}

fn image_only(t: &str) -> Option<(String, String)> {
    let inner = t.strip_prefix("![")?.strip_suffix(')')?;
    let split = inner.find("](")?;
    let alt = inner[..split].trim().to_string();
    let url = inner[split + 2..].trim().to_string();
    Some((alt, url))
}

/// 解析一段文本中的内联样式，返回按样式切分的片段。
pub fn parse_inline(text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    parse_inline_flags(text, Flags::default(), &mut out);
    out
}

fn push_span(out: &mut Vec<Span>, text: &str, flags: Flags) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut() {
        if last.flags == flags {
            last.text.push_str(text);
            return;
        }
    }
    out.push(Span {
        text: text.to_string(),
        flags,
    });
}

fn parse_inline_flags(text: &str, flags: Flags, out: &mut Vec<Span>) {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let n = chars.len();
    let mut i = 0;
    let mut buf = String::new();
    while i < n {
        let (byte_idx, c) = chars[i];

        // 行内代码：`code` / ``co`de``
        if c == '`' {
            let mut run = 1;
            while i + run < n && chars[i + run].1 == '`' {
                run += 1;
            }
            let mut found = None;
            let mut j = i + run;
            while j < n {
                if chars[j].1 == '`' {
                    let mut r2 = 1;
                    while j + r2 < n && chars[j + r2].1 == '`' {
                        r2 += 1;
                    }
                    if r2 == run {
                        found = Some(j);
                        break;
                    }
                    j += r2;
                } else {
                    j += 1;
                }
            }
            if let Some(end) = found {
                push_span(out, &buf, flags);
                buf.clear();
                let start_byte = byte_idx + run;
                let end_byte = chars[end].0;
                let mut inner = &text[start_byte..end_byte];
                if inner.len() >= 2
                    && inner.starts_with(' ')
                    && inner.ends_with(' ')
                    && !inner.trim().is_empty()
                {
                    inner = &inner[1..inner.len() - 1];
                }
                let mut f = flags;
                f.code = true;
                f.bold = false;
                f.italic = false;
                push_span(out, inner, f);
                i = end + run;
                continue;
            }
        }

        // 图片 ![alt](url)
        if c == '!' && i + 1 < n && chars[i + 1].1 == '[' {
            if let Some((alt, _url, consumed)) = parse_link_like(text, byte_idx, true) {
                push_span(out, &buf, flags);
                buf.clear();
                let label = if alt.trim().is_empty() {
                    "[图片]".to_string()
                } else {
                    format!("[图片：{}]", alt.trim())
                };
                let mut f = flags;
                f.link = true;
                f.italic = true;
                push_span(out, &label, f);
                i += consumed;
                continue;
            }
        }

        // 链接 [text](url)
        if c == '[' {
            if let Some((label, _url, consumed)) = parse_link_like(text, byte_idx, false) {
                push_span(out, &buf, flags);
                buf.clear();
                let mut f = flags;
                f.link = true;
                parse_inline_flags(&label, f, out);
                i += consumed;
                continue;
            }
        }

        // 加粗 **text** / 斜体 *text*、_text_
        if c == '*' || c == '_' {
            let prev_is_word = i > 0 && chars[i - 1].1.is_alphanumeric();
            let next_is_space = i + 1 >= n || chars[i + 1].1.is_whitespace();
            let allow = c == '*' || (!prev_is_word && !next_is_space);
            if allow {
                // 双字符加粗
                if i + 2 < n && chars[i + 1].1 == c {
                    if let Some(end) = find_delim(&chars, i + 2, c, true) {
                        let inner = &text[byte_idx + 2..chars[end].0];
                        if !inner.trim().is_empty() {
                            push_span(out, &buf, flags);
                            buf.clear();
                            let mut f = flags;
                            f.bold = true;
                            parse_inline_flags(inner, f, out);
                            i = end + 2;
                            continue;
                        }
                    }
                }
                // 单字符斜体
                if !next_is_space && i + 1 < n && chars[i + 1].1 != c {
                    if let Some(end) = find_delim(&chars, i + 1, c, false) {
                        let inner = &text[byte_idx + 1..chars[end].0];
                        if !inner.trim().is_empty() {
                            push_span(out, &buf, flags);
                            buf.clear();
                            let mut f = flags;
                            f.italic = true;
                            parse_inline_flags(inner, f, out);
                            i = end + 1;
                            continue;
                        }
                    }
                }
            }
        }

        // 删除线 ~~text~~
        if c == '~' && i + 1 < n && chars[i + 1].1 == '~' {
            if let Some(end) = find_delim(&chars, i + 2, '~', true) {
                let inner = &text[byte_idx + 2..chars[end].0];
                push_span(out, &buf, flags);
                buf.clear();
                let mut f = flags;
                f.strike = true;
                parse_inline_flags(inner, f, out);
                i = end + 2;
                continue;
            }
        }

        // 内联 HTML 标签：直接丢弃（<br> 记为空格）
        if c == '<' {
            if let Some(end_off) = text[byte_idx..].find('>') {
                let tag = &text[byte_idx + 1..byte_idx + end_off];
                let head = tag
                    .trim_start_matches('/')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !head.is_empty()
                    && head
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '!')
                    && end_off <= 120
                {
                    if head == "br" {
                        buf.push(' ');
                    }
                    let consumed_chars = text[byte_idx..=byte_idx + end_off].chars().count();
                    i += consumed_chars;
                    continue;
                }
            }
        }

        // 反斜杠转义
        if c == '\\' && i + 1 < n && chars[i + 1].1.is_ascii_punctuation() {
            buf.push(chars[i + 1].1);
            i += 2;
            continue;
        }

        buf.push(c);
        i += 1;
    }
    push_span(out, &buf, flags);
}

fn find_delim(chars: &[(usize, char)], from: usize, ch: char, double: bool) -> Option<usize> {
    let n = chars.len();
    let mut j = from;
    while j < n {
        if chars[j].1 == ch {
            if double {
                if j + 1 < n && chars[j + 1].1 == ch {
                    return Some(j);
                }
                j += 1;
            } else {
                let non_empty = j > from;
                let not_double = !(j + 1 < n && chars[j + 1].1 == ch);
                if non_empty && not_double {
                    return Some(j);
                }
                if j + 1 < n && chars[j + 1].1 == ch {
                    j += 2;
                    continue;
                }
                j += 1;
            }
        } else {
            j += 1;
        }
    }
    None
}

/// 解析 `[label](target)` 或 `![alt](src)`；返回 (label, target, 消耗的字符数)。
fn parse_link_like(text: &str, byte_idx: usize, image: bool) -> Option<(String, String, usize)> {
    let open = if image { byte_idx + 1 } else { byte_idx };
    if text[open..].chars().next()? != '[' {
        return None;
    }
    let slice = &text[open..];
    let mut depth = 0usize;
    let mut close_byte = None;
    for (bi, ch) in slice.char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    close_byte = Some(bi);
                    break;
                }
            }
            _ => {}
        }
    }
    let close_byte = close_byte?;
    let paren_start = close_byte + 1;
    if !slice[paren_start..].starts_with('(') {
        return None;
    }
    let mut pdepth = 0usize;
    let mut close_paren = None;
    for (bi, ch) in slice[paren_start..].char_indices() {
        match ch {
            '(' => pdepth += 1,
            ')' => {
                pdepth = pdepth.saturating_sub(1);
                if pdepth == 0 {
                    close_paren = Some(paren_start + bi);
                    break;
                }
            }
            _ => {}
        }
    }
    let close_paren = close_paren?;
    let label = slice[1..close_byte].to_string();
    let target = slice[paren_start + 1..close_paren].trim().to_string();
    let consumed = text[byte_idx..open + close_paren + 1].chars().count();
    Some((label, target, consumed))
}

/// 取内联文本的纯文字形式（用于表格单元格、宽度估算）。
pub fn plain_text(text: &str) -> String {
    let mut s = String::new();
    for sp in parse_inline(text) {
        s.push_str(&sp.text);
    }
    s.replace('\n', " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_table_and_lists() {
        let md = "# 标题\n\n段落一\n续行\n\n| 名称 | 值 |\n| --- | --- |\n| a | b |\n\n- 项目\n  - 子项\n1. 第一\n> 引用\n";
        let blocks = parse_blocks(md);
        assert!(matches!(&blocks[0], Block::Heading { level: 1, text } if text == "标题"));
        assert!(matches!(&blocks[1], Block::Paragraph { text } if text == "段落一\n续行"));
        match &blocks[2] {
            Block::Table { rows } => {
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[0], vec!["名称", "值"]);
                assert_eq!(rows[1], vec!["a", "b"]);
            }
            other => panic!("expected table, got {other:?}"),
        }
        assert!(matches!(&blocks[3], Block::ListItem { marker, text, .. } if marker == "•" && text == "项目"));
        assert!(matches!(&blocks[4], Block::ListItem { marker, text, .. } if marker == "•" && text == "子项"));
        assert!(matches!(&blocks[5], Block::ListItem { marker, text, .. } if marker == "1." && text == "第一"));
        assert!(matches!(&blocks[6], Block::Quote { text } if text == "引用"));
    }

    #[test]
    fn parses_code_block_and_rule() {
        let md = "```rust\nfn main() {}\n```\n\n---\n";
        let blocks = parse_blocks(md);
        assert!(matches!(&blocks[0], Block::Code { lang, code } if lang == "rust" && code == "fn main() {}"));
        assert!(matches!(&blocks[1], Block::Rule));
    }

    #[test]
    fn parses_inline_styles() {
        let spans = parse_inline("普通 **粗体** 和 *斜体* 以及 `code` 结束");
        assert!(spans.iter().any(|s| s.flags.bold && s.text == "粗体"));
        assert!(spans.iter().any(|s| s.flags.italic && s.text == "斜体"));
        assert!(spans.iter().any(|s| s.flags.code && s.text == "code"));

        let spans = parse_inline("链接 [文档](https://example.com) 结束");
        assert!(spans.iter().any(|s| s.flags.link && s.text == "文档"));
        assert!(!spans.iter().any(|s| s.text.contains("example.com")));

        let spans = parse_inline("图片 ![示意图](a.png) 结束");
        assert!(spans.iter().any(|s| s.text == "[图片：示意图]"));

        let spans = parse_inline("~~删除~~ 和 <a id=\"x\"></a>结束");
        assert!(spans.iter().any(|s| s.flags.strike && s.text == "删除"));
        assert_eq!(plain_text("a **b** `c`"), "a b c");
    }

    #[test]
    fn parses_task_list_and_escaped_pipe() {
        let md = "| a | b |\n| --- | --- |\n| x \\| y | z |\n\n- [ ] 待办\n- [x] 完成\n";
        let blocks = parse_blocks(md);
        match &blocks[0] {
            Block::Table { rows } => assert_eq!(rows[1][0], "x | y"),
            other => panic!("expected table, got {other:?}"),
        }
        assert!(matches!(&blocks[1], Block::ListItem { marker, .. } if marker == "☐"));
        assert!(matches!(&blocks[2], Block::ListItem { marker, .. } if marker == "☑"));
    }
}
