//! Whether a PDFium build is one the tool can bind: every symbol
//! pdfium-render's `pdfium_8125` bindings take is exported, and every
//! declaration the tool relies on reads as it did at the baseline build.
//!
//! pdfium-render binds a fixed list of symbols, each a hard error if
//! missing (`compat/symbols.txt`, written by `tools/bound_symbols.py`), and
//! calls each with the signature its bindings were generated from. A build
//! whose headers declare one of the functions the tool calls, or a structure
//! or callback it fills or reads, otherwise than the baseline does
//! (`compat/declarations.txt`, from chromium/8152's `include/*.h`) would be
//! called with the wrong ABI, which no flag can make safe: such a build is
//! refused.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result, bail};
use object::{Object, ObjectSymbol};
use sha2::{Digest, Sha256};

/// The symbols pdfium-render's `pdfium_8125` bindings bind.
pub const SYMBOLS: &str = include_str!("../compat/symbols.txt");
/// The declarations the tool relies on, as the baseline build's headers
/// have them, normalised.
pub const DECLARATIONS: &str = include_str!("../compat/declarations.txt");

/// The functions the tool calls through pdfium-render: those
/// `src/pdfium/` names, with pdfium-render's own: FPDF_InitLibrary, which
/// `Pdfium::new` calls, and FPDF_LoadMemDocument64, which it calls for
/// FPDF_LoadMemDocument.
pub const FUNCTIONS: &[&str] = &[
    "FORM_ForceToKillFocus",
    "FORM_OnAfterLoadPage",
    "FORM_OnBeforeClosePage",
    "FORM_OnLButtonDown",
    "FORM_OnLButtonUp",
    "FORM_OnMouseMove",
    "FPDFAction_GetFilePath",
    "FPDFAction_GetType",
    "FPDFAction_GetURIPath",
    "FPDFAnnot_CountAttachmentPoints",
    "FPDFAnnot_GetAP",
    "FPDFAnnot_GetAttachmentPoints",
    "FPDFAnnot_GetBorder",
    "FPDFAnnot_GetFlags",
    "FPDFAnnot_GetFormFieldFlags",
    "FPDFAnnot_GetFormFieldName",
    "FPDFAnnot_GetFormFieldType",
    "FPDFAnnot_GetFormFieldValue",
    "FPDFAnnot_GetInkListCount",
    "FPDFAnnot_GetInkListPath",
    "FPDFAnnot_GetLine",
    "FPDFAnnot_GetLink",
    "FPDFAnnot_GetRect",
    "FPDFAnnot_GetStringValue",
    "FPDFAnnot_GetSubtype",
    "FPDFAnnot_GetVertices",
    "FPDFAnnot_HasAttachmentPoints",
    "FPDFAttachment_GetAFRelationship",
    "FPDFAttachment_GetDescription",
    "FPDFAttachment_GetFile",
    "FPDFAttachment_GetName",
    "FPDFAttachment_GetSubtype",
    "FPDFAvail_Create",
    "FPDFAvail_Destroy",
    "FPDFAvail_GetDocument",
    "FPDFAvail_GetFirstPageNum",
    "FPDFAvail_IsDocAvail",
    "FPDFAvail_IsLinearized",
    "FPDFAvail_IsPageAvail",
    "FPDFBitmap_Create",
    "FPDFBitmap_CreateEx",
    "FPDFBitmap_Destroy",
    "FPDFBitmap_FillRect",
    "FPDFBitmap_GetBuffer",
    "FPDFBitmap_GetFormat",
    "FPDFBitmap_GetHeight",
    "FPDFBitmap_GetStride",
    "FPDFBitmap_GetWidth",
    "FPDFBookmark_GetAction",
    "FPDFBookmark_GetColor",
    "FPDFBookmark_GetCount",
    "FPDFBookmark_GetDest",
    "FPDFBookmark_GetFirstChild",
    "FPDFBookmark_GetNextSibling",
    "FPDFBookmark_GetStyle",
    "FPDFBookmark_GetTitle",
    "FPDFCatalog_GetLanguage",
    "FPDFClipPath_CountPathSegments",
    "FPDFClipPath_CountPaths",
    "FPDFClipPath_GetPathSegment",
    "FPDFDOC_ExitFormFillEnvironment",
    "FPDFDOC_InitFormFillEnvironment",
    "FPDFDest_GetDestPageIndex",
    "FPDFDest_GetLocationInPage",
    "FPDFDest_GetView",
    "FPDFDoc_GetAttachment",
    "FPDFDoc_GetAttachmentCount",
    "FPDFDoc_GetPageMode",
    "FPDFFont_GetBaseFontName",
    "FPDFFont_GetIsEmbedded",
    "FPDFFormObj_CountObjects",
    "FPDFFormObj_GetObject",
    "FPDFImageObj_GetBitmap",
    "FPDFImageObj_GetImageDataRaw",
    "FPDFImageObj_GetImagePixelSize",
    "FPDFLink_GetAction",
    "FPDFLink_GetDest",
    "FPDFPageObjMark_GetName",
    "FPDFPageObjMark_GetParamIntValue",
    "FPDFPageObj_CountMarks",
    "FPDFPageObj_GetClipPath",
    "FPDFPageObj_GetDashArray",
    "FPDFPageObj_GetDashCount",
    "FPDFPageObj_GetDashPhase",
    "FPDFPageObj_GetLineCap",
    "FPDFPageObj_GetLineJoin",
    "FPDFPageObj_GetMark",
    "FPDFPageObj_GetMatrix",
    "FPDFPageObj_GetStrokeWidth",
    "FPDFPageObj_GetType",
    "FPDFPage_CloseAnnot",
    "FPDFPage_CountObjects",
    "FPDFPage_Flatten",
    "FPDFPage_GetAnnot",
    "FPDFPage_GetAnnotCount",
    "FPDFPage_GetObject",
    "FPDFPage_GetRotation",
    "FPDFPathSegment_GetClose",
    "FPDFPathSegment_GetPoint",
    "FPDFPathSegment_GetType",
    "FPDFPath_CountSegments",
    "FPDFPath_GetDrawMode",
    "FPDFPath_GetPathSegment",
    "FPDFTextObj_GetFont",
    "FPDFTextObj_GetFontSize",
    "FPDFTextObj_GetText",
    "FPDFTextObj_GetTextRenderMode",
    "FPDFText_ClosePage",
    "FPDFText_CountChars",
    "FPDFText_CountRects",
    "FPDFText_FindClose",
    "FPDFText_FindNext",
    "FPDFText_FindStart",
    "FPDFText_GetCharBox",
    "FPDFText_GetCharOrigin",
    "FPDFText_GetLooseCharBox",
    "FPDFText_GetSchCount",
    "FPDFText_GetSchResultIndex",
    "FPDFText_GetUnicode",
    "FPDFText_IsGenerated",
    "FPDFText_IsHyphen",
    "FPDFText_LoadPage",
    "FPDF_CloseDocument",
    "FPDF_ClosePage",
    "FPDF_GetFormType",
    "FPDF_GetMetaText",
    "FPDF_GetPageCount",
    "FPDF_GetPageHeightF",
    "FPDF_GetPageLabel",
    "FPDF_GetPageWidthF",
    "FPDF_InitLibrary",
    "FPDF_LoadMemDocument64",
    "FPDF_LoadPage",
    "FPDF_PageToDevice",
    "FPDF_RenderPageBitmap",
    "FPDF_SaveAsCopy",
    "FPDF_VIEWERREF_GetDuplex",
    "FPDF_VIEWERREF_GetName",
    "FPDF_VIEWERREF_GetNumCopies",
    "FPDF_VIEWERREF_GetPrintPageRange",
    "FPDF_VIEWERREF_GetPrintPageRangeCount",
    "FPDF_VIEWERREF_GetPrintPageRangeElement",
    "FPDF_VIEWERREF_GetPrintScaling",
];

