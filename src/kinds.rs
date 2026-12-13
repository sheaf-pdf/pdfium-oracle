//! What PDFium answers for one case, as one line, by its kind, as
//! pdfium.py's `answer` asks it.

use std::collections::HashMap;

use anyhow::{Result, anyhow, bail};

use crate::ap;
use crate::fmt::{f32, num};
use crate::pdf::{fonts, pdf};
use crate::pdfium::Lib;
use crate::saved::{Objects, Value};

/// The kinds this tool asks; a case of any other is left out.
pub const KINDS: &[&str] =
    &["number", "hex", "literal", "name", "fonts", "fonts-heights", "fonts-boxes", "fonts-embedded", "forms-ap"];

fn content_answer(objects: Option<Vec<String>>) -> String {
    match objects {
        None => "no-page".into(),
        Some(v) if v.is_empty() => "none".into(),
        Some(v) => v.join(" ; "),
    }
}

fn file<'a>(files: &'a HashMap<String, Vec<u8>>, ext: &str) -> Result<&'a [u8]> {
    files.get(ext).map(Vec::as_slice).ok_or_else(|| anyhow!("no .{ext} file"))
}

pub fn answer(lib: &Lib, kind: &str, files: &HashMap<String, Vec<u8>>) -> Result<String> {
    match kind {
        "number" | "hex" | "literal" | "name" => token(lib, kind, file(files, "word")?),
        "fonts" | "fonts-heights" | "fonts-boxes" | "fonts-embedded" => Ok(content_answer(lib.text_chars(
            file(files, "pdf")?,
            kind == "fonts-heights",
            kind == "fonts-boxes",
            kind == "fonts-embedded",
        ))),
        "forms-ap" => Ok(content_answer(forms_ap(lib, file(files, "pdf")?)?)),
        _ => bail!("unknown kind {kind:?}"),
    }
}

/// A single token placed into an operator's operands.
fn token(lib: &Lib, kind: &str, word: &[u8]) -> Result<String> {
    let content = match kind {
        // The word as `re`'s second: its first point (1, the word), where
        // PDFium reads four numbers; where it reads the word as a keyword,
        // which drops the 1, (0, 0).
        "number" => [b"1 ".as_slice(), word, b" 10 10 re f"].concat(),
        "name" => [b"BT ".as_slice(), word, b" 10 Tf 0 0 Td (ab) Tj ET"].concat(),
        _ => [b"BT /F0 10 Tf 0 0 Td ".as_slice(), word, b" Tj ET"].concat(),
    };
    let objects = lib.objects(&pdf(Some(&content), &fonts(), b"[0 0 200 200]", None, b"3 0 R"));
    let Some(first) = objects.as_ref().and_then(|o| o.first()) else {
        return Ok(content_answer(objects));
    };
    let words: Vec<&str> = first.split_whitespace().collect();
    let after = |w: &str, k: usize| -> Result<&str> {
        let at = words.iter().position(|x| *x == w).ok_or_else(|| anyhow!("{w:?} is not in list"))?;
        words.get(at + k).copied().ok_or_else(|| anyhow!("too few words after {w:?}"))
    };
    Ok(match kind {
        "number" => {
            let (x, y) = (after("m", 1)?, after("m", 2)?);
            let x: f64 = x.parse().map_err(|_| anyhow!("could not convert string to float: {x:?}"))?;
            if x == 1.0 { y.to_string() } else { "not-a-number".into() }
        }
        // F0 is Courier; a name it can't find, PDFium's stock font.
        "name" => if after("font", 1)? == "Courier" { "found" } else { "not-found" }.into(),
        _ => format!("text {}", after("size", 3)?),
    })
}

/// pdfium.py's `forms_ap`: each widget's `/AP /N` as the saved file has it.
fn forms_ap(lib: &Lib, data: &[u8]) -> Result<Option<Vec<String>>> {
    let Some(saved) = lib.form_saved(data)? else { return Ok(None) };
    let objects = Objects::read(&saved.bytes)?;
    // References followed until a value; one that goes round stops the
    // recording, where pdfium.py's loop would never end.
    let get = |value: Option<&Value>| -> Result<Option<Value>> {
        let mut value = value.cloned();
        for _ in 0..=objects.values().count() {
            match value {
                Some(Value::Ref(n, _)) => value = objects.get(n).map(|o| o.0.clone()),
                v => return Ok(v),
            }
        }
        bail!("a reference that goes round")
    };
    let pages: Vec<&Value> = objects.values().filter(|v| v.get(b"Type").is_some_and(|t| t.is_bytes(b"Page"))).collect();
    if pages.len() != 1 {
        bail!("a case's file has {} pages, not one", pages.len());
    }
    let annots = match get(pages[0].get(b"Annots"))? {
        Some(Value::Array(a)) => a,
        Some(v) if v.truthy() => bail!("a page's /Annots isn't an array"),
        _ => Vec::new(),
    };
    if annots.len() != saved.given.len() {
        bail!("{} annotations saved, {} read", annots.len(), saved.given.len());
    }
    let mut out = Vec::new();
    for (i, entry) in annots.iter().enumerate() {
        let annot = match get(Some(entry))? {
            Some(v @ Value::Dict(_)) => v,
            Some(v) if v.truthy() => bail!("annotation {i} isn't a dictionary"),
            _ => Value::Dict(Vec::new()),
        };
        let ap = get(annot.get(b"AP"))?;
        let n = match &ap {
            Some(d @ Value::Dict(_)) => d.get(b"N"),
            _ => None,
        };
        let stream = match n {
            Some(Value::Ref(number, _)) => objects.get(*number).filter(|o| o.1.is_some()),
            _ => None,
        };
        let Some((dictionary, Some(content))) = stream else {
            out.push(format!("idx {i} none"));
            continue;
        };
        if let Some(given) = &saved.given[i]
            && content.iter().all(|&b| b < 0x80)
            && given != content
        {
            bail!("annotation {i}'s saved appearance isn't the one PDFium gave");
        }
        let numbers = |v: Option<Value>, len: usize| -> Option<Vec<f64>> {
            match v {
                Some(Value::Array(a)) if a.len() == len => {
                    a.iter().map(|x| if let Value::Num(n) = x { Some(*n) } else { None }).collect()
                }
                _ => None,
            }
        };
        let (Some(bbox), Some(matrix)) =
            (numbers(get(dictionary.get(b"BBox"))?, 4), numbers(get(dictionary.get(b"Matrix"))?, 6))
        else {
            bail!("annotation {i}'s /BBox or /Matrix isn't as PDFium writes them");
        };
        let mut words = vec![format!("idx {i} bbox")];
        for v in bbox {
            words.push(num(f32(v)?));
        }
        words.push("matrix".into());
        for v in matrix {
            words.push(num(f32(v)?));
        }
        words.push(ap::record(content)?);
        out.push(words.join(" "));
    }
    Ok(Some(out))
}
