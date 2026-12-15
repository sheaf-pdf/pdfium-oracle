//! The case kinds: one registry of each kind's name, its input files, the
//! form of its answer, and how it's asked, as pdfium.py's `answer` asked
//! it. `kinds` lists it; `run`, `check`, `record` and `ask` answer by it.

use std::collections::BTreeMap;
use std::ffi::{c_int, c_ulong};

use anyhow::{Result, anyhow, bail};

use crate::fmt::{esc, num, py_float, py_int, py_splitlines};
use crate::forms;
use crate::pdf::{Page, contents_pdf, fonts, pdf};
use crate::pdfium::Lib;

/// A case's files, by extension.
pub type Files = BTreeMap<String, Vec<u8>>;

/// One input file of a kind.
pub struct Input {
    pub ext: &'static str,
    pub required: bool,
    pub about: &'static str,
}

const fn need(ext: &'static str, about: &'static str) -> Input {
    Input { ext, required: true, about }
}

const fn may(ext: &'static str, about: &'static str) -> Input {
    Input { ext, required: false, about }
}

/// One kind of question.
pub struct Kind {
    pub name: &'static str,
    pub inputs: &'static [Input],
    /// What the answer is, in a line.
    pub answer: &'static str,
    ask: fn(&Lib, &str, &Files) -> Result<String>,
}

const PDF: &[Input] = &[need("pdf", "a complete file")];

