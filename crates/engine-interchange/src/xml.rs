//! A small, strict-enough XML reader for OpenRaster's `stack.xml`:
//! elements and attributes only. Text, comments, processing instructions,
//! CDATA and DOCTYPE declarations are skipped. Nesting and element counts
//! are bounded.

#[derive(Debug, Default)]
pub(crate) struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
}

impl Element {
    pub(crate) fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

const MAX_DEPTH: usize = 128;
const MAX_ELEMENTS: usize = 100_000;

pub(crate) fn parse(text: &str) -> Result<Element, String> {
    let mut p = Parser {
        s: text.trim_start_matches('\u{feff}').as_bytes(),
        i: 0,
        elements: 0,
    };
    loop {
        p.skip_ws();
        if p.starts(b"<?") {
            p.skip_past(b"?>")?;
        } else if p.starts(b"<!--") {
            p.skip_past(b"-->")?;
        } else if p.starts(b"<!") {
            p.skip_past(b">")?;
        } else {
            break;
        }
    }
    p.element(0)
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    elements: usize,
}

impl Parser<'_> {
    fn starts(&self, p: &[u8]) -> bool {
        self.s[self.i..].starts_with(p)
    }

    fn skip_ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn skip_past(&mut self, end: &[u8]) -> Result<(), String> {
        match self.s[self.i..].windows(end.len()).position(|w| w == end) {
            Some(p) => {
                self.i += p + end.len();
                Ok(())
            }
            None => Err("unterminated markup".into()),
        }
    }

    fn expect(&mut self, c: u8) -> Result<(), String> {
        if self.s.get(self.i) == Some(&c) {
            self.i += 1;
            Ok(())
        } else {
            Err(format!("expected '{}'", c as char))
        }
    }

    fn name(&mut self) -> Result<String, String> {
        let start = self.i;
        while self.i < self.s.len() {
            let c = self.s[self.i];
            if c.is_ascii_whitespace() || matches!(c, b'=' | b'>' | b'/' | b'<' | b'"' | b'\'') {
                break;
            }
            self.i += 1;
        }
        if start == self.i {
            return Err("expected a name".into());
        }
        Ok(String::from_utf8_lossy(&self.s[start..self.i]).into_owned())
    }

    fn element(&mut self, depth: usize) -> Result<Element, String> {
        if depth > MAX_DEPTH {
            return Err("elements are nested too deeply".into());
        }
        self.elements += 1;
        if self.elements > MAX_ELEMENTS {
            return Err("too many elements".into());
        }
        self.expect(b'<')?;
        let mut el = Element {
            name: self.name()?,
            ..Element::default()
        };
        loop {
            self.skip_ws();
            if self.starts(b"/>") {
                self.i += 2;
                return Ok(el);
            }
            if self.starts(b">") {
                self.i += 1;
                break;
            }
            let key = self.name()?;
            self.skip_ws();
            self.expect(b'=')?;
            self.skip_ws();
            let quote = *self.s.get(self.i).ok_or("unexpected end")?;
            if quote != b'"' && quote != b'\'' {
                return Err("attribute values must be quoted".into());
            }
            self.i += 1;
            let start = self.i;
            while self.i < self.s.len() && self.s[self.i] != quote {
                self.i += 1;
            }
            if self.i >= self.s.len() {
                return Err("unterminated attribute".into());
            }
            let raw = String::from_utf8_lossy(&self.s[start..self.i]).into_owned();
            self.i += 1;
            el.attrs.push((key, unescape(&raw)));
        }
        loop {
            while self.i < self.s.len() && self.s[self.i] != b'<' {
                self.i += 1;
            }
            if self.i >= self.s.len() {
                return Err(format!("element <{}> is not closed", el.name));
            }
            if self.starts(b"</") {
                self.i += 2;
                let end = self.name()?;
                self.skip_ws();
                self.expect(b'>')?;
                if end != el.name {
                    return Err(format!("mismatched </{end}>"));
                }
                return Ok(el);
            } else if self.starts(b"<!--") {
                self.skip_past(b"-->")?;
            } else if self.starts(b"<![CDATA[") {
                self.skip_past(b"]]>")?;
            } else if self.starts(b"<?") {
                self.skip_past(b"?>")?;
            } else {
                let child = self.element(depth + 1)?;
                el.children.push(child);
            }
        }
    }
}

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        rest = &rest[p..];
        let Some(end) = rest.find(';').filter(|e| *e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                u32::from_str_radix(&ent[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

pub(crate) fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stack_xml() {
        let doc = r#"<?xml version='1.0' encoding='UTF-8'?>
<!-- comment -->
<image version="0.0.5" w="64" h="32">
  <stack>
    <layer name="A &amp; B &#233;" src="data/a.png" x="1" y='2'/>
    <stack name="g"><layer src="data/b.png"/></stack>
    text is ignored
  </stack>
</image>"#;
        let root = parse(doc).expect("parse");
        assert_eq!(root.name, "image");
        assert_eq!(root.attr("w"), Some("64"));
        let stack = &root.children[0];
        assert_eq!(stack.children.len(), 2);
        assert_eq!(stack.children[0].attr("name"), Some("A & B é"));
        assert_eq!(stack.children[0].attr("y"), Some("2"));
        assert_eq!(
            stack.children[1].children[0].attr("src"),
            Some("data/b.png")
        );
    }

    #[test]
    fn rejects_malformed_input() {
        assert!(parse("<image><stack></image>").is_err());
        assert!(parse("<image a=b/>").is_err());
        assert!(parse("<image").is_err());
        let deep = "<a>".repeat(200) + &"</a>".repeat(200);
        assert!(parse(&deep).is_err());
    }

    #[test]
    fn escape_round_trips() {
        let s = "a<b>&\"c'";
        assert_eq!(unescape(&escape(s)), s);
    }
}
