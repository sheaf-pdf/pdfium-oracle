//! A reader of the files PDFium saves and the content it writes, as
//! pdfium.py's `pdf_value`, `saved_objects` and `content_tokens` read them.
//! Anything else stops the recording.

use std::collections::HashMap;

use anyhow::{Result, anyhow, bail};

/// A value as pdfium.py's reader gives one. A name and a string compare
/// alike where their bytes do, as Python's `bytes` subclasses do.
#[derive(Clone, Debug)]
// The generation and the keyword are read as pdfium.py reads them, though
// forms-ap never asks for them.
#[allow(dead_code)]
pub enum Value {
    /// Its entries in the order first written; a key written again takes
    /// the later value in the first place, as a Python dict does.
    Dict(Vec<(Vec<u8>, Value)>),
    Array(Vec<Value>),
    Name(Vec<u8>),
    Str(Vec<u8>),
    /// A number: its value as this reader takes it, and its word as the
    /// file writes it.
    Num(f64, Vec<u8>),
    Ref(u64, u64),
    /// `true`, `false` or `null`.
    Keyword(&'static str),
    /// An operator, read by `content_tokens` alone.
    Op(Vec<u8>),
}

impl Value {
    pub fn get(&self, key: &[u8]) -> Option<&Value> {
        match self {
            Value::Dict(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Python's `value == Name(bytes)`: a name or a string of those bytes.
    pub fn is_bytes(&self, want: &[u8]) -> bool {
        matches!(self, Value::Name(b) | Value::Str(b) if b == want)
    }

    /// Python's truth of a value: what `x or default` keeps.
    pub fn truthy(&self) -> bool {
        match self {
            Value::Dict(v) => !v.is_empty(),
            Value::Array(v) => !v.is_empty(),
            Value::Name(v) | Value::Str(v) | Value::Op(v) => !v.is_empty(),
            Value::Num(n, _) => *n != 0.0,
            Value::Ref(..) | Value::Keyword(_) => true,
        }
    }
}

const WHITE: &[u8] = b"\0\t\n\x0c\r ";
const DELIMS: &[u8] = b"()<>[]{}/%";

/// Python's `\s` in a bytes pattern.
fn re_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn skip(data: &[u8], mut i: usize) -> usize {
    while i < data.len() {
        if WHITE.contains(&data[i]) {
            i += 1;
        } else if data[i] == b'%' {
            while i < data.len() && data[i] != b'\r' && data[i] != b'\n' {
                i += 1;
            }
        } else {
            break;
        }
    }
    i
}

/// The literal string opening at `data[i]`, and where it ends.
fn literal(data: &[u8], mut i: usize) -> Result<(Vec<u8>, usize)> {
    let (mut out, mut depth) = (Vec::new(), 1);
    i += 1;
    loop {
        let Some(&b) = data.get(i) else { bail!("a string doesn't end") };
        if b == b'\\' {
            i += 1;
            let Some(&c) = data.get(i) else { bail!("a string ends in `\\`") };
            let escaped = match c {
                b'n' => Some(b'\n'),
                b'r' => Some(b'\r'),
                b't' => Some(b'\t'),
                b'b' => Some(0x08),
                b'f' => Some(0x0c),
                b'(' | b')' | b'\\' => Some(c),
                _ => None,
            };
            if let Some(e) = escaped {
                out.push(e);
                i += 1;
            } else if (b'0'..=b'7').contains(&c) {
                let mut j = i;
                while j < (i + 3).min(data.len()) && (b'0'..=b'7').contains(&data[j]) {
                    j += 1;
                }
                let v = data[i..j].iter().fold(0u32, |v, d| v * 8 + (d - b'0') as u32);
                out.push((v & 0xFF) as u8);
                i = j;
            } else if c == b'\r' || c == b'\n' {
                i += if data[i..].starts_with(b"\r\n") { 2 } else { 1 };
            } else {
                out.push(c);
                i += 1;
            }
            continue;
        }
        if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth == 0 {
                return Ok((out, i + 1));
            }
        }
        out.push(b);
        i += 1;
    }
}

fn word(data: &[u8], i: usize) -> (&[u8], usize) {
    let mut j = i;
    while j < data.len() && !WHITE.contains(&data[j]) && !DELIMS.contains(&data[j]) {
        j += 1;
    }
    (&data[i..j], j)
}

/// Python's `float(word)` (`fmt::py_float`).
fn number(word: &[u8]) -> Option<f64> {
    crate::fmt::py_float(std::str::from_utf8(word).ok()?)
}

fn digits(w: &[u8]) -> Option<u64> {
    if w.is_empty() || !w.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(w).ok()?.parse().ok()
}

/// `re.match(rb"\s*(\d+)\s+R(?=[\s/<>\[\]()%]|$)", window)`: the
/// generation and the match's end.
fn reference_tail(w: &[u8]) -> Option<(u64, usize)> {
    let mut p = 0;
    while p < w.len() && re_space(w[p]) {
        p += 1;
    }
    let start = p;
    while p < w.len() && w[p].is_ascii_digit() {
        p += 1;
    }
    let generation = digits(&w[start..p])?;
    let spaced = p;
    while p < w.len() && re_space(w[p]) {
        p += 1;
    }
    if p == spaced || w.get(p) != Some(&b'R') {
        return None;
    }
    p += 1;
    match w.get(p) {
        None => Some((generation, p)),
        Some(&c) if re_space(c) || b"/<>[]()%".contains(&c) => Some((generation, p)),
        _ => None,
    }
}

fn hex(data: &[u8]) -> Result<Vec<u8>> {
    let kept: Vec<u8> = data.iter().copied().filter(|b| !re_space(*b)).collect();
    if kept.len() % 2 == 1 || !kept.iter().all(u8::is_ascii_hexdigit) {
        bail!("a hex string fromhex refuses");
    }
    Ok(kept.chunks(2).map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap()).collect())
}

/// How deep a saved object may nest: pdfium.py's reading recursed, and
/// Python stops a recursion at about 1,000 calls.
pub const DEPTH: usize = 1000;

/// The object at `data[i]` as PDFium saves one, and where it ends.
pub fn value(data: &[u8], i: usize) -> Result<(Value, usize)> {
    value_at(data, i, 0)
}

/// `value`, `depth` arrays and dictionaries in.
fn value_at(data: &[u8], i: usize, depth: usize) -> Result<(Value, usize)> {
    if depth > DEPTH {
        bail!("a saved object nests deeper than {DEPTH} (as pdfium.py's reading, Python's recursion limit)");
    }
    let mut i = skip(data, i);
    let rest = &data[i..];
    if rest.starts_with(b"<<") {
        let mut out: Vec<(Vec<u8>, Value)> = Vec::new();
        i += 2;
        loop {
            i = skip(data, i);
            if data[i..].starts_with(b">>") {
                return Ok((Value::Dict(out), i + 2));
            }
            let (key, j) = value_at(data, i, depth + 1)?;
            let Value::Name(key) = key else { bail!("a dictionary's key isn't a name") };
            let (v, j) = value_at(data, j, depth + 1)?;
            match out.iter_mut().find(|(k, _)| *k == key) {
                Some(slot) => slot.1 = v,
                None => out.push((key, v)),
            }
            i = j;
        }
    }
    match rest.first() {
        Some(b'[') => {
            let mut out = Vec::new();
            i += 1;
            loop {
                i = skip(data, i);
                if data.get(i) == Some(&b']') {
                    return Ok((Value::Array(out), i + 1));
                }
                let (v, j) = value_at(data, i, depth + 1)?;
                out.push(v);
                i = j;
            }
        }
        Some(b'/') => {
            let (w, j) = word(data, i + 1);
            return Ok((Value::Name(w.to_vec()), j));
        }
        Some(b'(') => {
            let (s, j) = literal(data, i)?;
            return Ok((Value::Str(s), j));
        }
        Some(b'<') => {
            let j = i + data[i..].iter().position(|&c| c == b'>').ok_or_else(|| anyhow!("a hex string doesn't end"))?;
            return Ok((Value::Str(hex(&data[i + 1..j])?), j + 1));
        }
        _ => {}
    }
    let (w, j) = word(data, i);
    match w {
        b"true" => return Ok((Value::Keyword("true"), j)),
        b"false" => return Ok((Value::Keyword("false"), j)),
        b"null" => return Ok((Value::Keyword("null"), j)),
        _ => {}
    }
    let Some(n) = number(w) else { bail!("{:?} isn't an object", String::from_utf8_lossy(w)) };
    if let Some(num) = digits(w)
        && let Some((generation, end)) = reference_tail(&data[j..(j + 24).min(data.len())])
    {
        return Ok((Value::Ref(num, generation), j + end));
    }
    Ok((Value::Num(n, w.to_vec()), j))
}

/// Each object of a file PDFium saved, by its number: its value, and its
/// stream's bytes (inflated where it says /FlateDecode) or None. Each line
/// that starts `N 0 obj` is an object, as pdfium.py's
/// `re.finditer(rb"(?m)^(\d+) 0 obj\s*")` found them, but for a line in
/// an object's body or its stream's data: the search goes on where the
/// object ends, where pdfium.py's went on in its body and read a line
/// `N 0 obj` in stream data (an XMP `/Metadata` stream, which PDFium saves
/// uncompressed) as object N.
pub struct Objects {
    order: Vec<u64>,
    by_number: HashMap<u64, (Value, Option<Vec<u8>>)>,
}

impl Objects {
    pub fn read(data: &[u8]) -> Result<Objects> {
        let mut out = Objects { order: Vec::new(), by_number: HashMap::new() };
        let mut at = 0;
        while at < data.len() {
            let Some((number, end)) = object_head(data, at) else {
                // The next line's start.
                match data[at..].iter().position(|&c| c == b'\n') {
                    Some(p) => at += p + 1,
                    None => break,
                }
                continue;
            };
            let (v, i) = value(data, end)?;
            // Where the object ends: past its value, or its stream's data.
            let mut past = i;
            let mut stream = None;
            if let Some(s) = stream_head(&data[i..(i + 16).min(data.len())]) {
                let Some(Value::Num(length, _)) = v.get(b"Length") else {
                    bail!("a saved stream's /Length isn't a direct number")
                };
                if !length.is_finite() {
                    bail!("a saved stream's /Length isn't a whole number");
                }
                let start = (i + s).min(data.len());
                past = start.saturating_add(length.trunc().max(0.0) as usize).min(data.len());
                let bytes = &data[start..past];
                stream = Some(match v.get(b"Filter") {
                    Some(f) if f.is_bytes(b"FlateDecode") => miniz_oxide::inflate::decompress_to_vec_zlib(bytes)
                        .map_err(|e| anyhow!("a saved stream doesn't inflate: {e:?}"))?,
                    Some(_) => bail!("a saved stream's filter isn't /FlateDecode alone"),
                    None => bytes.to_vec(),
                });
            }
            if out.by_number.insert(number, (v, stream)).is_none() {
                out.order.push(number);
            }
            // The search goes on from the next line's start after it.
            at = past;
            if at > 0 && data[at - 1] != b'\n' {
                match data[at..].iter().position(|&c| c == b'\n') {
                    Some(p) => at += p + 1,
                    None => break,
                }
            }
        }
        Ok(out)
    }

