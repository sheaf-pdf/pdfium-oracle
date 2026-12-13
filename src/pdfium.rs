//! Every question asked of PDFium, through pdfium-render's raw bindings, in
//! the order pdfium.py's `Pdfium` asks it. The one module with `unsafe`.
//!
//! Each function takes a file's bytes and gives back plain data (lines of
//! an answer, or the bytes PDFium saved); none hands a PDFium handle out.

use std::ffi::{c_int, c_ulong, c_void};
use std::path::Path;

use anyhow::{Result, anyhow};
use pdfium_render::prelude::*;

use crate::fmt::{esc, num, utf16le};

const TYPE_TEXT: c_int = 1;
const TYPE_PATH: c_int = 2;
const TYPE_IMAGE: c_int = 3;

fn type_name(t: c_int) -> &'static str {
    match t {
        1 => "text",
        2 => "path",
        3 => "image",
        4 => "shading",
        5 => "form",
        _ => "unknown",
    }
}

fn segment_name(t: c_int) -> &'static str {
    match t {
        0 => "l",
        1 => "c",
        2 => "m",
        _ => "?",
    }
}

/// A PDFium library, loaded by its path and initialized
/// (`FPDF_InitLibrary`, as pdfium.py's `Pdfium` does).
pub struct Lib {
    b: &'static dyn PdfiumLibraryBindings,
    _pdfium: Pdfium,
}

/// A document handle that closes itself, and the bytes it reads from,
/// which must outlive it.
struct Doc<'a> {
    b: &'static dyn PdfiumLibraryBindings,
    handle: FPDF_DOCUMENT,
    _data: &'a [u8],
}

impl Drop for Doc<'_> {
    fn drop(&mut self) {
        // SAFETY: the handle came from FPDF_LoadMemDocument64 and is closed once.
        unsafe { self.b.FPDF_CloseDocument(self.handle) }
    }
}

impl Lib {
    pub fn load(path: &Path) -> Result<Lib> {
        let bindings = Pdfium::bind_to_library(path).map_err(|e| anyhow!("binding {}: {e:?}", path.display()))?;
        // Pdfium::new calls FPDF_InitLibrary, as pdfium.py does.
        let pdfium = Pdfium::new(bindings);
        let b = pdfium.bindings();
        Ok(Lib { b, _pdfium: pdfium })
    }

