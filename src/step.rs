//! ISO 10303-21 (STEP physical file) reader.
//!
//! Zero-copy byte scanner producing [`Value`] trees. Strings are decoded
//! (Part-21 `\X\`, `\X2\`, `\X4\`, `\S\`, `''`) to UTF-8.

use crate::value::Value;

#[derive(Debug, Clone, thiserror::Error)]
#[error("Part-21 parse error at byte {offset} (line {line}): {msg}")]
pub struct ParseError {
    pub offset: usize,
    pub line: usize,
    pub msg: String,
}

/// One `#id = TYPE(...)` record before schema resolution.
#[derive(Debug, Clone)]
pub struct RawRecord {
    pub id: u32,
    /// Upper-case entity name; `None` for complex (multi-leaf) instances.
    pub ty: Option<Box<str>>,
    pub attrs: Vec<Value>,
    /// For complex instances: every (TYPE, attrs) part.
    pub parts: Vec<(Box<str>, Vec<Value>)>,
}

#[derive(Debug, Clone, Default)]
pub struct RawHeader {
    pub entries: Vec<(String, Vec<Value>)>,
}

pub struct RawFile {
    pub header: RawHeader,
    pub records: Vec<RawRecord>,
    pub warnings: Vec<String>,
}

pub(crate) struct Scanner<'a> {
    pub b: &'a [u8],
    pub i: usize,
}