    pub fn get(&self, number: u64) -> Option<&(Value, Option<Vec<u8>>)> {
        self.by_number.get(&number)
    }

    /// Each object's value, in the order first saved.
    pub fn values(&self) -> impl Iterator<Item = &Value> {
        self.order.iter().map(|n| &self.by_number[n].0)
    }
}

/// `^(\d+) 0 obj\s*` at a line's start `at`: the number and the match's end.
fn object_head(data: &[u8], at: usize) -> Option<(u64, usize)> {
    let mut p = at;
    while p < data.len() && data[p].is_ascii_digit() {
        p += 1;
    }
    let number = digits(&data[at..p])?;
    if !data[p..].starts_with(b" 0 obj") {
        return None;
    }
    p += 6;
    while p < data.len() && re_space(data[p]) {
        p += 1;
    }
    Some((number, p))
}

/// `\s*stream\r?\n` at a window's start: where the data starts.
fn stream_head(w: &[u8]) -> Option<usize> {
    let mut p = 0;
    while p < w.len() && re_space(w[p]) {
        p += 1;
    }
    if !w[p..].starts_with(b"stream") {
        return None;
    }
    p += 6;
    if w.get(p) == Some(&b'\r') {
        p += 1;
    }
    (w.get(p) == Some(&b'\n')).then_some(p + 1)
}

/// A content stream's word as PDFium's parser reads one
/// (CPDF_StreamParser::ParseNextElement, then FX_Number's GetFloat): a
/// number where every byte is one of `0-9+-.`, else an operator (`1e1`,
/// `inf` and `1_0` are operators to PDFium, never Python's float of them).
/// A number with a `.` is StringToFloat's: its leading signs dropped but a
/// `-` before the rest, then the longest prefix fast_float reads (an
/// optional `-`, digits, a `.` and digits), the f32 nearest it, 0 where
/// there are no digits (`1.2.3` is 1.2, `+-5.0` -5). Any other is an
/// integer: its sign, the digits after it, 0 where a uint32 (unsigned) or a
/// C int (signed) can't hold them, then the f32 nearest that (`5-` is 5,
/// `--5` 0).
fn content_word(w: &[u8]) -> Value {
    if !w.iter().all(|c| c.is_ascii_digit() || b"+-.".contains(c)) {
        return Value::Op(w.to_vec());
    }
    let digits = |s: &[u8]| s.iter().take_while(|c| c.is_ascii_digit()).count();
    let x: f32 = if w.contains(&b'.') {
        let signs = w.iter().take_while(|c| b"+-".contains(c)).count();
        let s = &w[if signs > 0 && w[signs - 1] == b'-' { signs - 1 } else { signs }..];
        let sign = usize::from(s.first() == Some(&b'-'));
        let whole = digits(&s[sign..]);
        let mut end = sign + whole;
        let mut fraction = 0;
        if s.get(end) == Some(&b'.') {
            fraction = digits(&s[end + 1..]);
            end += 1 + fraction;
        }
        match whole + fraction {
            0 => 0.0,
            _ => std::str::from_utf8(&s[..end]).expect("ASCII").parse().expect("a sign, digits and a point"),
        }
    } else {
        let (signed, negative, rest) = match w[0] {
            b'+' => (true, false, &w[1..]),
            b'-' => (true, true, &w[1..]),
            _ => (false, false, w),
        };
        let value = rest[..digits(rest)]
            .iter()
            .try_fold(0u32, |v, d| v.checked_mul(10)?.checked_add((d - b'0') as u32))
            .unwrap_or(0);
        let limit = if negative { 1 << 31 } else { i32::MAX as u32 };
        match (signed && value > limit, negative) {
            (true, _) => 0.0,
            (false, true) => -(value as i64) as f32,
            (false, false) => value as f32,
        }
    };
    Value::Num(x as f64, w.to_vec())
}

/// A content stream's operands and operators in order: numbers, names,
/// strings, arrays, operators as `Value::Op`.
pub fn content_tokens(data: &[u8]) -> Result<Vec<Value>> {
    let (mut out, mut stack): (Vec<Value>, Vec<Vec<Value>>) = (Vec::new(), Vec::new());
    let mut i = 0;
    loop {
        i = skip(data, i);
        if i >= data.len() {
            break;
        }
        match data[i] {
            b'[' => {
                // Arrays nested past DEPTH are refused: a value nested so
                // deep is one the tool (and pdfium.py's reading of it) can't
                // walk.
                if stack.len() >= DEPTH {
                    bail!("a saved content stream's arrays nest deeper than {DEPTH}");
                }
                stack.push(std::mem::take(&mut out));
                i += 1;
            }
            b']' => {
                let Some(outer) = stack.pop() else { bail!("`]` with no `[`") };
                let inner = std::mem::replace(&mut out, outer);
                out.push(Value::Array(inner));
                i += 1;
            }
            b'/' | b'(' | b'<' => {
                let (v, j) = value(data, i)?;
                out.push(v);
                i = j;
            }
            _ => {
                let (w, j) = word(data, i);
                if w.is_empty() {
                    bail!("{:?} in a content stream", data[i] as char);
                }
                out.push(content_word(w));
                i = j;
            }
        }
    }
    if !stack.is_empty() {
        bail!("`[` with no `]`");
    }
    Ok(out)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// `depth` dictionaries, each the one before's /A.
    fn nested(depth: usize) -> Vec<u8> {
        let mut data = b"<< /A ".repeat(depth);
        data.extend_from_slice(b"1");
        data.extend_from_slice(&b" >>".repeat(depth));
        data
    }

    /// `f` run on a thread with the stack the tool's own thread has.
    pub fn on_the_tools_stack(f: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new().stack_size(crate::STACK).spawn(f).unwrap().join().unwrap();
    }

    /// Each word as PDFium's content parser reads it, as a direct call of
    /// chromium/8152 gave it (FPDFPathSegment_GetPoint): a word of other
    /// bytes than `0-9+-.` an operator, an integer past its type 0, and a
    /// spelling no other reader takes as PDFium's prefixes read it.
    #[test]
    fn content_words_are_read_as_pdfium_reads_them() {
        let num = |w: &str| match content_word(w.as_bytes()) {
            Value::Num(n, _) => n,
            v => panic!("{w}: {v:?}"),
        };
        for (word, want) in [
            ("10", 10.0),
            ("-.5", -0.5),
            ("+.5", 0.5),
            ("5.", 5.0),
            ("007", 7.0),
            ("00.10", 0.1f32 as f64),
            ("1.2", 1.2f32 as f64),
            ("16777217", 16777216.0),
            ("4294967295", 4294967296.0),
            ("2147483648", 2147483648.0),
            ("5000000000", 0.0),
            ("+3000000000", 0.0),
            ("-2147483649", 0.0),
            ("-2147483648", -2147483648.0),
            ("+2147483647", 2147483648.0),
            ("1.2.3", 1.2f32 as f64),
            ("--5", 0.0),
            ("5-", 5.0),
            ("+", 0.0),
            (".", 0.0),
            ("-", 0.0),
            ("-.", 0.0),
            ("-+5.", 5.0),
            ("+-5.0", -5.0),
            ("--5.0", -5.0),
            ("1.-5", 1.0),
            (".5-", 0.5),
            ("5.5.5", 5.5),
            ("+-", 0.0),
            ("-+-.5", -0.5),
            ("..5", 0.0),
            ("-..5", 0.0),
            ("1..2", 1.0),
        ] {
            let got = num(word);
            assert!(got == want, "{word}: {got} for {want}");
        }
        // An integer's -0 is 0, as PDFium's int holds it; a real's keeps its
        // sign.
        assert!(num("-0").is_sign_positive());
        assert!(num("-0.0").is_sign_negative());
        assert!(num("-0.").is_sign_negative());
        assert_eq!(num("1000000000000000000000000000000000000000000000.0"), f64::INFINITY);
        for word in ["1e1", "inf", "nan", "Infinity", "1_0", "Tf", "J"] {
            assert!(matches!(content_word(word.as_bytes()), Value::Op(_)), "{word}");
        }
    }

    /// A line `N 0 obj` in an object's stream data isn't an object: the
    /// object before it keeps its number, and the one after is read.
    #[test]
    fn objects_are_never_read_out_of_stream_data() {
        let meta = b"<x>\n4 0 obj\n<< /AS /Fake >>\nendobj\n</x>";
        let mut data = b"%PDF-1.7\n4 0 obj\n<< /T (f) >>\nendobj\n".to_vec();
        data.extend_from_slice(format!("7 0 obj\n<< /Type /Metadata /Length {} >>\nstream\n", meta.len()).as_bytes());
        data.extend_from_slice(meta);
        data.extend_from_slice(b"\nendstream\nendobj\n8 0 obj\n<< /V (g) >>\nendobj\n");
        let objects = Objects::read(&data).unwrap();
        assert_eq!(objects.order, [4, 7, 8]);
        assert!(objects.get(8).unwrap().0.get(b"V").is_some_and(|v| v.is_bytes(b"g")));
        assert!(objects.get(4).unwrap().0.get(b"T").is_some_and(|t| t.is_bytes(b"f")));
        assert_eq!(objects.get(7).unwrap().1.as_deref(), Some(meta.as_slice()));
    }

    #[test]
    fn an_object_nested_past_the_depth_is_refused() {
        on_the_tools_stack(nested_past_the_depth);
    }

    fn nested_past_the_depth() {
        assert!(value(&nested(DEPTH), 0).is_ok());
        let e = value(&nested(DEPTH + 1), 0).unwrap_err().to_string();
        assert!(e.contains("nests deeper than 1000"), "{e}");
        assert!(value(&b"[".repeat(100_000), 0).is_err());
        assert!(content_tokens(&b"[".repeat(DEPTH)).unwrap_err().to_string().contains("`[` with no `]`"));
        let e = content_tokens(&b"[".repeat(DEPTH + 1)).unwrap_err().to_string();
        assert!(e.contains("nest deeper than 1000"), "{e}");
        assert!(content_tokens(&b"<<".repeat(100_000)).is_err());
    }
}
