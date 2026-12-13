//! What the form kinds read of the file PDFium saves (`pdfium::Saved`):
//! `forms-ap`, `forms-ap-all` and `forms-press`, as pdfium.py's
//! `forms_ap`, `forms_ap_all` and `forms_press` read it after the save.

use std::collections::HashSet;
use std::ffi::c_int;

use anyhow::{Result, bail};

use crate::ap;
use crate::fmt::{esc, f32, num};
use crate::pdfium::Saved;
use crate::saved::{DEPTH, Objects, Value};

/// pdfium.py's `_form_saved` `get`: references followed until a value; one
/// that goes round is none.
fn get(objects: &Objects, value: Option<&Value>) -> Option<Value> {
    let mut seen = HashSet::new();
    let mut value = value.cloned();
    while let Some(Value::Ref(n, _)) = value {
        if !seen.insert(n) {
            return None;
        }
        value = objects.get(n).map(|o| o.0.clone());
    }
    value
}

/// The one page's `/Annots` as the saved file has them, each followed
/// (`get(entry) or {}`), held to as many as PDFium read.
fn annotations(
    kind: &str,
    objects: &Objects,
    given: usize,
    follow: impl Fn(Option<&Value>) -> Result<Option<Value>>,
) -> Result<Vec<Value>> {
    let pages: Vec<&Value> = objects.values().filter(|v| v.get(b"Type").is_some_and(|t| t.is_bytes(b"Page"))).collect();
    if pages.len() != 1 {
        bail!("{kind}: a case's file has {} pages, not one", pages.len());
    }
    let annots = match follow(pages[0].get(b"Annots"))? {
        Some(Value::Array(a)) => a,
        Some(v) if v.truthy() => bail!("{kind}: a page's /Annots isn't an array"),
        _ => Vec::new(),
    };
    if annots.len() != given {
        bail!("{kind}: {} annotations saved, {given} read", annots.len());
    }
    annots
        .iter()
        .enumerate()
        .map(|(i, entry)| match follow(Some(entry))? {
            Some(v @ Value::Dict(_)) => Ok(v),
            Some(v) if v.truthy() => bail!("{kind}: annotation {i} isn't a dictionary"),
            _ => Ok(Value::Dict(Vec::new())),
        })
        .collect()
}

/// A stream's `/BBox` and `/Matrix` as four and six numbers.
fn numbers(v: Option<Value>, len: usize) -> Option<Vec<f64>> {
    match v {
        Some(Value::Array(a)) if a.len() == len => {
            a.iter().map(|x| if let Value::Num(n, _) = x { Some(*n) } else { None }).collect()
        }
        _ => None,
    }
}

/// A stream's `/BBox` and `/Matrix` as four and six numbers' words, as
/// the file writes them.
fn written(v: Option<Value>, len: usize) -> Option<Vec<String>> {
    match v {
        Some(Value::Array(a)) if a.len() == len => {
            a.iter().map(|x| if let Value::Num(_, word) = x { Some(esc(word)) } else { None }).collect()
        }
        _ => None,
    }
}

fn box_words(bbox: &[f64], matrix: &[f64]) -> Result<String> {
    let mut words = vec!["bbox".to_string()];
    for v in bbox {
        words.push(num(f32(*v)?));
    }
    words.push("matrix".into());
    for v in matrix {
        words.push(num(f32(*v)?));
    }
    Ok(words.join(" "))
}

/// pdfium.py's `forms_ap`: each widget's `/AP /N` as the saved file has
/// it (PDFium's, or the file's own), its `/BBox` and `/Matrix` as the file
/// writes them, and its content read by `ap::record`; `idx N none` where
/// there is none.
pub fn forms_ap(saved: &Saved) -> Result<Vec<String>> {
    let objects = Objects::read(&saved.bytes)?;
    // References followed until a value; one that goes round stops the
    // recording, where pdfium.py's loop would never end.
    let follow = |value: Option<&Value>| -> Result<Option<Value>> {
        let mut value = value.cloned();
        for _ in 0..=objects.values().count() {
            match value {
                Some(Value::Ref(n, _)) => value = objects.get(n).map(|o| o.0.clone()),
                v => return Ok(v),
            }
        }
        bail!("forms-ap: a reference that goes round")
    };
    let annots = annotations("forms-ap", &objects, saved.given.len(), follow)?;
    let mut out = Vec::new();
    for (i, annot) in annots.iter().enumerate() {
        let ap = follow(annot.get(b"AP"))?;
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
            bail!("forms-ap: annotation {i}'s saved appearance isn't the one PDFium gave");
        }
        let (Some(bbox), Some(matrix)) =
            (written(follow(dictionary.get(b"BBox"))?, 4), written(follow(dictionary.get(b"Matrix"))?, 6))
        else {
            bail!("forms-ap: annotation {i}'s /BBox or /Matrix isn't as PDFium writes them");
        };
        out.push(format!("idx {i} bbox {} matrix {} {}", bbox.join(" "), matrix.join(" "), ap::record(content)?));
    }
    Ok(out)
}

