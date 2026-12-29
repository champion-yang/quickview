//! 极简 XML DOM 解析器：只覆盖 OOXML 用到的语法（元素 / 属性 / 文本 / CDATA / 注释 / 声明 / 实体）。
//!
//! 说明：
//! - 元素名与属性名保留原始前缀（如 `a:t`、`r:embed`、`r:id`），`attr()` 先按全名匹配，
//!   找不到时再按本地名（冒号后的部分）匹配，方便处理 `p:sldId id=.. r:id=..` 这种同名不同前缀的属性。
//! - 不校验命名空间、不处理 DTD，足够解析 docx/pptx/xlsx 这类结构规整的包内 XML。

#[derive(Debug, Clone, Default)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
    pub text: String,
}

impl Element {
    /// 先按完整属性名匹配，找不到则按本地名匹配。
    pub fn attr(&self, name: &str) -> Option<&str> {
        if let Some((_, v)) = self.attrs.iter().find(|(k, _)| k == name) {
            return Some(v.as_str());
        }
        if !name.contains(':') {
            if let Some((_, v)) = self
                .attrs
                .iter()
                .find(|(k, _)| k.rsplit(':').next() == Some(name))
            {
                return Some(v.as_str());
            }
        }
        None
    }

    /// 精确属性名匹配（用于 `r:id` 这种需要区分前缀的场景）。
    pub fn attr_exact(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn attr_i64(&self, name: &str) -> Option<i64> {
        self.attr(name).and_then(|v| v.trim().parse().ok())
    }

    pub fn attr_bool(&self, name: &str) -> bool {
        matches!(self.attr(name), Some("1") | Some("true") | Some("on"))
    }

    pub fn child(&self, local_name: &str) -> Option<&Element> {
        self.children.iter().find(|c| local_matches(&c.name, local_name))
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> + 'a {
        self.children.iter().filter(move |c| local_matches(&c.name, name))
    }

    /// 深度优先查找第一个本地名匹配的后代。
    pub fn find(&self, local_name: &str) -> Option<&Element> {
        for c in &self.children {
            if local_matches(&c.name, local_name) {
                return Some(c);
            }
            if let Some(found) = c.find(local_name) {
                return Some(found);
            }
        }
        None
    }

}

fn local_matches(full: &str, want: &str) -> bool {
    full == want || full.rsplit(':').next() == Some(want)
}

/// 解析 XML 文本，返回根元素。
pub fn parse(src: &str) -> Option<Element> {
    let mut p = Parser { src, b: src.as_bytes(), i: 0 };
    p.skip_misc();
    p.parse_element()
}

struct Parser<'a> {
    src: &'a str,
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn eof(&self) -> bool {
        self.i >= self.b.len()
    }
    fn peek(&self) -> u8 {
        if self.i < self.b.len() { self.b[self.i] } else { 0 }
    }
    fn starts(&self, pat: &str) -> bool {
        self.b[self.i..].starts_with(pat.as_bytes())
    }
    fn skip_ws(&mut self) {
        while !self.eof() && matches!(self.peek(), b' ' | b'\t' | b'\r' | b'\n') {
            self.i += 1;
        }
    }
    fn find(&self, pat: &str) -> Option<usize> {
        self.src[self.i..].find(pat).map(|p| p + self.i)
    }
    fn skip_misc(&mut self) {
        loop {
            self.skip_ws();
            if self.starts("<?") {
                if let Some(e) = self.find("?>") {
                    self.i = e + 2;
                    continue;
                }
            }
            if self.starts("<!--") {
                if let Some(e) = self.find("-->") {
                    self.i = e + 3;
                    continue;
                }
            }
            if self.starts("<!") {
                if let Some(e) = self.find(">") {
                    self.i = e + 1;
                    continue;
                }
            }
            break;
        }
    }
    fn read_name(&mut self) -> &'a str {
        let start = self.i;
        while !self.eof()
            && !matches!(self.peek(), b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/' | b'=')
        {
            self.i += 1;
        }
        &self.src[start..self.i]
    }
    fn parse_element(&mut self) -> Option<Element> {
        if self.peek() != b'<' {
            return None;
        }
        self.i += 1;
        let raw_name = self.read_name();
        if raw_name.is_empty() {
            return None;
        }
        let mut el = Element { name: raw_name.to_string(), ..Default::default() };
        // 属性
        loop {
            self.skip_ws();
            if self.eof() {
                break;
            }
            if self.starts("/>") {
                self.i += 2;
                return Some(el);
            }
            if self.peek() == b'>' {
                self.i += 1;
                break;
            }
            let aname = self.read_name();
            if aname.is_empty() {
                self.i += 1;
                continue;
            }
            self.skip_ws();
            if self.peek() == b'=' {
                self.i += 1;
                self.skip_ws();
                let q = self.peek();
                if q == b'"' || q == b'\'' {
                    self.i += 1;
                    let start = self.i;
                    while !self.eof() && self.peek() != q {
                        self.i += 1;
                    }
                    let val = decode_entities(self.src.get(start..self.i).unwrap_or(""));
                    if !self.eof() {
                        self.i += 1;
                    }
                    el.attrs.push((aname.to_string(), val));
                }
            }
        }
        // 子节点与文本
        loop {
            if self.eof() {
                break;
            }
            if self.starts("</") {
                if let Some(e) = self.find(">") {
                    self.i = e + 1;
                }
                break;
            }
            if self.starts("<!--") {
                if let Some(e) = self.find("-->") {
                    self.i = e + 3;
                    continue;
                }
            }
            if self.starts("<![CDATA[") {
                if let Some(e) = self.find("]]>") {
                    let start = self.i + 9;
                    el.text.push_str(self.src.get(start..e).unwrap_or(""));
                    self.i = e + 3;
                    continue;
                }
            }
            if self.starts("<?") {
                if let Some(e) = self.find("?>") {
                    self.i = e + 2;
                    continue;
                }
            }
            if self.peek() == b'<' {
                match self.parse_element() {
                    Some(child) => el.children.push(child),
                    None => {
                        // 无法解析时跳过这个 '<'，避免死循环
                        self.i += 1;
                    }
                }
                continue;
            }
            let start = self.i;
            while !self.eof() && self.peek() != b'<' {
                self.i += 1;
            }
            let raw = self.src.get(start..self.i).unwrap_or("");
            el.text.push_str(&decode_entities(raw));
        }
        Some(el)
    }
}