/// Every kind, in pdfium.py's order.
pub static KINDS: &[Kind] = &[
    Kind {
        name: "content",
        inputs: &[need("content", "page 0's content stream"), may("res", "its /Resources (default << >>)")],
        answer: "each page object in order: its type, a path's paint, matrix, segments and dash, an image's matrix \
                 and raw data, a text's font, size and text, and each /MCID",
        ask: content,
    },
    Kind {
        name: "contents",
        inputs: &[need("contents", "the page's /Contents as written"), need("objects", "objects 4 on, each `endobj`")],
        answer: "the page objects (as `content`), showing which streams PDFium joined",
        ask: contents,
    },
    Kind {
        name: "number",
        inputs: &[need("word", "one token")],
        answer: "the number PDFium reads, or not-a-number",
        ask: token,
    },
    Kind { name: "hex", inputs: &[need("word", "one token")], answer: "text and the text shown", ask: token },
    Kind { name: "literal", inputs: &[need("word", "one token")], answer: "text and the text shown", ask: token },
    Kind {
        name: "name",
        inputs: &[need("word", "one token")],
        answer: "found or not-found: the font the name finds",
        ask: token,
    },
    Kind {
        name: "mediabox",
        inputs: &[
            need("obj", "page 0's /MediaBox as written"),
            may("objects", "objects after the page's, each `endobj`"),
        ],
        answer: "the page's width and height, or no-page",
        ask: mediabox,
    },
    Kind {
        name: "kids",
        inputs: &[need("obj", "the page tree's /Kids as written"), may("objects", "objects after the page's")],
        answer: "the page's width and height, or no-page",
        ask: kids,
    },
    Kind {
        name: "info",
        inputs: &[
            need("obj", "the trailer's /Info dictionary"),
            need("tag", "the key asked"),
            may("objects", "objects after /Info's"),
        ],
        answer: "text and the entry FPDF_GetMetaText gives, no-text where it gives none (no /Info dictionary), \
                 or no-document",
        ask: info,
    },
    Kind {
        name: "meta",
        inputs: &[need("pdf", "a complete file"), need("tag", "the key asked")],
        answer: "text and the trailer's /Info entry FPDF_GetMetaText gives, no-text where it gives none \
                 (no /Info dictionary), or no-document",
        ask: meta,
    },
    Kind {
        name: "pagemode",
        inputs: PDF,
        answer: "mode and the page mode FPDFDoc_GetPageMode gives (-1 unknown, 0 UseNone to 5 UseAttachments), \
                 or no-document",
        ask: pagemode,
    },
    Kind {
        name: "pages",
        inputs: PDF,
        answer: "the page count, then each page to two past it (or 64): width, height and quarter turns, or null",
        ask: pages,
    },
    Kind {
        name: "avail",
        inputs: &[need("pdf", "a complete file"), may("password", "the password it opens with")],
        answer: "the file fed to FPDFAvail_* from its first 1,024 bytes: linearization, what each stage took, \
                 and each page's availability",
        ask: avail,
    },
    Kind {
        name: "spaces",
        inputs: PDF,
        answer: "each 8x1 unfiltered image's components from its raw length, or no-images",
        ask: spaces,
    },
    Kind {
        name: "fonts",
        inputs: PDF,
        answer: "each character of the text page: its code point and origin from (0, 100)",
        ask: text_chars,
    },
    Kind {
        name: "fonts-heights",
        inputs: PDF,
        answer: "as fonts, then how far the first's loose box reaches from its origin",
        ask: text_chars,
    },
    Kind {
        name: "fonts-boxes",
        inputs: PDF,
        answer: "as fonts, each with its box and loose box from its origin",
        ask: text_chars,
    },
    Kind {
        name: "fonts-embedded",
        inputs: PDF,
        answer: "as fonts, then whether the first text object's font draws in the embedded program",
        ask: text_chars,
    },
    Kind {
        name: "gfx-geom",
        inputs: PDF,
        answer: "page 0's view size, quarter turns, and FPDF_PageToDevice at four points, or dev unasked for a \
                 size past a C int's pixels",
        ask: gfx_geom,
    },
    Kind {
        name: "gfx",
        inputs: PDF,
        answer: "page 0's leaf objects in page space (forms walked), stroke styles, clips and marks, then each \
                 placed character's origin",
        ask: gfx,
    },
    Kind {
        name: "gfx-text",
        inputs: &[need("pdf", "a complete file"), may("queries", "searches, each `text<TAB>flags` on a line")],
        answer: "the text page's characters in reading order, its rectangles' count, and each search's matches",
        ask: gfx_text,
    },
    Kind {
        name: "annots",
        inputs: PDF,
        answer: "page 0's annotations: subtype, flags, rect, border, strings, quads, lines, vertices, ink, links' \
                 destinations and actions",
        ask: annots,
    },
    Kind {
        name: "forms",
        inputs: PDF,
        answer: "page 0's widgets' field types, flags, names and text values, under a form-fill environment",
        ask: forms_fields,
    },
    Kind {
        name: "forms-kind",
        inputs: PDF,
        answer: "kind N, FPDF_GetFormType's number, or no-document",
        ask: forms_kind,
    },
    Kind {
        name: "forms-ap",
        inputs: PDF,
        answer: "each widget's /AP /N (PDFium's, or the file's own) from the saved file: bbox, matrix, paint, clip \
                 and text, each number the word the file writes",
        ask: forms_ap,
    },
    Kind {
        name: "forms-ap-all",
        inputs: PDF,
        answer: "each widget's /AS and every /N, /D and /R appearance from the saved file, item by item, each \
                 number the word the file writes and each cm kept",
        ask: forms_ap_all,
    },
    Kind {
        name: "forms-press",
        inputs: &[need("pdf", "a complete file"), need("press", "page 0's annotation indices to press, in turn")],
        answer: "each widget's /AS and each field's /V in the file saved after the presses",
        ask: forms_press,
    },
    Kind {
        name: "annots-flatten-display",
        inputs: PDF,
        answer: "FPDFPage_Flatten(FLAT_NORMALDISPLAY)'s status, the annotations left, and each path in page space, \
                 or no-page where it doesn't load again",
        ask: flatten,
    },
    Kind {
        name: "annots-flatten-print",
        inputs: PDF,
        answer: "as annots-flatten-display, with FLAT_PRINT",
        ask: flatten,
    },
    Kind {
        name: "outlines",
        inputs: PDF,
        answer: "each bookmark, depth first: depth, title, count, style, color, destination page and action",
        ask: outlines,
    },
    Kind {
        name: "labels",
        inputs: PDF,
        answer: "the page count, then each page's FPDF_GetPageLabel to one past it (or 64)",
        ask: labels,
    },
    Kind {
        name: "attachments",
        inputs: PDF,
        answer: "each embedded file's name, description, subtype, relationship and data",
        ask: attachments,
    },
    Kind {
        name: "viewer",
        inputs: PDF,
        answer: "FPDF_VIEWERREF_*'s scaling, copies, duplex, print range and names, and the catalog's language",
        ask: viewer,
    },
    Kind {
        name: "fax",
        inputs: &[
            need("dict", "the image's entries: /Width, /Height, [/Decode], [/DecodeParms]"),
            need("fax", "its /CCITTFaxDecode data"),
        ],
        answer: "xobject: the decoded bitmap; drawn: the page drawn; inline: where an inline image ends, its \
                 bitmap, and the paths after it",
        ask: fax,
    },
];