/// A name as PDFium saves it, its `#XX` escapes read.
fn name_text(name: &[u8]) -> Vec<u8> {
    let hex = |b: u8| (b as char).to_digit(16);
    let mut out = Vec::new();
    let mut i = 0;
    while i < name.len() {
        if name[i] == b'#'
            && let (Some(h), Some(l)) = (name.get(i + 1).and_then(|b| hex(*b)), name.get(i + 2).and_then(|b| hex(*b)))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(name[i]);
        i += 1;
    }
    out
}

/// A field's `/V` or a widget's `/AS` as one word: `/` and the name, `(`
/// the string `)`, `none` where there is none, `other` for any other kind
/// of value.
fn value_word(value: Option<&Value>) -> String {
    match value {
        None => "none".into(),
        Some(Value::Name(n)) => format!("/{}", esc(&name_text(n))),
        Some(Value::Str(s)) => format!("({})", esc(s)),
        Some(_) => "other".into(),
    }
}

/// pdfium.py's `forms_ap_all`: every appearance of each of page 0's
/// widgets, read back from the saved file.
pub fn forms_ap_all(saved: &Saved) -> Result<Vec<String>> {
    let objects = Objects::read(&saved.bytes)?;
    let annots = annotations("forms-ap-all", &objects, saved.given.len(), |v| Ok(get(&objects, v)))?;
    // A stream's content and its words, or None where `value` is no
    // reference to a stream.
    let stream = |value: &Value, wheref: &dyn Fn() -> String| -> Result<Option<(Vec<u8>, String)>> {
        let Value::Ref(n, _) = value else { return Ok(None) };
        let Some((dictionary, Some(content))) = objects.get(*n) else { return Ok(None) };
        let bbox = get(&objects, dictionary.get(b"BBox"));
        let matrix = match get(&objects, dictionary.get(b"Matrix")) {
            None => Some(Value::Array(crate::fmt::IDENTITY.iter().map(|v| Value::Num(*v, Vec::new())).collect())),
            m => m,
        };
        let (Some(bbox), Some(matrix)) = (numbers(bbox, 4), numbers(matrix, 6)) else {
            bail!("forms-ap-all: {}'s /BBox or /Matrix isn't four and six numbers", wheref());
        };
        Ok(Some((content.clone(), format!("{} {}", box_words(&bbox, &matrix)?, ap::items(content)?))))
    };
    let mut out = Vec::new();
    for (i, annot) in annots.iter().enumerate() {
        let state = get(&objects, annot.get(b"AS"));
        let mut words = vec![format!("idx {i} as {}", value_word(state.as_ref()))];
        let mut entries = Vec::new();
        let mut normal: Option<Vec<u8>> = None;
        if let Some(ap @ Value::Dict(_)) = get(&objects, annot.get(b"AP")) {
            for key in [b"N".as_slice(), b"D", b"R"] {
                let Some(entry) = ap.get(key) else { continue };
                let key_text = std::str::from_utf8(key).expect("ASCII");
                if let Some((content, words)) = stream(entry, &|| format!("annotation {i}'s {key_text}"))? {
                    entries.push(format!("ap {key_text} {words}"));
                    if key == b"N" {
                        normal = Some(content);
                    }
                    continue;
                }
                let Some(Value::Dict(states)) = get(&objects, Some(entry)) else {
                    entries.push(format!("ap {key_text} none"));
                    continue;
                };
                for (name, value) in &states {
                    let label = format!("{key_text}/{}", esc(&name_text(name)));
                    let made = stream(value, &|| format!("annotation {i}'s {label}"))?;
                    entries.push(format!("ap {label} {}", made.as_ref().map(|m| m.1.as_str()).unwrap_or("none")));
                    if key == b"N"
                        && let Some((content, _)) = made
                        && let Some(Value::Name(state)) = &state
                        && name == state
                    {
                        normal = Some(content);
                    }
                }
            }
        }
        if let (Some(given), Some(normal)) = (&saved.given[i], &normal)
            && normal.iter().all(|&b| b < 0x80)
            && given != normal
        {
            bail!("forms-ap-all: annotation {i}'s saved appearance isn't the one PDFium gave");
        }
        if entries.is_empty() {
            entries.push("ap none".into());
        }
        words.extend(entries);
        out.push(words.join(" "));
    }
    Ok(out)
}