    /// pdfium.py's `_doc`: the bytes loaded from memory, no password.
    /// pdfium-render calls FPDF_LoadMemDocument64 for FPDF_LoadMemDocument,
    /// and passes "" for no password where pdfium.py passes NULL.
    fn doc<'a>(&self, data: &'a [u8]) -> Option<Doc<'a>> {
        // SAFETY: `data` outlives the returned Doc, which closes the handle.
        let handle = unsafe { self.b.FPDF_LoadMemDocument(data, None) };
        (!handle.is_null()).then_some(Doc { b: self.b, handle, _data: data })
    }

    /// pdfium.py's `objects`: the page's objects in order, each one line;
    /// None where the page doesn't load.
    pub fn objects(&self, data: &[u8]) -> Option<Vec<String>> {
        let b = self.b;
        let doc = self.doc(data)?;
        // SAFETY: each handle is used while its document and page are open.
        unsafe {
            let page = b.FPDF_LoadPage(doc.handle, 0);
            if page.is_null() {
                return None;
            }
            let tp = b.FPDFText_LoadPage(page);
            let out =
                (0..b.FPDFPage_CountObjects(page)).map(|i| self.object(b.FPDFPage_GetObject(page, i), tp)).collect();
            b.FPDFText_ClosePage(tp);
            b.FPDF_ClosePage(page);
            Some(out)
        }
    }

    /// pdfium.py's `_object`.
    unsafe fn object(&self, o: FPDF_PAGEOBJECT, tp: FPDF_TEXTPAGE) -> String {
        let b = self.b;
        // SAFETY: the caller's object and text page are live.
        unsafe {
            let t = b.FPDFPageObj_GetType(o);
            let mut m = FS_MATRIX { a: 0.0, b: 0.0, c: 0.0, d: 0.0, e: 0.0, f: 0.0 };
            b.FPDFPageObj_GetMatrix(o, &mut m);
            let mut matrix = vec!["matrix".to_string()];
            matrix.extend([m.a, m.b, m.c, m.d, m.e, m.f].map(|v| num(v as f64)));
            let mut out = vec![type_name(t).to_string()];
            if t == TYPE_PATH {
                let (mut fill, mut stroke): (c_int, FPDF_BOOL) = (0, 0);
                b.FPDFPath_GetDrawMode(o, &mut fill, &mut stroke);
                out.extend(["fill".into(), fill.to_string(), "stroke".into(), ((stroke != 0) as u8).to_string()]);
                out.extend(matrix);
                for i in 0..b.FPDFPath_CountSegments(o) {
                    let s = b.FPDFPath_GetPathSegment(o, i);
                    let (mut x, mut y) = (0f32, 0f32);
                    b.FPDFPathSegment_GetPoint(s, &mut x, &mut y);
                    out.extend([segment_name(b.FPDFPathSegment_GetType(s)).into(), num(x as f64), num(y as f64)]);
                    if b.FPDFPathSegment_GetClose(s) != 0 {
                        out.push("h".into());
                    }
                }
                let n = b.FPDFPageObj_GetDashCount(o);
                if n > 0 {
                    let mut dash = vec![0f32; n as usize];
                    b.FPDFPageObj_GetDashArray(o, dash.as_mut_ptr(), n as _);
                    let mut phase = 0f32;
                    b.FPDFPageObj_GetDashPhase(o, &mut phase);
                    out.push("dash".into());
                    out.extend(dash.iter().map(|v| num(*v as f64)));
                    out.extend(["phase".into(), num(phase as f64)]);
                }
            } else if t == TYPE_IMAGE {
                let n = b.FPDFImageObj_GetImageDataRaw(o, std::ptr::null_mut(), 0);
                let mut raw = vec![0u8; (n as usize).max(1)];
                b.FPDFImageObj_GetImageDataRaw(o, raw.as_mut_ptr() as *mut c_void, n);
                out.extend(matrix);
                out.extend(["raw".into(), esc(&raw[..n as usize])]);
            } else if t == TYPE_TEXT {
                let mut size = 0f32;
                b.FPDFTextObj_GetFontSize(o, &mut size);
                let font = b.FPDFTextObj_GetFont(o);
                let k =
                    if font.is_null() { 0 } else { b.FPDFFont_GetBaseFontName(font, std::ptr::null_mut(), 0) as usize };
                let mut name = vec![0u8; k.max(1)];
                if k != 0 {
                    b.FPDFFont_GetBaseFontName(font, name.as_mut_ptr() as *mut _, k as _);
                }
                // ctypes' `.value`: the bytes up to the first NUL.
                let name = &name[..name.iter().position(|&c| c == 0).unwrap_or(name.len())];
                let n = b.FPDFTextObj_GetText(o, tp, std::ptr::null_mut(), 0) as usize;
                let mut text = vec![0u8; n.max(2)];
                b.FPDFTextObj_GetText(o, tp, text.as_mut_ptr() as *mut FPDF_WCHAR, n as c_ulong);
                let shown = utf16le(&text[..n.saturating_sub(2)]);
                out.extend(["font".into(), esc(name), "size".into(), num(size as f64), "text".into(), esc(&shown)]);
            }
            for k in 0..b.FPDFPageObj_CountMarks(o) {
                let mut v: c_int = 0;
                let ok = b.FPDFPageObjMark_GetParamIntValue(b.FPDFPageObj_GetMark(o, k as c_ulong), "MCID", &mut v);
                out.extend(["mcid".into(), if ok != 0 { v.to_string() } else { "-".into() }]);
            }
            out.join(" ")
        }
    }

    /// pdfium.py's `text_chars`: the page's characters as its text page has
    /// them, with `heights`, `boxes` and `embedded` as it takes them; None
    /// where the page doesn't load.
    pub fn text_chars(&self, data: &[u8], heights: bool, boxes: bool, embedded: bool) -> Option<Vec<String>> {
        let b = self.b;
        let doc = self.doc(data)?;
        // SAFETY: each handle is used while its document and page are open.
        unsafe {
            let page = b.FPDF_LoadPage(doc.handle, 0);
            if page.is_null() {
                return None;
            }
            let tp = b.FPDFText_LoadPage(page);
            let mut out = Vec::new();
            let mut first_y = 0f64;
            for i in 0..b.FPDFText_CountChars(tp) {
                let (mut x, mut y) = (0f64, 0f64);
                b.FPDFText_GetCharOrigin(tp, i, &mut x, &mut y);
                if i == 0 {
                    first_y = y;
                }
                let mut line = format!("{:04x} {} {}", b.FPDFText_GetUnicode(tp, i), num(x), num(y - 100.0));
                if boxes {
                    let (mut left, mut right, mut bottom, mut top) = (0f64, 0f64, 0f64, 0f64);
                    b.FPDFText_GetCharBox(tp, i, &mut left, &mut right, &mut bottom, &mut top);
                    let mut loose = FS_RECTF { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 };
                    b.FPDFText_GetLooseCharBox(tp, i, &mut loose);
                    line += &format!(
                        " box {} {} {} {} loose {} {} {} {}",
                        num(left - x),
                        num(bottom - y),
                        num(right - x),
                        num(top - y),
                        num(loose.left as f64 - x),
                        num(loose.bottom as f64 - y),
                        num(loose.right as f64 - x),
                        num(loose.top as f64 - y)
                    );
                }
                out.push(line);
            }
            if heights && !out.is_empty() {
                let mut r = FS_RECTF { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 };
                b.FPDFText_GetLooseCharBox(tp, 0, &mut r);
                out.push(format!("top {} bottom {}", num(r.top as f64 - first_y), num(r.bottom as f64 - first_y)));
            }
            if embedded && !out.is_empty() {
                // The first text object's font, as pdfium.py's generator asks:
                // each object and its type in turn until a text object.
                let mut font = None;
                for i in 0..b.FPDFPage_CountObjects(page) {
                    let o = b.FPDFPage_GetObject(page, i);
                    if b.FPDFPageObj_GetType(o) == TYPE_TEXT {
                        font = Some(b.FPDFTextObj_GetFont(o));
                        break;
                    }
                }
                let e = match font {
                    Some(f) if !f.is_null() => b.FPDFFont_GetIsEmbedded(f),
                    _ => 0,
                };
                out.push(format!("embedded {e}"));
            }
            b.FPDFText_ClosePage(tp);
            b.FPDF_ClosePage(page);
            Some(out)
        }
    }

    /// pdfium.py's `forms_ap` up to the save: the file loaded under a
    /// form-fill environment (FPDF_FORMFILLINFO at version 2, every callback
    /// null), page 0 loaded into it, each annotation's normal appearance as
    /// FPDFAnnot_GetAP gives it (`_u16`), and the bytes FPDF_SaveAsCopy
    /// writes. None where the file, its page or the environment doesn't load.
    pub fn form_saved(&self, data: &[u8]) -> Result<Option<Saved>> {
        let b = self.b;
        let Some(doc) = self.doc(data) else { return Ok(None) };
        // pdfium.py's buffer: 1,024 bytes, zero but the version. PDFium keeps
        // the pointer until the environment exits.
        let mut info = vec![0u64; 128];
        // SAFETY: the buffer is larger than any FPDF_FORMFILLINFO, outlives
        // the environment, and each handle is used while its owner is open.
        unsafe {
            *(info.as_mut_ptr() as *mut c_int) = 2;
            let form = b.FPDFDOC_InitFormFillEnvironment(doc.handle, info.as_mut_ptr() as *mut FPDF_FORMFILLINFO);
            let page = b.FPDF_LoadPage(doc.handle, 0);
            if page.is_null() || form.is_null() {
                // As pdfium.py: a page loaded where the environment isn't is
                // left open; the document closes.
                if !form.is_null() {
                    b.FPDFDOC_ExitFormFillEnvironment(form);
                }
                return Ok(None);
            }
            b.FORM_OnAfterLoadPage(page, form);
            let mut given = Vec::new();
            for i in 0..b.FPDFPage_GetAnnotCount(page) {
                let a = b.FPDFPage_GetAnnot(page, i);
                if a.is_null() {
                    given.push(None);
                    continue;
                }
                given.push(self.u16_ap(a));
                b.FPDFPage_CloseAnnot(a);
            }
            let mut writer =
                Writer { base: FPDF_FILEWRITE { version: 1, WriteBlock: Some(write_block) }, bytes: Vec::new() };
            let saved = b.FPDF_SaveAsCopy(doc.handle, &mut writer.base, 0);
            b.FORM_OnBeforeClosePage(page, form);
            b.FPDF_ClosePage(page);
            b.FPDFDOC_ExitFormFillEnvironment(form);
            drop(doc);
            if saved == 0 {
                anyhow::bail!("PDFium didn't save the file");
            }
            Ok(Some(Saved { given, bytes: writer.bytes }))
        }
    }

    /// pdfium.py's `_u16(lib.FPDFAnnot_GetAP, a, 0)`.
    unsafe fn u16_ap(&self, a: FPDF_ANNOTATION) -> Option<Vec<u8>> {
        // SAFETY: the caller's annotation is live.
        unsafe {
            let n = self.b.FPDFAnnot_GetAP(a, 0, std::ptr::null_mut(), 0) as usize;
            if n == 0 {
                return None;
            }
            let mut buf = vec![0u8; n.max(2)];
            self.b.FPDFAnnot_GetAP(a, 0, buf.as_mut_ptr() as *mut FPDF_WCHAR, n as c_ulong);
            Some(utf16le(&buf[..n.saturating_sub(2)]))
        }
    }
}

/// What `form_saved` gives: each annotation's FPDFAnnot_GetAP text (None
/// where PDFium gave none or the annotation didn't load), and the saved file.
pub struct Saved {
    pub given: Vec<Option<Vec<u8>>>,
    pub bytes: Vec<u8>,
}

/// An FPDF_FILEWRITE with the bytes written to it after it.
#[repr(C)]
struct Writer {
    base: FPDF_FILEWRITE,
    bytes: Vec<u8>,
}

unsafe extern "C" fn write_block(this: *mut FPDF_FILEWRITE, data: *const c_void, size: c_ulong) -> c_int {
    // SAFETY: `this` is the first field of the Writer passed to
    // FPDF_SaveAsCopy, and PDFium gives `size` readable bytes at `data`.
    unsafe {
        let writer = &mut *(this as *mut Writer);
        if size > 0 {
            writer.bytes.extend_from_slice(std::slice::from_raw_parts(data as *const u8, size as usize));
        }
    }
    1
}