/// The types the tool passes, fills or reads: the structures and callbacks
/// it lays out, and the scalars and handles its calls take.
pub const TYPES: &[&str] = &[
    "FPDF_ACTION",
    "FPDF_ANNOTATION",
    "FPDF_ANNOTATION_SUBTYPE",
    "FPDF_ANNOT_APPEARANCEMODE",
    "FPDF_ATTACHMENT",
    "FPDF_AVAIL",
    "FPDF_BITMAP",
    "FPDF_BOOKMARK",
    "FPDF_BOOL",
    "FPDF_BYTESTRING",
    "FPDF_CLIPPATH",
    "FPDF_DEST",
    "FPDF_DOCUMENT",
    "FPDF_DUPLEXTYPE",
    "FPDF_DWORD",
    "FPDF_FILEACCESS",
    "FPDF_FILEWRITE",
    "FPDF_FONT",
    "FPDF_FORMFILLINFO",
    "FPDF_FORMHANDLE",
    "FPDF_LINK",
    "FPDF_PAGE",
    "FPDF_PAGEOBJECT",
    "FPDF_PAGEOBJECTMARK",
    "FPDF_PAGERANGE",
    "FPDF_PATHSEGMENT",
    "FPDF_SCHHANDLE",
    "FPDF_STRING",
    "FPDF_TEXTPAGE",
    "FPDF_TEXT_RENDERMODE",
    "FPDF_WCHAR",
    "FPDF_WIDESTRING",
    "FS_FLOAT",
    "FS_MATRIX",
    "FS_POINTF",
    "FS_QUADPOINTSF",
    "FS_RECTF",
    "FX_DOWNLOADHINTS",
    "FX_FILEAVAIL",
    "IPDF_JSPLATFORM",
    "TimerCallback",
];