impl<'a> Scanner<'a> {
    pub fn new(b: &'a [u8]) -> Self {
        Scanner { b, i: 0 }
    }
    fn err(&self, msg: impl Into<String>) -> ParseError {
        let line = self.b[..self.i.min(self.b.len())].iter().filter(|&&c| c == b'\n').count() + 1;
        ParseError {
            offset: self.i,
            line,
            msg: msg.into(),
        }
    }
    #[inline]
    fn ws(&mut self) {
        loop {
            while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
            if self.i + 1 < self.b.len() && self.b[self.i] == b'/' && self.b[self.i + 1] == b'*' {
                match memchr::memmem::find(&self.b[self.i + 2..], b"*/") {
                    Some(p) => self.i += p + 4,
                    None => self.i = self.b.len(),
                }
                continue;
            }
            break;
        }
    }
    #[inline]
    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.b.get(self.i).copied()
    }
    fn expect(&mut self, c: u8) -> Result<(), ParseError> {
        if self.peek() == Some(c) {
            self.i += 1;
            Ok(())
        } else {
            Err(self.err(format!(
                "expected '{}' found {:?}",
                c as char,
                self.b.get(self.i).map(|&c| c as char)
            )))
        }
    }
    fn keyword(&mut self) -> &'a str {
        self.ws();
        let s = self.i;
        while self.i < self.b.len() && (self.b[self.i].is_ascii_alphanumeric() || self.b[self.i] == b'_' || self.b[self.i] == b'-') {
            self.i += 1;
        }
        std::str::from_utf8(&self.b[s..self.i]).unwrap_or("")
    }
    fn number(&mut self) -> Result<Value, ParseError> {
        let s = self.i;
        if matches!(self.b.get(self.i), Some(b'+') | Some(b'-')) {
            self.i += 1;
        }
        let mut is_real = false;
        while self.i < self.b.len() {
            let c = self.b[self.i];
            if c.is_ascii_digit() {
                self.i += 1;
            } else if c == b'.' || c == b'E' || c == b'e' {
                is_real = true;
                self.i += 1;
                if (c == b'E' || c == b'e') && matches!(self.b.get(self.i), Some(b'+') | Some(b'-')) {
                    self.i += 1;
                }
            } else {
                break;
            }
        }
        let txt = std::str::from_utf8(&self.b[s..self.i]).unwrap_or("");
        if is_real {
            parse_real(txt)
                .map(Value::Real)
                .ok_or_else(|| self.err(format!("bad real {txt:?}")))
        } else {
            match txt.parse::<i64>() {
                Ok(v) => Ok(Value::Integer(v)),
                Err(_) => parse_real(txt)
                    .map(Value::Real)
                    .ok_or_else(|| self.err(format!("bad integer {txt:?}"))),
            }
        }
    }
    fn string(&mut self) -> Result<Value, ParseError> {
        // at opening quote
        self.i += 1;
        let s = self.i;
        let mut needs_decode = false;
        loop {
            match memchr::memchr2(b'\'', b'\\', &self.b[self.i..]) {
                None => return Err(self.err("unterminated string")),
                Some(p) => {
                    self.i += p;
                    if self.b[self.i] == b'\\' {
                        needs_decode = true;
                        // `\S\c` consumes the following character, even a quote.
                        if self.b[self.i..].starts_with(b"\\\\") {
                            self.i += 2;
                        } else if self.b[self.i..].starts_with(b"\\S\\") && self.i + 3 < self.b.len() {
                            self.i += 4;
                        } else {
                            self.i += 1;
                        }
                        continue;
                    }
                    // quote
                    if self.b.get(self.i + 1) == Some(&b'\'') {
                        needs_decode = true;
                        self.i += 2;
                        continue;
                    }
                    break;
                }
            }
        }
        let raw = &self.b[s..self.i];
        self.i += 1;
        if !needs_decode {
            if let Ok(st) = std::str::from_utf8(raw) {
                return Ok(Value::String(st.into()));
            }
        }
        Ok(Value::String(decode_string(raw).into()))
    }
    pub fn value(&mut self) -> Result<Value, ParseError> {
        match self.peek() {
            None => Err(self.err("unexpected end of file")),
            Some(b'$') => {
                self.i += 1;
                Ok(Value::Null)
            }
            Some(b'*') => {
                self.i += 1;
                Ok(Value::Derived)
            }
            Some(b'#') => {
                self.i += 1;
                let s = self.i;
                while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
                    self.i += 1;
                }
                let txt = std::str::from_utf8(&self.b[s..self.i]).unwrap();
                txt.parse::<u32>().map(Value::Ref).map_err(|_| self.err("bad reference"))
            }
            Some(b'\'') => self.string(),
            Some(b'"') => {
                self.i += 1;
                let s = self.i;
                while self.i < self.b.len() && self.b[self.i] != b'"' {
                    self.i += 1;
                }
                let txt = String::from_utf8_lossy(&self.b[s..self.i]).into_owned();
                self.i += 1;
                Ok(Value::Binary(txt.into()))
            }
            Some(b'.') => {
                self.i += 1;
                let s = self.i;
                while self.i < self.b.len() && self.b[self.i] != b'.' {
                    self.i += 1;
                }
                let txt = std::str::from_utf8(&self.b[s..self.i]).unwrap_or("").trim().to_ascii_uppercase();
                self.i += 1;
                Ok(Value::Enum(txt.into()))
            }
            Some(b'(') => {
                self.i += 1;
                let mut items = Vec::new();
                if self.peek() == Some(b')') {
                    self.i += 1;
                    return Ok(Value::List(items.into()));
                }
                loop {
                    items.push(self.value()?);
                    match self.peek() {
                        Some(b',') => self.i += 1,
                        Some(b')') => {
                            self.i += 1;
                            break;
                        }
                        _ => return Err(self.err("expected ',' or ')' in list")),
                    }
                }
                Ok(Value::List(items.into()))
            }
            Some(c) if c == b'-' || c == b'+' || c.is_ascii_digit() => self.number(),
            Some(c) if c.is_ascii_alphabetic() => {
                let kw = self.keyword().to_ascii_uppercase();
                self.expect(b'(')?;
                let inner = if self.peek() == Some(b')') { Value::Null } else { self.value()? };
                self.expect(b')')?;
                Ok(Value::Typed(Box::new((kw.into(), inner))))
            }
            Some(c) => Err(self.err(format!("unexpected character {:?}", c as char))),
        }
    }
    fn params(&mut self) -> Result<Vec<Value>, ParseError> {
        self.expect(b'(')?;
        let mut out = Vec::new();
        if self.peek() == Some(b')') {
            self.i += 1;
            return Ok(out);
        }
        loop {
            out.push(self.value()?);
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b')') => {
                    self.i += 1;
                    return Ok(out);
                }
                _ => return Err(self.err("expected ',' or ')' in parameter list")),
            }
        }
    }
}