/// pdfium.py's `forms_press` after the save: each widget's `/AS`, then
/// each field's full name from `/Fields` down and its own `/V`.
pub fn forms_press(saved: &Saved, presses: &[c_int]) -> Result<Vec<String>> {
    let objects = Objects::read(&saved.bytes)?;
    let annots = annotations("forms-press", &objects, saved.given.len(), |v| Ok(get(&objects, v)))?;
    if saved.taken.iter().any(|t| !t) {
        let missed: Vec<String> =
            presses.iter().zip(&saved.taken).filter(|(_, t)| !**t).map(|(p, _)| p.to_string()).collect();
        bail!("forms-press: PDFium didn't take the press on {}", missed.join(" "));
    }
    let mut out: Vec<String> = annots
        .iter()
        .enumerate()
        .map(|(i, annot)| format!("idx {i} as {}", value_word(get(&objects, annot.get(b"AS")).as_ref())))
        .collect();
    let catalog: Vec<&Value> =
        objects.values().filter(|v| v.get(b"Type").is_some_and(|t| t.is_bytes(b"Catalog"))).collect();
    let form = if catalog.len() == 1 { get(&objects, catalog[0].get(b"AcroForm")) } else { None };
    if let Some(form @ Value::Dict(_)) = form {
        let mut seen = HashSet::new();
        walk(&objects, form.get(b"Fields"), b"", 0, &mut seen, &mut out)?;
    }
    Ok(out)
}

/// pdfium.py's `forms_press` `walk`: each field under `refs`, its name
/// after `prefix`, each reference walked once, `depth` fields in. Python
/// stopped its recursion at about 1,000 calls: so does this, at DEPTH.
fn walk(
    objects: &Objects,
    refs: Option<&Value>,
    prefix: &[u8],
    depth: usize,
    seen: &mut HashSet<u64>,
    out: &mut Vec<String>,
) -> Result<()> {
    if depth > DEPTH {
        bail!("forms-press: fields nest deeper than {DEPTH} (as pdfium.py's walk, Python's recursion limit)");
    }
    // `for ref in get(refs) or []`: an array's elements; anything else
    // Python iterates gives nothing that is a dictionary, but a number,
    // which it can't iterate.
    let list = match get(objects, refs) {
        Some(Value::Array(a)) => a,
        Some(Value::Num(n, _)) if n != 0.0 => bail!("forms-press: 'float' object is not iterable"),
        _ => return Ok(()),
    };
    for r in &list {
        let Some(node @ Value::Dict(_)) = get(objects, Some(r)) else { continue };
        if let Value::Ref(n, _) = r
            && !seen.insert(*n)
        {
            continue;
        }
        let part = match get(objects, node.get(b"T")) {
            Some(Value::Str(s)) => Some(s),
            _ => None,
        };
        let name = match &part {
            None => prefix.to_vec(),
            Some(part) => {
                let mut name = prefix.to_vec();
                if !prefix.is_empty() {
                    name.push(b'.');
                }
                name.extend_from_slice(part);
                name
            }
        };
        if part.is_some() {
            out.push(format!("field {} v {}", esc(&name), value_word(get(objects, node.get(b"V")).as_ref())));
        }
        walk(objects, node.get(b"Kids"), &name, depth + 1, seen, out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_read_their_escapes() {
        assert_eq!(name_text(b"Off#20On#2"), b"Off On#2");
        assert_eq!(name_text(b"#zz#41"), b"#zzA");
    }

    #[test]
    fn values_as_words() {
        assert_eq!(value_word(None), "none");
        assert_eq!(value_word(Some(&Value::Name(b"Yes#20No".to_vec()))), "/Yes%20No");
        assert_eq!(value_word(Some(&Value::Str(b"a b".to_vec()))), "(a%20b)");
        assert_eq!(value_word(Some(&Value::Num(1.0, b"1".to_vec()))), "other");
    }

    /// Fields `n` deep, each the one before's only kid.
    fn chain(n: usize) -> Objects {
        let mut data = Vec::new();
        for i in 1..=n {
            data.extend_from_slice(format!("{i} 0 obj\n<< /T (f) /Kids [{} 0 R] >>\nendobj\n", i + 1).as_bytes());
        }
        Objects::read(&data).unwrap()
    }

    #[test]
    fn fields_nested_past_the_depth_are_refused() {
        crate::saved::tests::on_the_tools_stack(fields_nested);
    }

    fn fields_nested() {
        let fields = Value::Array(vec![Value::Ref(1, 0)]);
        let mut out = Vec::new();
        walk(&chain(DEPTH), Some(&fields), b"", 0, &mut HashSet::new(), &mut out).unwrap();
        assert_eq!(out.len(), DEPTH);
        let e = walk(&chain(DEPTH + 2), Some(&fields), b"", 0, &mut HashSet::new(), &mut Vec::new()).unwrap_err();
        assert!(e.to_string().contains("nest deeper than 1000"), "{e}");
    }
}