/// The `#define`s the tool relies on: the calling-convention and export
/// macros every declaration is made with, and each constant whose number
/// the tool passes, compares an answer with, or names (an object's type, a
/// segment's). A number an answer merely writes is held by the record.
pub const DEFINES: &[&str] = &[
    "FLAT_NORMALDISPLAY",
    "FLAT_PRINT",
    "FPDFBitmap_BGR",
    "FPDFBitmap_BGRA",
    "FPDFBitmap_BGRx",
    "FPDFBitmap_Gray",
    "FPDF_ANNOT_APPEARANCEMODE_NORMAL",
    "FPDF_CALLCONV",
    "FPDF_EXPORT",
    "FPDF_FORMFIELD_TEXTFIELD",
    "FPDF_PAGEOBJ_FORM",
    "FPDF_PAGEOBJ_IMAGE",
    "FPDF_PAGEOBJ_PATH",
    "FPDF_PAGEOBJ_SHADING",
    "FPDF_PAGEOBJ_TEXT",
    "FPDF_RENDER_NO_SMOOTHIMAGE",
    "FPDF_RENDER_NO_SMOOTHPATH",
    "FPDF_REVERSE_BYTE_ORDER",
    "FPDF_SEGMENT_BEZIERTO",
    "FPDF_SEGMENT_LINETO",
    "FPDF_SEGMENT_MOVETO",
    "PDFACTION_LAUNCH",
    "PDFACTION_REMOTEGOTO",
    "PDFACTION_URI",
    "PDFDEST_VIEW_FITB",
    "PDFDEST_VIEW_FITBH",
    "PDFDEST_VIEW_FITBV",
    "PDFDEST_VIEW_FITH",
    "PDFDEST_VIEW_FITR",
    "PDFDEST_VIEW_FITV",
    "PDFDEST_VIEW_XYZ",
    "PDF_DATA_AVAIL",
    "PDF_DATA_ERROR",
    "PDF_DATA_NOTAVAIL",
];

/// What the check found: what's missing or changed, each a line; nothing
/// where the build passes.
#[derive(Debug, Default)]
pub struct Report {
    pub symbols: usize,
    pub declarations: usize,
    pub wrong: Vec<String>,
}

impl Report {
    pub fn passed(&self) -> bool {
        self.wrong.is_empty()
    }
}

/// The SHA-256 of what the check holds a build to, so that a result kept
/// for one tool is checked again by a tool with another baseline.
pub fn baseline_id() -> String {
    let mut h = Sha256::new();
    h.update(SYMBOLS.as_bytes());
    h.update([0]);
    h.update(DECLARATIONS.as_bytes());
    hex(&h.finalize())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|l| !l.is_empty() && !l.starts_with('#'))
}

/// A library's exported dynamic symbols, from its bytes.
fn exports(shown: &str, data: &[u8]) -> Result<BTreeSet<String>> {
    let file = object::File::parse(data).with_context(|| format!("{shown} isn't an object file"))?;
    let mut out = BTreeSet::new();
    for symbol in file.dynamic_symbols() {
        if symbol.is_definition()
            && symbol.is_global()
            && let Ok(name) = symbol.name()
        {
            out.insert(name.to_string());
        }
    }
    Ok(out)
}