/// The kind named `name`.
pub fn find(name: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.name == name)
}

/// What PDFium answers for one case, as one line.
pub fn answer(lib: &Lib, kind: &str, files: &Files) -> Result<String> {
    let Some(k) = find(kind) else { bail!("unknown kind {kind:?}") };
    for input in k.inputs.iter().filter(|i| i.required) {
        if !files.contains_key(input.ext) {
            bail!("a {kind} case has no .{} file", input.ext);
        }
    }
    (k.ask)(lib, kind, files)
}

fn file<'a>(files: &'a Files, ext: &str) -> Result<&'a [u8]> {
    files.get(ext).map(Vec::as_slice).ok_or_else(|| anyhow!("no .{ext} file"))
}

fn opt<'a>(files: &'a Files, ext: &str) -> Option<&'a [u8]> {
    files.get(ext).map(Vec::as_slice)
}

fn content_answer(objects: Option<Vec<String>>) -> String {
    match objects {
        None => "no-page".into(),
        Some(v) if v.is_empty() => "none".into(),
        Some(v) => v.join(" ; "),
    }
}

fn size_answer(size: Option<(f32, f32)>) -> String {
    match size {
        None => "no-page".into(),
        Some((w, h)) => format!("{} {}", num(w as f64), num(h as f64)),
    }
}

/// `"no-document"` where the file doesn't load, else the items joined, or
/// `none` for no items.
fn document_answer(items: Option<Vec<String>>) -> String {
    match items {
        None => "no-document".into(),
        Some(v) if v.is_empty() => "none".into(),
        Some(v) => v.join(" ; "),
    }
}

fn content(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    let made = pdf(&Page {
        content: Some(file(files, "content")?),
        resources: opt(files, "res").unwrap_or(b"<< >>"),
        ..Page::default()
    })?;
    Ok(content_answer(lib.objects(&made)))
}

fn contents(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    Ok(content_answer(lib.objects(&contents_pdf(file(files, "contents")?, file(files, "objects")?)?)))
}

/// A single token placed into an operator's operands.
fn token(lib: &Lib, kind: &str, files: &Files) -> Result<String> {
    let word = file(files, "word")?;
    let content = match kind {
        // The word as `re`'s second: its first point (1, the word), where
        // PDFium reads four numbers; where it reads the word as a keyword,
        // which drops the 1, (0, 0).
        "number" => [b"1 ".as_slice(), word, b" 10 10 re f"].concat(),
        "name" => [b"BT ".as_slice(), word, b" 10 Tf 0 0 Td (ab) Tj ET"].concat(),
        _ => [b"BT /F0 10 Tf 0 0 Td ".as_slice(), word, b" Tj ET"].concat(),
    };
    let resources = fonts();
    let objects = lib.objects(&pdf(&Page { content: Some(&content), resources: &resources, ..Page::default() })?);
    let Some(first) = objects.as_ref().and_then(|o| o.first()) else {
        return Ok(content_answer(objects));
    };
    let words: Vec<&str> = first.split_whitespace().collect();
    let after = |w: &str, k: usize| -> Result<&str> {
        let at = words.iter().position(|x| *x == w).ok_or_else(|| anyhow!("{w:?} is not in list"))?;
        words.get(at + k).copied().ok_or_else(|| anyhow!("list index out of range"))
    };
    Ok(match kind {
        "number" => {
            let (x, y) = (after("m", 1)?, after("m", 2)?);
            let x = py_float(x).ok_or_else(|| anyhow!("could not convert string to float: {x:?}"))?;
            if x == 1.0 { y.to_string() } else { "not-a-number".into() }
        }
        // F0 is Courier; a name it can't find, PDFium's stock font.
        "name" => if after("font", 1)? == "Courier" { "found" } else { "not-found" }.into(),
        _ => format!("text {}", after("size", 3)?),
    })
}

fn mediabox(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    let made = pdf(&Page { mediabox: file(files, "obj")?, objects: opt(files, "objects"), ..Page::default() })?;
    Ok(size_answer(lib.size(&made)))
}

fn kids(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    let made = pdf(&Page {
        mediabox: b"[0 0 50 60]",
        kids: file(files, "obj")?,
        objects: opt(files, "objects"),
        ..Page::default()
    })?;
    Ok(size_answer(lib.size(&made)))
}