fn parse_real(t: &str) -> Option<f64> {
    if let Ok(v) = t.parse::<f64>() {
        return Some(v);
    }
    // "1.E-05" / "-1.e3" / ".5"
    let fixed = t.replace(".E", ".0E").replace(".e", ".0e");
    let fixed = if fixed.starts_with('.') { format!("0{fixed}") } else { fixed };
    fixed.parse::<f64>().ok()
}

fn hex(b: u8) -> Option<u32> {
    (b as char).to_digit(16)
}

/// Decode Part-21 string escapes into UTF-8.
pub fn decode_string(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    let mut pending: Vec<u8> = Vec::new(); // raw non-ASCII bytes (assumed UTF-8, else Latin-1)
    let flush = |pending: &mut Vec<u8>, out: &mut String| {
        if !pending.is_empty() {
            match std::str::from_utf8(pending) {
                Ok(s) => out.push_str(s),
                Err(_) => out.extend(pending.iter().map(|&b| b as char)),
            }
            pending.clear();
        }
    };
    while i < raw.len() {
        let c = raw[i];
        if c == b'\'' && raw.get(i + 1) == Some(&b'\'') {
            flush(&mut pending, &mut out);
            out.push('\'');
            i += 2;
            continue;
        }
        if c == b'\\' {
            flush(&mut pending, &mut out);
            let rest = &raw[i..];
            if rest.starts_with(b"\\X2\\") {
                let mut j = i + 4;
                let mut units = vec![];
                while j + 4 <= raw.len() && raw[j] != b'\\' {
                    let v = (0..4).try_fold(0u32, |acc, k| hex(raw[j + k]).map(|h| acc * 16 + h));
                    match v {
                        Some(v) => units.push(v as u16),
                        None => break,
                    }
                    j += 4;
                }
                out.push_str(&String::from_utf16_lossy(&units));
                if raw[j..].starts_with(b"\\X0\\") {
                    j += 4;
                }
                i = j;
                continue;
            }
            if rest.starts_with(b"\\X4\\") {
                let mut j = i + 4;
                while j + 8 <= raw.len() && raw[j] != b'\\' {
                    let v = (0..8).try_fold(0u32, |acc, k| hex(raw[j + k]).map(|h| acc * 16 + h));
                    match v.and_then(char::from_u32) {
                        Some(ch) => out.push(ch),
                        None => break,
                    }
                    j += 8;
                }
                if raw[j..].starts_with(b"\\X0\\") {
                    j += 4;
                }
                i = j;
                continue;
            }
            if rest.starts_with(b"\\X\\") && rest.len() >= 5 {
                if let (Some(a), Some(b)) = (hex(rest[3]), hex(rest[4])) {
                    out.push(char::from_u32(a * 16 + b).unwrap_or('?'));
                    i += 5;
                    continue;
                }
            }
            if rest.starts_with(b"\\S\\") && rest.len() >= 4 {
                out.push(char::from_u32(rest[3] as u32 + 128).unwrap_or('?'));
                i += 4;
                continue;
            }
            if rest.starts_with(b"\\P") && rest.len() >= 4 && rest[3] == b'\\' {
                i += 4;
                continue;
            }
            if rest.starts_with(b"\\\\") {
                out.push('\\');
                i += 2;
                continue;
            }
            out.push('\\');
            i += 1;
            continue;
        }
        if c < 0x80 {
            flush(&mut pending, &mut out);
            out.push(c as char);
        } else {
            pending.push(c);
        }
        i += 1;
    }
    flush(&mut pending, &mut out);
    out
}