/// The check: `lib`'s exports against the symbols bound, and, where
/// `include` is given, its headers against the baseline's declarations.
pub fn check(lib: &Path, include: Option<&Path>) -> Result<Report> {
    let data = std::fs::read(lib).with_context(|| format!("reading {}", lib.display()))?;
    check_bytes(&lib.display().to_string(), &data, include)
}

/// The check of a library's bytes (`shown`, as a message names it).
pub fn check_bytes(shown: &str, data: &[u8], include: Option<&Path>) -> Result<Report> {
    let mut report = Report::default();
    let exported = exports(shown, data)?;
    for name in lines(SYMBOLS) {
        report.symbols += 1;
        if !exported.contains(name) {
            report.wrong.push(format!("{name}: not exported, where pdfium-render binds it"));
        }
    }
    if let Some(include) = include {
        let found = declarations(include)?;
        for line in lines(DECLARATIONS) {
            let Some((name, baseline)) = line.split_once('\t') else { bail!("compat/declarations.txt: {line:?}") };
            report.declarations += 1;
            match found.get(name) {
                None => report.wrong.push(format!("{name}: not declared")),
                Some(now) if now != baseline => {
                    report.wrong.push(format!("{name}: declared otherwise\n  baseline: {baseline}\n  now:      {now}"))
                }
                Some(_) => {}
            }
        }
    }
    Ok(report)
}

/// The baseline's lines for the headers in `include`: each name the tool
/// relies on and its declaration there, normalised.
pub fn baseline(include: &Path) -> Result<String> {
    let found = declarations(include)?;
    let mut out = String::from(
        "# The PDFium declarations pdfium-oracle relies on, as chromium/8152's include/*.h has them, comments\n\
         # dropped and spacing normalised (`pdfium-oracle compat --baseline INCLUDE`): name<TAB>declaration.\n",
    );
    let names: BTreeSet<&str> = FUNCTIONS.iter().chain(TYPES).chain(DEFINES).copied().collect();
    for name in names {
        let Some(declaration) = found.get(name) else { bail!("{name}: not declared in {}", include.display()) };
        out += &format!("{name}\t{declaration}\n");
    }
    Ok(out)
}