/// 解码 XML 实体：`&amp; &lt; &gt; &quot; &apos; &#123; &#x1F;`。
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        if let Some(semi) = after.find(';').filter(|&e| e <= 10) {
            let ent = &after[1..semi];
            let decoded: Option<char> = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => {
                    ent[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(c) = decoded {
                out.push(c);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &after[1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ooxml_like_document() {
        let src = r#"<?xml version="1.0"?><p:sp xmlns:p="x" xmlns:a="y"><p:spPr><a:off x="10" y="20"/><a:ext cx="30" cy="40"/></p:spPr><p:txBody><a:p><a:r><a:t>A &amp; B &lt;C&gt;</a:t></a:r></a:p></p:txBody></p:sp>"#;
        let root = parse(src).unwrap();
        assert_eq!(root.name, "p:sp");
        let off = root.find("off").unwrap();
        assert_eq!(off.attr_i64("x"), Some(10));
        let ext = root.find("ext").unwrap();
        assert_eq!(ext.attr_i64("cy"), Some(40));
        let t = root.find("t").unwrap();
        assert_eq!(t.text, "A & B <C>");
    }

    #[test]
    fn attr_exact_distinguishes_prefixes() {
        let el = parse(r#"<p:sldId id="256" r:id="rId2"/>"#).unwrap();
        assert_eq!(el.attr("id"), Some("256"));
        assert_eq!(el.attr_exact("r:id"), Some("rId2"));
        assert_eq!(el.attr("embed"), None);
        let blip = parse(r#"<a:blip r:embed="rId3"/>"#).unwrap();
        assert_eq!(blip.attr("embed"), Some("rId3"));
    }
}
