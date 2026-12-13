//! How an answer writes what PDFium gives: numbers as C's `%.9g` writes
//! them, bytes as one word, and PDFium's UTF-16LE text as UTF-8; each as
//! pdfium.py's `num`, `esc` and `.decode("utf-16le", "replace")` do.

/// A case's text or data longer than this is written by its length and
/// FNV-1a 64 hash, not byte by byte.
const LONG: usize = 64;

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
pub fn f32(x: f64) -> anyhow::Result<f64> {
    let y = x as f32;
    if y.is_infinite() && x.is_finite() {
        anyhow::bail!("float too large to pack with f format");
    }
    Ok(y as f64)
}

fn fnv(data: &[u8]) -> String {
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

/// UTF-16LE bytes as UTF-8, each unpaired surrogate and an odd last byte
/// U+FFFD, as Python's `decode("utf-16le", "replace")` gives them.
pub fn utf16le(data: &[u8]) -> Vec<u8> {
    let units = data.as_chunks::<2>().0.iter().map(|p| u16::from_le_bytes(*p));
    let mut s: String = char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect();
    if data.len() % 2 == 1 {
        s.push('\u{FFFD}');
    }
    s.into_bytes()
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
}