/// Parse a whole Part-21 file.
pub fn parse(bytes: &[u8]) -> Result<RawFile, ParseError> {
    let mut s = Scanner::new(bytes);
    // skip BOM
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        s.i = 3;
    }
    let magic = s.keyword();
    if !magic.eq_ignore_ascii_case("ISO-10303-21") {
        return Err(s.err("not an ISO-10303-21 file"));
    }
    s.expect(b';')?;
    let mut header = RawHeader::default();
    let mut records = Vec::with_capacity(bytes.len() / 60);
    let mut warnings = vec![];
    loop {
        let kw = s.keyword().to_ascii_uppercase();
        match kw.as_str() {
            "HEADER" => {
                s.expect(b';')?;
                loop {
                    let k = s.keyword().to_ascii_uppercase();
                    if k == "ENDSEC" {
                        s.expect(b';')?;
                        break;
                    }
                    if k.is_empty() {
                        return Err(s.err("bad header"));
                    }
                    let p = s.params()?;
                    s.expect(b';')?;
                    header.entries.push((k, p));
                }
            }
            "DATA" => {
                // DATA; or DATA('name',(schemas));
                if s.peek() == Some(b'(') {
                    let _ = s.params()?;
                }
                s.expect(b';')?;
                loop {
                    match s.peek() {
                        Some(b'#') => {}
                        _ => {
                            let k = s.keyword().to_ascii_uppercase();
                            if k == "ENDSEC" {
                                s.expect(b';')?;
                                break;
                            }
                            return Err(s.err(format!("expected entity instance, found {k:?}")));
                        }
                    }
                    s.i += 1;
                    let st = s.i;
                    while s.i < bytes.len() && bytes[s.i].is_ascii_digit() {
                        s.i += 1;
                    }
                    let id: u32 = std::str::from_utf8(&bytes[st..s.i]).unwrap().parse().map_err(|_| s.err("bad id"))?;
                    s.expect(b'=')?;
                    if s.peek() == Some(b'(') {
                        // complex instance
                        s.i += 1;
                        let mut parts = vec![];
                        while s.peek() != Some(b')') {
                            let k = s.keyword().to_ascii_uppercase();
                            if k.is_empty() {
                                return Err(s.err("bad complex instance"));
                            }
                            let p = s.params()?;
                            parts.push((k.into_boxed_str(), p));
                        }
                        s.i += 1;
                        s.expect(b';')?;
                        records.push(RawRecord {
                            id,
                            ty: None,
                            attrs: vec![],
                            parts,
                        });
                    } else {
                        let k = s.keyword().to_ascii_uppercase();
                        let attrs = match s.params() {
                            Ok(a) => a,
                            Err(e) => {
                                // recover: skip to next ';' at line end
                                warnings.push(format!("#{id}: {e}"));
                                while s.i < bytes.len() && bytes[s.i] != b';' {
                                    s.i += 1;
                                }
                                vec![]
                            }
                        };
                        s.expect(b';')?;
                        records.push(RawRecord {
                            id,
                            ty: Some(k.into_boxed_str()),
                            attrs,
                            parts: vec![],
                        });
                    }
                }
            }
            "END-ISO-10303-21" => break,
            "" if s.peek().is_none() => {
                warnings.push("missing END-ISO-10303-21".into());
                break;
            }
            other => return Err(s.err(format!("unexpected section {other:?}"))),
        }
    }
    Ok(RawFile { header, records, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings() {
        assert_eq!(decode_string(b"It''s"), "It's");
        assert_eq!(decode_string(b"\\X2\\00E9\\X0\\t\\X2\\00E9\\X0\\"), "été");
        assert_eq!(decode_string(b"\\X\\E9"), "é");
        assert_eq!(decode_string(b"\\S\\i"), "é");
        assert_eq!(decode_string("caf\u{e9}".as_bytes()), "café");
        assert_eq!(decode_string(b"x \\S\\'"), "x \u{a7}");
    }

    #[test]
    fn small_file() {
        let f = b"ISO-10303-21;\nHEADER;FILE_DESCRIPTION(('x'),'2;1');FILE_NAME('a','b',(''),(''),'','','');FILE_SCHEMA(('IFC4'));ENDSEC;\nDATA;\n#1=IFCCARTESIANPOINT((0.,1.E-05,-2.5));\n#2=IFCPROPERTYSINGLEVALUE('A',$,IFCLABEL('x'),$);\n#3=IFCWALL('g',#4,$,.T.,*,(#1,#2),());\nENDSEC;\nEND-ISO-10303-21;\n";
        let r = parse(f).unwrap();
        assert_eq!(r.records.len(), 3);
        assert_eq!(r.header.entries.len(), 3);
        match &r.records[0].attrs[0] {
            Value::List(l) => assert_eq!(l[1], Value::Real(1e-5)),
            _ => panic!(),
        }
    }
}
