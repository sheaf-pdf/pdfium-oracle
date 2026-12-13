//! How an answer writes what PDFium gives: numbers as C's `%.9g` writes
//! them, bytes as one word, PDFium's UTF-16LE text as UTF-8 (a surrogate
//! alone as WTF-8), and the f32 arithmetic PDFium does; each as pdfium.py's
//! `num`, `esc`, `f32`, `mat_mul` and `mat_apply` do, with the Python
//! semantics a faithful port has to copy.

use anyhow::{Result, bail};

/// A case's text or data longer than this is written by its length and
/// FNV-1a 64 hash, not byte by byte.
pub const LONG: usize = 64;

/// A number as nine significant digits, `"%.9g" % x`: the digits as Rust's
/// exact `{:.8e}` rounds them (half to even, as Python's and C's do), laid
/// out as `%g` lays them out.
pub fn num(x: f64) -> String {
    if x.is_nan() {
        // Python writes a NaN without its sign.
        return "nan".into();
    }
    if x.is_infinite() {
        return if x < 0.0 { "-inf" } else { "inf" }.into();
    }
    let e = format!("{x:.8e}");
    let (mantissa, exp) = e.split_once('e').expect("{:e} writes an exponent");
    let exp: i32 = exp.parse().expect("{:e}'s exponent is a number");
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => ("-", m),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let mut out = String::from(sign);
    if !(-4..9).contains(&exp) {
        let kept = digits.trim_end_matches('0');
        let kept = if kept.is_empty() { "0" } else { kept };
        out.push_str(&kept[..1]);
        if kept.len() > 1 {
            out.push('.');
            out.push_str(&kept[1..]);
        }
        out.push_str(&format!("e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.unsigned_abs()));
    } else if exp >= 0 {
        let (int, frac) = digits.split_at(exp as usize + 1);
        out.push_str(int);
        let frac = frac.trim_end_matches('0');
        if !frac.is_empty() {
            out.push('.');
            out.push_str(frac);
        }
    } else {
        out.push_str("0.");
        out.push_str(&"0".repeat((-exp - 1) as usize));
        out.push_str(digits.trim_end_matches('0'));
    }
    out
}

/// A double rounded to binary32 and back, pdfium.py's `f32`; Python's
/// `struct.pack("<f")` refuses a finite number past binary32's range,
/// which here stops the recording too.
pub fn f32(x: f64) -> Result<f64> {
    let y = x as f32;
    if y.is_infinite() && x.is_finite() {
        bail!("float too large to pack with f format");
    }
    Ok(y as f64)
}

/// A matrix `a b c d e f`, each a double holding an f32.
pub type Matrix = [f64; 6];

pub const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// pdfium.py's `mat_mul`: `l` then `r`, each product and sum in f32.
pub fn mat_mul(l: &Matrix, r: &Matrix) -> Result<Matrix> {
    let [a, b, c, d, e, f] = *l;
    let [ra, rb, rc, rd, re, rf] = *r;
    Ok([
        f32(f32(a * ra)? + f32(b * rc)?)?,
        f32(f32(a * rb)? + f32(b * rd)?)?,
        f32(f32(c * ra)? + f32(d * rc)?)?,
        f32(f32(c * rb)? + f32(d * rd)?)?,
        f32(f32(f32(e * ra)? + f32(f * rc)?)? + re)?,
        f32(f32(f32(e * rb)? + f32(f * rd)?)? + rf)?,
    ])
}

/// pdfium.py's `mat_apply`: the point `(x, y)` moved by `m`, in f32.
pub fn mat_apply(m: &Matrix, x: f64, y: f64) -> Result<(f64, f64)> {
    let [a, b, c, d, e, f] = *m;
    let (x, y) = (f32(x)?, f32(y)?);
    Ok((f32(f32(f32(a * x)? + f32(c * y)?)? + e)?, f32(f32(f32(b * x)? + f32(d * y)?)? + f)?))
}

/// Python's `min(a, b)`: `a` unless `b < a`.
pub fn py_min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// Python's `max(a, b)`: `a` unless `b > a`.
pub fn py_max(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// Python's `float(word)` of an ASCII word: Rust's parser, with the
/// underscores Python takes between digits taken out first.
pub fn py_float(word: &str) -> Option<f64> {
    let word = word.trim_matches(|c: char| c.is_ascii_whitespace());
    if word.contains('_') {
        let b = word.as_bytes();
        let ok = b.iter().enumerate().all(|(i, &c)| {
            c != b'_' || (i > 0 && i + 1 < b.len() && b[i - 1].is_ascii_digit() && b[i + 1].is_ascii_digit())
        });
        if !ok {
            return None;
        }
        return word.replace('_', "").parse().ok();
    }
    word.parse().ok()
}

/// Python's `buf[:n]` for a whole `n`, a negative one counted from the end.
pub fn head(buf: &[u8], n: i64) -> &[u8] {
    let len = buf.len() as i64;
    let end = if n < 0 { (len + n).max(0) } else { n.min(len) };
    &buf[..end as usize]
}

pub fn fnv(data: &[u8]) -> String {
    let mut h: u64 = 0xCBF29CE484222325;
    for &b in data {
        h = (h ^ b as u64).wrapping_mul(0x100000001B3);
    }
    format!("{h:016x}")
}

/// Bytes as one word: printable ASCII as it is but `%`, any other byte
/// `%XX`; none, `%` alone; past LONG bytes, `#` its length `:` its hash.
pub fn esc(data: &[u8]) -> String {
    if data.is_empty() {
        return "%".into();
    }
    if data.len() > LONG {
        return format!("#{}:{}", data.len(), fnv(data));
    }
    let mut out = String::new();
    for &b in data {
        if (0x21..=0x7E).contains(&b) && b != 0x25 {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// UTF-16LE bytes as UTF-8, losing nothing PDFium gave: a pair of
/// surrogates as the character they make, and a surrogate alone (which
/// PDFium keeps, and gives) as WTF-8, its code point's three bytes (U+D800
/// as `ED A0 80`), never as a U+FFFD PDFium didn't give. A lone byte left
/// at the end, which PDFium never gives, is U+FFFD.
pub fn utf16le(data: &[u8]) -> Vec<u8> {
    let (pairs, rest) = data.as_chunks::<2>();
    let units = pairs.iter().map(|p| u16::from_le_bytes(*p));
    let mut out = Vec::new();
    for unit in char::decode_utf16(units) {
        match unit {
            Ok(c) => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            Err(e) => {
                let u = e.unpaired_surrogate();
                out.extend_from_slice(&[
                    0xE0 | (u >> 12) as u8,
                    0x80 | ((u >> 6) & 0x3F) as u8,
                    0x80 | (u & 0x3F) as u8,
                ]);
            }
        }
    }
    if !rest.is_empty() {
        out.extend_from_slice("\u{FFFD}".as_bytes());
    }
    out
}

/// Python's `str.splitlines()`: the lines of `s` without their ends, each
/// end one of the line boundaries Python's str knows.
pub fn py_splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let boundary =
            matches!(c, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}');
        if !boundary {
            continue;
        }
        out.push(&s[start..i]);
        let mut next = i + c.len_utf8();
        if c == '\r' && chars.peek().map(|(_, n)| *n) == Some('\n') {
            chars.next();
            next += 1;
        }
        start = next;
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// Python's `int(text)` of a decimal: whitespace around it and a sign
/// taken, underscores between digits too.
pub fn py_int(text: &str) -> Option<i128> {
    let t = text.trim();
    let (neg, digits) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let b = digits.as_bytes();
    if b.is_empty() || b[0] == b'_' || b[b.len() - 1] == b'_' || digits.contains("__") {
        return None;
    }
    if !b.iter().all(|c| c.is_ascii_digit() || *c == b'_') {
        return None;
    }
    let v: i128 = digits.replace('_', "").parse().ok()?;
    Some(if neg { -v } else { v })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn num_is_percent_9g() {
        for (x, want) in [
            (f64::NAN, "nan"),
            (-f64::NAN, "nan"),
            (f64::INFINITY, "inf"),
            (f64::NEG_INFINITY, "-inf"),
            (0.0, "0"),
            (-0.0, "-0"),
            (6.103515625e-05, "6.10351562e-05"),
            (1e16, "1e+16"),
            (123456789.0, "123456789"),
            (1234567890.0, "1.23456789e+09"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1.5, "1.5"),
            (100.0, "100"),
            (-12.25, "-12.25"),
            (0.1f32 as f64, "0.100000001"),
            (999999999.5, "1e+09"),
            (1e100, "1e+100"),
            (5e-324, "4.94065646e-324"),
        ] {
            assert_eq!(num(x), want, "{x:e}");
        }
    }

    #[test]
    fn python_helpers() {
        assert_eq!(head(b"abcd", 2), b"ab");
        assert_eq!(head(b"abcd", -1), b"abc");
        assert_eq!(head(b"abcd", -9), b"");
        assert_eq!(head(b"abcd", 9), b"abcd");
        assert_eq!(py_splitlines("a\r\nb\rc\nd\x0be"), ["a", "b", "c", "d", "e"]);
        assert_eq!(py_splitlines("a\n\nb\n"), ["a", "", "b"]);
        assert_eq!(py_float("1_000.5"), Some(1000.5));
        assert_eq!(py_float("1__0"), None);
        assert_eq!(py_float("inf"), Some(f64::INFINITY));
        assert_eq!(py_int(" +1_2 "), Some(12));
        assert_eq!(py_int("1.0"), None);
        assert!(f32(1e40).is_err());
    }

    /// Each surrogate alone as its WTF-8 bytes, a pair as its character, a
    /// U+FFFD PDFium gives as itself; a lone byte at the end as U+FFFD.
    #[test]
    fn utf16_text_loses_nothing() {
        for (data, want) in [
            (b"a\x00\x00\xd8b".as_slice(), b"a\xed\xa0\x80\xef\xbf\xbd".as_slice()),
            (b"\x00\xd8", b"\xed\xa0\x80"),
            (b"\x00\xd8a", b"\xed\xa0\x80\xef\xbf\xbd"),
            (b"\x00\xd8A\x00", b"\xed\xa0\x80A"),
            (b"A\x00\x00\xd8", b"A\xed\xa0\x80"),
            (b"\x00\xdcA\x00", b"\xed\xb0\x80A"),
            (b"\xff\xdbA\x00", b"\xed\xaf\xbfA"),
            (b"\x00\xd8\x00\xd8A\x00", b"\xed\xa0\x80\xed\xa0\x80A"),
            (b"\x00\xd8\x00\xd8\x00\xdc", b"\xed\xa0\x80\xf0\x90\x80\x80"),
            (b"\x00\xdc\x00\xd8", b"\xed\xb0\x80\xed\xa0\x80"),
            (b"a", b"\xef\xbf\xbd"),
            (b"\x00\xd8\x00\xdc", "\u{10000}".as_bytes()),
            (b"\x00\xd8\x00\xdcz", b"\xf0\x90\x80\x80\xef\xbf\xbd"),
            (b"\xfd\xff", "\u{FFFD}".as_bytes()),
            (b"", b""),
        ] {
            assert_eq!(utf16le(data), want, "{data:?}");
        }
    }
}