fn info(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    let made = pdf(&Page { info: Some(file(files, "obj")?), objects: opt(files, "objects"), ..Page::default() })?;
    Ok(meta_answer(lib.meta(&made, file(files, "tag")?)))
}

/// `info`'s question of a whole file: the file as given, not one made.
fn meta(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    Ok(meta_answer(lib.meta(file(files, "pdf")?, file(files, "tag")?)))
}

/// `info`'s and `meta`'s words for what `FPDF_GetMetaText` gave.
fn meta_answer(text: Option<Option<Vec<u8>>>) -> String {
    match text {
        None => "no-document".into(),
        Some(None) => "no-text".into(),
        Some(Some(text)) => format!("text {}", esc(&text)),
    }
}

fn pagemode(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    Ok(match lib.page_mode(file(files, "pdf")?) {
        None => "no-document".into(),
        Some(mode) => format!("mode {mode}"),
    })
}

fn pages(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    Ok(match lib.pages(file(files, "pdf")?) {
        None => "no-document".into(),
        Some((count, each)) => {
            let each: Vec<String> = each
                .iter()
                .map(|p| match p {
                    None => "null".into(),
                    Some((w, h, r)) => format!("{} {} {r}", num(*w as f64), num(*h as f64)),
                })
                .collect();
            format!("count {count} : {}", each.join(" ; "))
        }
    })
}

fn avail(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    Ok(lib.avail(file(files, "pdf")?, opt(files, "password"))?.join(" "))
}

/// Each image's components, as 8 samples of 8 bits each took: `none` for
/// the 1 byte of an image with no color space.
fn spaces(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    Ok(match lib.image_sizes(file(files, "pdf")?) {
        None => "no-page".into(),
        Some(sizes) if sizes.is_empty() => "no-images".into(),
        Some(sizes) => sizes
            .iter()
            .map(|n| match n {
                1 => "none".into(),
                n if n % 8 == 0 => (n / 8).to_string(),
                n => format!("raw:{n}"),
            })
            .collect::<Vec<String>>()
            .join(" "),
    })
}

fn text_chars(lib: &Lib, kind: &str, files: &Files) -> Result<String> {
    Ok(content_answer(lib.text_chars(
        file(files, "pdf")?,
        kind == "fonts-heights",
        kind == "fonts-boxes",
        kind == "fonts-embedded",
    )))
}

fn gfx_geom(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    Ok(lib.gfx_geom(file(files, "pdf")?).unwrap_or_else(|| "no-page".into()))
}

fn gfx(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    Ok(content_answer(lib.gfx(file(files, "pdf")?)?))
}

/// A `.queries` file's searches, each `text<TAB>flags` on a line, the flags
/// the unsigned long FPDFText_FindStart takes: flags past one, or below 0,
/// are refused, never searched with their low 64 bits as ctypes passed
/// them.
fn queries(text: &[u8]) -> Result<Vec<(String, c_ulong)>> {
    let mut queries = Vec::new();
    let text = std::str::from_utf8(text).map_err(|_| anyhow!("a .queries file that isn't UTF-8"))?;
    for line in py_splitlines(text) {
        if line.is_empty() {
            continue;
        }
        let [query, flags] = line.split('\t').collect::<Vec<_>>()[..] else {
            bail!("a .queries line that isn't `text<TAB>flags`: {line:?}");
        };
        let flags = py_int(flags).ok_or_else(|| anyhow!("invalid literal for int(): {flags:?}"))?;
        let flags = c_ulong::try_from(flags).map_err(|_| {
            anyhow!("gfx-text: the flags {flags} aren't an unsigned long, which FPDFText_FindStart takes")
        })?;
        queries.push((query.to_string(), flags));
    }
    Ok(queries)
}

fn gfx_text(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    let queries = match opt(files, "queries") {
        Some(text) if !text.is_empty() => queries(text)?,
        _ => Vec::new(),
    };
    Ok(content_answer(lib.gfx_text(file(files, "pdf")?, &queries)?))
}

fn annots(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    Ok(content_answer(lib.annots(file(files, "pdf")?)))
}

fn forms_fields(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    Ok(content_answer(lib.forms(file(files, "pdf")?)))
}

fn forms_kind(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    Ok(match lib.forms_kind(file(files, "pdf")?) {
        None => "no-document".into(),
        Some(k) => format!("kind {k}"),
    })
}