/// Every keyed declaration in a folder's `*.h` files: functions by name,
/// typedefs by each name they declare, `#define`s by name. A name declared
/// twice (under `#if` and `#else`, say) keeps each, joined by ` | `.
pub fn declarations(include: &Path) -> Result<BTreeMap<String, String>> {
    let mut files: Vec<_> = std::fs::read_dir(include)
        .with_context(|| format!("reading {}", include.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "h") && p.is_file())
        .collect();
    files.sort();
    if files.is_empty() {
        bail!("{}: no headers", include.display());
    }
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for file in files {
        let text = std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
        for (name, declaration) in keyed(&String::from_utf8_lossy(&text)) {
            out.entry(name).and_modify(|d| *d = format!("{d} | {declaration}")).or_insert(declaration);
        }
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Word(String),
    Punct(char),
    Directive(String),
}

impl Token {
    fn is(&self, s: &str) -> bool {
        match self {
            Token::Word(w) => w == s,
            Token::Punct(c) => s.len() == 1 && s.starts_with(*c),
            Token::Directive(_) => false,
        }
    }

    fn ident(&self) -> Option<&str> {
        match self {
            Token::Word(w) if w.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') => Some(w),
            _ => None,
        }
    }
}

/// C source with its comments taken out, a comment in a string kept.
fn strip_comments(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => {
                let quote = b[i];
                out.push(b[i]);
                i += 1;
                while i < b.len() && b[i] != quote && b[i] != b'\n' {
                    if b[i] == b'\\' && i + 1 < b.len() {
                        out.push(b[i]);
                        i += 1;
                    }
                    out.push(b[i]);
                    i += 1;
                }
                if i < b.len() && b[i] == quote {
                    out.push(b[i]);
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i < b.len() && !(b[i] == b'*' && b.get(i + 1) == Some(&b'/')) {
                    // A newline in the comment kept, so a directive ends where it did.
                    if b[i] == b'\n' {
                        out.push(b'\n');
                    }
                    i += 1;
                }
                i += 2;
                out.push(b' ');
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A directive or a run of C as tokens, words and punctuation; whitespace
/// only separates them.
fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut logical = String::new();
    for line in text.lines() {
        // A directive's continued lines joined.
        if let Some(head) = logical.strip_suffix('\\') {
            logical = format!("{head} {line}");
        } else {
            flush(&logical, &mut out);
            logical = line.to_string();
        }
    }
    flush(&logical, &mut out);
    out
}

fn flush(line: &str, out: &mut Vec<Token>) {
    let trimmed = line.trim();
    if trimmed.starts_with('#') {
        out.push(Token::Directive(trimmed.split_whitespace().collect::<Vec<_>>().join(" ")));
        return;
    }
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_alphanumeric() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '.') {
                i += 1;
            }
            out.push(Token::Word(chars[start..i].iter().collect()));
        } else if c == '"' || c == '\'' {
            let start = i;
            i += 1;
            while i < chars.len() && chars[i] != c {
                if chars[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i = (i + 1).min(chars.len());
            out.push(Token::Word(chars[start..i].iter().collect()));
        } else {
            out.push(Token::Punct(c));
            i += 1;
        }
    }
}

/// Tokens written as one line: a space between two words alone.
fn written(tokens: &[Token]) -> String {
    let mut out = String::new();
    let mut last_word = false;
    for t in tokens {
        match t {
            Token::Word(w) => {
                if last_word {
                    out.push(' ');
                }
                out += w;
                last_word = true;
            }
            Token::Punct(c) => {
                out.push(*c);
                last_word = false;
            }
            Token::Directive(d) => {
                if !out.is_empty() {
                    out.push(' ');
                }
                out += d;
                out.push(' ');
                last_word = false;
            }
        }
    }
    out.trim_end().to_string()
}

/// A header's declarations by the names they declare.
fn keyed(text: &str) -> Vec<(String, String)> {
    let tokens = tokens(&strip_comments(text));
    let mut out = Vec::new();
    let mut statement: Vec<Token> = Vec::new();
    let mut depth = 0usize;
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        i += 1;
        if statement.is_empty() && depth == 0 {
            match t {
                Token::Directive(d) => {
                    let mut words = d.trim_start_matches('#').split_whitespace();
                    if words.next() == Some("define")
                        && let Some(name) = words.next()
                    {
                        let name = name.split('(').next().unwrap_or(name);
                        out.push((name.to_string(), d.clone()));
                    }
                    continue;
                }
                // `extern "C" {` and the `}` that closes it.
                Token::Word(w) if w == "extern" && tokens.get(i).is_some_and(|t| t.is("\"C\"")) => {
                    if tokens.get(i + 1).is_some_and(|t| t.is("{")) {
                        i += 2;
                        continue;
                    }
                }
                Token::Punct('}') => continue,
                _ => {}
            }
        }
        match t {
            Token::Punct('{') => depth += 1,
            Token::Punct('}') => depth = depth.saturating_sub(1),
            _ => {}
        }
        statement.push(t.clone());
        if depth == 0 && t.is(";") {
            for name in names(&statement) {
                out.push((name, written(&statement)));
            }
            statement.clear();
        }
    }
    out
}

/// The names a statement declares: a function's, or each a typedef gives.
fn names(statement: &[Token]) -> Vec<String> {
    let first = statement.iter().find(|t| !matches!(t, Token::Directive(_)));
    if first.is_some_and(|t| t.is("typedef")) {
        // A pointer to a function: `(*NAME)` or `(CALLCONV *NAME)` at the top.
        let mut depth = 0;
        for (k, t) in statement.iter().enumerate() {
            match t {
                Token::Punct('{') => depth += 1,
                Token::Punct('}') => depth -= 1,
                Token::Punct('(') if depth == 0 => {
                    let rest: Vec<&Token> = statement[k + 1..].iter().take(3).collect();
                    let at = if rest.first().is_some_and(|t| t.is("*")) {
                        1
                    } else if rest.get(1).is_some_and(|t| t.is("*")) {
                        2
                    } else {
                        continue;
                    };
                    if let Some(name) = rest.get(at).and_then(|t| t.ident()) {
                        return vec![name.to_string()];
                    }
                }
                _ => {}
            }
        }
        // Else each name after the body's `}`, or the last name.
        let after = statement.iter().rposition(|t| t.is("}")).map_or(statement.len() - 1, |k| k + 1);
        let tail = &statement[after.min(statement.len())..];
        let names: Vec<String> = if statement.iter().any(|t| t.is("}")) {
            tail.iter().filter_map(|t| t.ident()).map(String::from).collect()
        } else {
            statement.iter().rev().find_map(|t| t.ident()).map(String::from).into_iter().collect()
        };
        return names;
    }
    if let Some(k) = statement.iter().position(|t| t.is("FPDF_CALLCONV"))
        && let Some(name) = statement.get(k + 1).and_then(|t| t.ident())
    {
        return vec![name.to_string()];
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = r#"
// Copyright
#ifndef X_H_
#define X_H_
#define FPDF_THING 0x10  // a thing.
#ifdef __cplusplus
extern "C" {
#endif
typedef struct _S_ {
  /* the first */ int a;
  FPDF_BOOL (*Call)(struct _S_* pThis,
                    size_t n);
} * LPS, S;
typedef struct fpdf_doc_t__* FPDF_DOC;
typedef void (*TimerCallback)(int idEvent);
FPDF_EXPORT int FPDF_CALLCONV
FPDF_Thing(FPDF_DOC doc,   // a doc
           int n);
#ifdef __cplusplus
}
#endif
"#;

    #[test]
    fn declarations_are_keyed_and_normalised() {
        let found: BTreeMap<String, String> = keyed(HEADER).into_iter().collect();
        assert_eq!(found["FPDF_THING"], "#define FPDF_THING 0x10");
        assert_eq!(found["S"], "typedef struct _S_{int a;FPDF_BOOL(*Call)(struct _S_*pThis,size_t n);}*LPS,S;");
        assert_eq!(found["LPS"], found["S"]);
        assert_eq!(found["FPDF_DOC"], "typedef struct fpdf_doc_t__*FPDF_DOC;");
        assert_eq!(found["TimerCallback"], "typedef void(*TimerCallback)(int idEvent);");
        assert_eq!(found["FPDF_Thing"], "FPDF_EXPORT int FPDF_CALLCONV FPDF_Thing(FPDF_DOC doc,int n);");
        assert!(!found.contains_key("X_H_") || found["X_H_"] == "#define X_H_");
    }

    #[test]
    fn spacing_and_comments_change_nothing() {
        let other = HEADER.replace("int n);", "int   n /* count */ );").replace("  /* the first */ int a;", "int a;");
        assert_eq!(keyed(HEADER), keyed(&other));
        let changed = HEADER.replace("int n);", "long n);");
        assert_ne!(keyed(HEADER), keyed(&changed));
    }

    /// The functions named here are those `src/pdfium/` calls, and each is
    /// a symbol pdfium-render binds.
    #[test]
    fn the_functions_are_those_called() {
        let sources = [
            include_str!("pdfium/mod.rs"),
            include_str!("pdfium/form.rs"),
            include_str!("pdfium/avail.rs"),
            include_str!("pdfium/fax.rs"),
        ];
        // Those called through pdfium-render's bindings, and those resolved
        // by name (`Raw`).
        let call = regex::Regex::new(r#"\bb\.((?:FPDF|FORM)\w*)\(|b"((?:FPDF|FORM)\w*)\\0""#).unwrap();
        let mut called: BTreeSet<String> = sources
            .iter()
            .flat_map(|s| {
                call.captures_iter(s).map(|c| c.get(1).or(c.get(2)).unwrap().as_str().to_string()).collect::<Vec<_>>()
            })
            .collect();
        called.remove("FPDF_LoadMemDocument");
        called.insert("FPDF_LoadMemDocument64".into());
        called.insert("FPDF_InitLibrary".into());
        let listed: BTreeSet<String> = FUNCTIONS.iter().map(|s| s.to_string()).collect();
        assert_eq!(called, listed);
        let bound: BTreeSet<&str> = lines(SYMBOLS).collect();
        for f in FUNCTIONS {
            assert!(bound.contains(f), "{f} isn't bound");
        }
        let mut sorted = FUNCTIONS.to_vec();
        sorted.sort_unstable();
        assert_eq!(sorted, FUNCTIONS);
    }

    /// The baseline names each function, type and constant once.
    #[test]
    fn the_baseline_names_what_the_tool_relies_on() {
        let named: BTreeSet<&str> = lines(DECLARATIONS).map(|l| l.split('\t').next().unwrap()).collect();
        let wanted: BTreeSet<&str> = FUNCTIONS.iter().chain(TYPES).chain(DEFINES).copied().collect();
        assert_eq!(named, wanted);
    }
}