fn forms_ap(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    let saved = lib.form_saved(file(files, "pdf")?, None).map_err(|e| anyhow!("forms-ap: {e}"))?;
    Ok(content_answer(saved.as_ref().map(forms::forms_ap).transpose()?))
}

fn forms_ap_all(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    let saved = lib.form_saved(file(files, "pdf")?, None).map_err(|e| anyhow!("forms-ap-all: {e}"))?;
    Ok(content_answer(saved.as_ref().map(forms::forms_ap_all).transpose()?))
}

/// A `.press` file's annotation indices, `[int(w) for w in press.split()]`
/// (bytes split on ASCII whitespace), each the C int FPDFPage_GetAnnot
/// takes: an index past one is refused, never pressed at its low 32 bits
/// as ctypes passed it.
fn presses(press: &[u8]) -> Result<Vec<c_int>> {
    press
        .split(|b| b" \t\n\r\x0b\x0c".contains(b))
        .filter(|w| !w.is_empty())
        .map(|w| {
            let text = String::from_utf8_lossy(w);
            let index = py_int(&text).ok_or_else(|| anyhow!("invalid literal for int(): {text:?}"))?;
            c_int::try_from(index)
                .map_err(|_| anyhow!("forms-press: the index {index} is past a C int, which FPDFPage_GetAnnot takes"))
        })
        .collect()
}

fn forms_press(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    let presses = presses(file(files, "press")?)?;
    let saved = lib
        .form_saved(file(files, "pdf")?, Some(&presses))
        .map_err(|e| if e.to_string().starts_with("forms-press") { e } else { anyhow!("forms-press: {e}") })?;
    Ok(content_answer(saved.as_ref().map(|s| forms::forms_press(s, &presses)).transpose()?))
}

fn flatten(lib: &Lib, kind: &str, files: &Files) -> Result<String> {
    Ok(content_answer(lib.annots_flatten(file(files, "pdf")?, kind == "annots-flatten-print")))
}

fn outlines(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    Ok(document_answer(lib.outlines(file(files, "pdf")?)))
}

fn labels(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    Ok(lib.labels(file(files, "pdf")?).unwrap_or_else(|| "no-document".into()))
}

fn attachments(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    Ok(document_answer(lib.attachments(file(files, "pdf")?)))
}

fn viewer(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    Ok(lib.viewer(file(files, "pdf")?).unwrap_or_else(|| "no-document".into()))
}

fn fax(lib: &Lib, _: &str, files: &Files) -> Result<String> {
    lib.fax(file(files, "dict")?, file(files, "fax")?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A press or a search's flags past the C type PDFium takes it as is
    /// refused, not passed as its low bits.
    #[test]
    fn a_number_past_its_c_type_is_refused() {
        assert_eq!(presses(b" 0 1\n2\t-1 ").unwrap(), [0, 1, 2, -1]);
        assert_eq!(presses(b"2147483647").unwrap(), [c_int::MAX]);
        for press in [b"4294967297".as_slice(), b"2147483648", b"-2147483649", b"99999999999999999999999"] {
            let e = presses(press).unwrap_err().to_string();
            assert!(e.contains("past a C int"), "{e}");
        }
        assert!(presses(b"x").unwrap_err().to_string().contains("invalid literal"));
        assert_eq!(queries(b"a\t0\nb\t18446744073709551615\n").unwrap(), [("a".into(), 0), ("b".into(), c_ulong::MAX)]);
        for flags in ["18446744073709551616", "18446744073709551617", "-1"] {
            let e = queries(format!("a\t{flags}").as_bytes()).unwrap_err().to_string();
            assert!(e.contains("aren't an unsigned long"), "{e}");
        }
    }

    #[test]
    fn every_kind_once() {
        let mut names: Vec<&str> = KINDS.iter().map(|k| k.name).collect();
        let n = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), n);
        assert_eq!(n, 34);
    }

    /// README.md's table of kinds has a row for each.
    #[test]
    fn the_readme_lists_every_kind() {
        let readme = include_str!("../README.md");
        let firsts: Vec<&str> =
            readme.lines().filter(|l| l.starts_with("| `")).map(|l| l.split(" | ").next().unwrap()).collect();
        for kind in KINDS {
            let name = format!("`{}`", kind.name);
            assert!(firsts.iter().any(|f| f.contains(&name)), "README.md has no row for {name}");
        }
    }
}
