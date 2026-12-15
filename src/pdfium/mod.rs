//! Every question asked of PDFium, through pdfium-render's raw bindings,
//! each in the order pdfium.py's `Pdfium` asked it. The one module with
//! `unsafe`.
//!
//! Each function takes a file's bytes and gives back plain data (lines of
//! an answer, numbers, or the bytes PDFium saved); none hands a PDFium
//! handle out.

#![allow(unsafe_code)]

mod avail;
mod fax;
mod form;

use std::ffi::{CString, c_char, c_int, c_ulong, c_void};
use std::marker::PhantomData;
use std::path::Path;
use std::ptr::null_mut;

use anyhow::{Context, Result, anyhow, bail};
use pdfium_render::prelude::*;

pub use form::Saved;

use crate::fmt::{IDENTITY, Matrix, esc, head, mat_apply, mat_mul, num, utf16le};

/// How many pages of a file are asked for, whatever count it gives.
pub const PAGES: c_int = 64;

/// How many matches a search may give before the search is refused.
pub const HITS: usize = 1 << 16;

const TYPE_TEXT: c_int = 1;
const TYPE_PATH: c_int = 2;
const TYPE_IMAGE: c_int = 3;
const TYPE_FORM: c_int = 5;

/// pdfium.py's `TYPES`, with `unknown` for a type it doesn't name.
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

/// pdfium.py's `SEGMENTS`, with `?` for a type it doesn't name.
fn segment_name(t: c_int) -> &'static str {
    match t {
        0 => "l",
        1 => "c",
        2 => "m",
        _ => "?",
    }
}

type Bindings = &'static dyn PdfiumLibraryBindings;

/// What `pages` gives: the count, and each page's width, height and quarter
/// turns, or None where it doesn't load.
pub type Pages = (c_int, Vec<Option<(f32, f32, c_int)>>);

/// The functions that take a C string the tool passes as bytes, which
/// pdfium-render's bindings take as `&str` (UTF-8 alone): resolved from the
/// same library, by the same path, as pdfium-render's (the same handle).
struct Raw {
    get_meta_text: unsafe extern "C" fn(FPDF_DOCUMENT, *const c_char, *mut c_void, c_ulong) -> c_ulong,
    avail_get_document: unsafe extern "C" fn(FPDF_AVAIL, *const c_char) -> FPDF_DOCUMENT,
    _library: libloading::Library,
}

/// A PDFium library, loaded by its path and initialized
/// (`FPDF_InitLibrary`, as pdfium.py's `Pdfium` does).
pub struct Lib {
    b: Bindings,
    raw: Raw,
    _pdfium: Pdfium,
}

/// A document handle that closes itself, and the bytes it reads from,
/// which must outlive it.
struct Doc<'a> {
    b: Bindings,
    handle: FPDF_DOCUMENT,
    _data: PhantomData<&'a [u8]>,
}

impl Drop for Doc<'_> {
    fn drop(&mut self) {
        // SAFETY: the handle came from PDFium's loading and is closed once,
        // after every guard borrowed from it.
        unsafe { self.b.FPDF_CloseDocument(self.handle) }
    }
}

impl Doc<'_> {
    /// Page `index`, None where it doesn't load.
    fn page(&self, index: c_int) -> Option<Page<'_>> {
        // SAFETY: the document is open.
        let handle = unsafe { self.b.FPDF_LoadPage(self.handle, index) };
        (!handle.is_null()).then_some(Page { b: self.b, handle, _doc: PhantomData })
    }
}

/// A page that closes itself, before its document.
struct Page<'d> {
    b: Bindings,
    handle: FPDF_PAGE,
    _doc: PhantomData<&'d ()>,
}

impl Drop for Page<'_> {
    fn drop(&mut self) {
        // SAFETY: the handle is the open document's (or null, which PDFium
        // takes), closed once, after the guards borrowed from it.
        unsafe { self.b.FPDF_ClosePage(self.handle) }
    }
}

impl Page<'_> {
    /// The page's text page, closed after use (its handle null where PDFium
    /// gives none, which pdfium.py passed on).
    fn text(&self) -> TextPage<'_> {
        // SAFETY: the page is open.
        let handle = unsafe { self.b.FPDFText_LoadPage(self.handle) };
        TextPage { b: self.b, handle, _page: PhantomData }
    }

    /// Annotation `index`, None where it doesn't load.
    fn annot(&self, index: c_int) -> Option<Annot<'_>> {
        // SAFETY: the page is open.
        let handle = unsafe { self.b.FPDFPage_GetAnnot(self.handle, index) };
        (!handle.is_null()).then_some(Annot { b: self.b, handle, _page: PhantomData })
    }
}

/// A text page that closes itself, before its page.
struct TextPage<'p> {
    b: Bindings,
    handle: FPDF_TEXTPAGE,
    _page: PhantomData<&'p ()>,
}

impl Drop for TextPage<'_> {
    fn drop(&mut self) {
        // SAFETY: the handle is the open page's, closed once.
        unsafe { self.b.FPDFText_ClosePage(self.handle) }
    }
}

/// A search that closes itself, before its text page.
struct Search<'t> {
    b: Bindings,
    handle: FPDF_SCHHANDLE,
    _text: PhantomData<&'t ()>,
}

impl Drop for Search<'_> {
    fn drop(&mut self) {
        // SAFETY: the handle is the open text page's, closed once.
        unsafe { self.b.FPDFText_FindClose(self.handle) }
    }
}

/// An annotation that closes itself, before its page.
struct Annot<'p> {
    b: Bindings,
    handle: FPDF_ANNOTATION,
    _page: PhantomData<&'p ()>,
}

impl Drop for Annot<'_> {
    fn drop(&mut self) {
        // SAFETY: the handle is the open page's, closed once.
        unsafe { self.b.FPDFPage_CloseAnnot(self.handle) }
    }
}

/// A bytes argument as the C string ctypes' `c_char_p` gave PDFium: the
/// bytes up to the first NUL, whatever their encoding.
fn c_string(bytes: &[u8]) -> CString {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    CString::new(&bytes[..end]).expect("no NUL before the end")
}

/// pdfium.py's `_u16(fn, *args)`: what `get` writes into a buffer of the
/// size it first asks, as UTF-16LE text, its NUL left out; None where it
/// asks none.
fn u16_text(get: impl Fn(*mut c_void, c_ulong) -> c_ulong) -> Option<Vec<u8>> {
    let n = get(null_mut(), 0);
    if n == 0 {
        return None;
    }
    let mut buf = vec![0u8; (n as usize).max(2)];
    get(buf.as_mut_ptr() as *mut c_void, n);
    Some(utf16le(&buf[..(n as usize).saturating_sub(2)]))
}

/// The device size `gfx-geom` asks FPDF_PageToDevice at for a page's view
/// size in points: pdfium.py's `max(int(round(v)), 1)`, rounded half to
/// even and at least 1; None where the size is no number or the C int the
/// call takes can't hold it (never its low 32 bits, as ctypes passed it).
fn device_size(v: f64) -> Option<c_int> {
    let r = v.round_ties_even();
    (r.is_finite() && r <= c_int::MAX as f64).then(|| (r as i64).max(1) as c_int)
}

/// `annots-flatten-*`'s items: the flatten's status, then the annotations
/// the page has left when loaded again and each of its paths; or
/// `no-page` where it doesn't load again, never read (as pdfium.py read
/// the null page PDFium then gives) as a page with no annotations and no
/// objects.
fn flattened(status: c_int, reloaded: Option<(c_int, Vec<String>)>) -> Vec<String> {
    match reloaded {
        None => vec![format!("status {status} no-page")],
        Some((left, paths)) => std::iter::once(format!("status {status} rem {left}")).chain(paths).collect(),
    }
}

/// What `get` writes into a buffer of the size it first asks, as bytes,
/// the NUL that ends them left out; None where it asks no more than the NUL.
fn byte_text(get: impl Fn(*mut c_void, c_ulong) -> c_ulong) -> Option<Vec<u8>> {
    let n = get(null_mut(), 0);
    if n <= 1 {
        return None;
    }
    let mut buf = vec![0u8; n as usize];
    get(buf.as_mut_ptr() as *mut c_void, n);
    Some(buf[..n as usize - 1].to_vec())
}

impl Lib {
    /// The library at `path`, an absolute path, bound: pdfium-render's
    /// bindings, and the functions `Raw` resolves, from the one handle.
    pub fn load(path: &Path) -> Result<Lib> {
        let bindings = Pdfium::bind_to_library(path).map_err(|e| anyhow!("binding {}: {e:?}", path.display()))?;
        // Pdfium::new calls FPDF_InitLibrary, as pdfium.py does.
        let pdfium = Pdfium::new(bindings);
        let b = pdfium.bindings();
        // SAFETY: the library is the one pdfium-render loaded by this path,
        // already initialized (its dlopen's reference counted again); each
        // symbol is declared as fpdfview.h and fpdf_dataavail.h declare it,
        // which the compatibility check held, and is called while `_library`
        // keeps it loaded.
        let raw = unsafe {
            let library = libloading::Library::new(path).with_context(|| format!("loading {}", path.display()))?;
            let get_meta_text = *library
                .get::<unsafe extern "C" fn(FPDF_DOCUMENT, *const c_char, *mut c_void, c_ulong) -> c_ulong>(
                    b"FPDF_GetMetaText\0",
                )
                .context("FPDF_GetMetaText")?;
            let avail_get_document = *library
                .get::<unsafe extern "C" fn(FPDF_AVAIL, *const c_char) -> FPDF_DOCUMENT>(b"FPDFAvail_GetDocument\0")
                .context("FPDFAvail_GetDocument")?;
            Raw { get_meta_text, avail_get_document, _library: library }
        };
        Ok(Lib { b, raw, _pdfium: pdfium })
    }

    /// pdfium.py's `_doc`: the bytes loaded from memory, no password.
    /// pdfium-render calls FPDF_LoadMemDocument64 for FPDF_LoadMemDocument,
    /// and passes "" for no password where pdfium.py passed NULL; PDFium
    /// reads both alike.
    fn doc<'a>(&self, data: &'a [u8]) -> Option<Doc<'a>> {
        // SAFETY: `data` outlives the returned Doc, which closes the handle.
        let handle = unsafe { self.b.FPDF_LoadMemDocument(data, None) };
        (!handle.is_null()).then_some(Doc { b: self.b, handle, _data: PhantomData })
    }

    /// pdfium.py's `objects`: the page's objects in order, each one line;
    /// None where the page doesn't load.
    pub fn objects(&self, data: &[u8]) -> Option<Vec<String>> {
        let b = self.b;
        let doc = self.doc(data)?;
        let page = doc.page(0)?;
        let tp = page.text();
        // SAFETY: each handle is used while its document and page are open.
        unsafe {
            Some(
                (0..b.FPDFPage_CountObjects(page.handle))
                    .map(|i| self.object(b.FPDFPage_GetObject(page.handle, i), tp.handle))
                    .collect(),
            )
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
                out.extend(self.dash(o));
            } else if t == TYPE_IMAGE {
                let n = b.FPDFImageObj_GetImageDataRaw(o, null_mut(), 0);
                let mut raw = vec![0u8; (n as usize).max(1)];
                b.FPDFImageObj_GetImageDataRaw(o, raw.as_mut_ptr() as *mut c_void, n);
                out.extend(matrix);
                out.extend(["raw".into(), esc(&raw[..n as usize])]);
            } else if t == TYPE_TEXT {
                let mut size = 0f32;
                b.FPDFTextObj_GetFontSize(o, &mut size);
                let font = b.FPDFTextObj_GetFont(o);
                let k = if font.is_null() { 0 } else { b.FPDFFont_GetBaseFontName(font, null_mut(), 0) as usize };
                let mut name = vec![0u8; k.max(1)];
                if k != 0 {
                    b.FPDFFont_GetBaseFontName(font, name.as_mut_ptr() as *mut _, k as _);
                }
                // Every byte PDFium gives but the NUL that ends them: a
                // name's own NULs (`/Cour#00ier`) among them, where ctypes'
                // `.value` stopped at the first.
                let name = &name[..k.saturating_sub(1)];
                let n = b.FPDFTextObj_GetText(o, tp, null_mut(), 0) as usize;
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

    /// A path's dash, `dash` and each length then `phase` and the phase,
    /// where it has one.
    unsafe fn dash(&self, o: FPDF_PAGEOBJECT) -> Vec<String> {
        let b = self.b;
        let mut out = Vec::new();
        // SAFETY: the caller's object is live; the array is as long as asked.
        unsafe {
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
        }
        out
    }

    /// pdfium.py's `image_sizes`: the raw size of each of the page's
    /// images, those in its forms among them, in order; None where the page
    /// doesn't load.
    pub fn image_sizes(&self, data: &[u8]) -> Option<Vec<u64>> {
        let b = self.b;
        let doc = self.doc(data)?;
        let page = doc.page(0)?;
        fn walk(b: Bindings, o: FPDF_PAGEOBJECT, out: &mut Vec<u64>) {
            // SAFETY: the object is live while its page is open.
            unsafe {
                let kind = b.FPDFPageObj_GetType(o);
                if kind == TYPE_IMAGE {
                    out.push(b.FPDFImageObj_GetImageDataRaw(o, null_mut(), 0) as u64);
                } else if kind == TYPE_FORM {
                    for i in 0..b.FPDFFormObj_CountObjects(o) {
                        walk(b, b.FPDFFormObj_GetObject(o, i as c_ulong), out);
                    }
                }
            }
        }
        let mut out = Vec::new();
        // SAFETY: each handle is used while its document and page are open.
        unsafe {
            for i in 0..b.FPDFPage_CountObjects(page.handle) {
                walk(b, b.FPDFPage_GetObject(page.handle, i), &mut out);
            }
        }
        Some(out)
    }

    /// pdfium.py's `text_chars`: the page's characters as its text page has
    /// them, each its character and origin, which is from (0, 100); with
    /// `heights`, how far the first's loose box reaches from its origin;
    /// with `boxes`, after each its box and its loose box from its origin;
    /// and with `embedded`, whether the first text object's font draws in
    /// the program the file embeds. None where the page doesn't load.
    pub fn text_chars(&self, data: &[u8], heights: bool, boxes: bool, embedded: bool) -> Option<Vec<String>> {
        let b = self.b;
        let doc = self.doc(data)?;
        let page = doc.page(0)?;
        let text = page.text();
        let (page, tp) = (page.handle, text.handle);
        // SAFETY: each handle is used while its document and page are open.
        unsafe {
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
                // The first text object's font: each object and its type in
                // turn until a text object, as pdfium.py's generator asks.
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
            Some(out)
        }
    }

    /// pdfium.py's `size`: the page's width and height; None where it
    /// doesn't load.
    pub fn size(&self, data: &[u8]) -> Option<(f32, f32)> {
        let b = self.b;
        let doc = self.doc(data)?;
        let page = doc.page(0)?;
        // SAFETY: the page is open.
        unsafe { Some((b.FPDF_GetPageWidthF(page.handle), b.FPDF_GetPageHeightF(page.handle))) }
    }

    /// pdfium.py's `gfx_geom`: page 0's view dimensions, quarter-turn
    /// rotation, and FPDF_PageToDevice at four probe points; None where the
    /// page doesn't load.
    pub fn gfx_geom(&self, data: &[u8]) -> Option<String> {
        let b = self.b;
        let doc = self.doc(data)?;
        let guard = doc.page(0)?;
        let page = guard.handle;
        // SAFETY: the page is open.
        unsafe {
            let w = b.FPDF_GetPageWidthF(page) as f64;
            let h = b.FPDF_GetPageHeightF(page) as f64;
            let rot = b.FPDFPage_GetRotation(page);
            let mut out = vec!["size".to_string(), num(w), num(h), "rot".into(), rot.to_string(), "dev".into()];
            let (Some(iw), Some(ih)) = (device_size(w), device_size(h)) else {
                out.push("unasked".into());
                return Some(out.join(" "));
            };
            for (px, py) in [(0.0, 0.0), (50.0, 80.0), (120.0, 180.0), (220.0, 330.0)] {
                let (mut dx, mut dy): (c_int, c_int) = (0, 0);
                b.FPDF_PageToDevice(page, 0, 0, iw, ih, 0, px, py, &mut dx, &mut dy);
                out.extend([dx.to_string(), dy.to_string()]);
            }
            Some(out.join(" "))
        }
    }

    /// An object's marks as `gfx` writes them, each `TAG:MCID`.
    unsafe fn marks(&self, o: FPDF_PAGEOBJECT) -> Vec<String> {
        let b = self.b;
        let mut res = Vec::new();
        // SAFETY: the caller's object is live; each buffer is as long as said.
        unsafe {
            for k in 0..b.FPDFPageObj_CountMarks(o).max(0) {
                let mk = b.FPDFPageObj_GetMark(o, k as c_ulong);
                let mut ln: c_ulong = 0;
                let mut tag = Vec::new();
                if b.FPDFPageObjMark_GetName(mk, null_mut(), 0, &mut ln) != 0 && ln >= 2 {
                    let mut raw = vec![0u8; ln as usize];
                    b.FPDFPageObjMark_GetName(mk, raw.as_mut_ptr() as *mut _, ln, &mut ln);
                    tag = utf16le(head(&raw, ln as i64 - 2));
                }
                let mut v: c_int = 0;
                let mcid = if b.FPDFPageObjMark_GetParamIntValue(mk, "MCID", &mut v) != 0 {
                    v.to_string()
                } else {
                    "-".into()
                };
                res.push(format!("{}:{mcid}", esc(&tag)));
            }
        }
        res
    }

    /// A top-level object's clip path as `gfx` writes it.
    unsafe fn top_clips(&self, o: FPDF_PAGEOBJECT) -> Vec<String> {
        let b = self.b;
        // SAFETY: the caller's object is live.
        unsafe {
            let cp = b.FPDFPageObj_GetClipPath(o);
            let n = if cp.is_null() { -1 } else { b.FPDFClipPath_CountPaths(cp) };
            if n < 0 {
                return Vec::new();
            }
            let mut words = vec!["clips".to_string(), n.to_string()];
            for pi in 0..n {
                words.push("[".into());
                for si in 0..b.FPDFClipPath_CountPathSegments(cp, pi).max(0) {
                    let s = b.FPDFClipPath_GetPathSegment(cp, pi, si);
                    let (mut x, mut y) = (0f32, 0f32);
                    b.FPDFPathSegment_GetPoint(s, &mut x, &mut y);
                    words.extend([segment_name(b.FPDFPathSegment_GetType(s)).into(), num(x as f64), num(y as f64)]);
                    if b.FPDFPathSegment_GetClose(s) != 0 {
                        words.push("h".into());
                    }
                }
                words.push("]".into());
            }
            words
        }
    }

    /// An object's own matrix.
    unsafe fn matrix(&self, o: FPDF_PAGEOBJECT) -> Matrix {
        let mut m = FS_MATRIX { a: 0.0, b: 0.0, c: 0.0, d: 0.0, e: 0.0, f: 0.0 };
        // SAFETY: the caller's object is live.
        unsafe { self.b.FPDFPageObj_GetMatrix(o, &mut m) };
        [m.a, m.b, m.c, m.d, m.e, m.f].map(|v| v as f64)
    }

    /// `gfx`'s walk: a leaf object as one item, a form's objects each in turn.
    unsafe fn gfx_walk(
        &self,
        o: FPDF_PAGEOBJECT,
        parent: &Matrix,
        parent_marks: &[String],
        top: bool,
        items: &mut Vec<String>,
    ) -> Result<()> {
        let b = self.b;
        // SAFETY: the caller's object is live while its page is open.
        unsafe {
            let t = b.FPDFPageObj_GetType(o);
            let own = self.matrix(o);
            let mut marks = parent_marks.to_vec();
            marks.extend(self.marks(o));
            let world = mat_mul(&own, parent)?;
            if t == TYPE_FORM {
                for i in 0..b.FPDFFormObj_CountObjects(o).max(0) {
                    self.gfx_walk(b.FPDFFormObj_GetObject(o, i as c_ulong), &world, &marks, false, items)?;
                }
                return Ok(());
            }
            let mut words = vec![type_name(t).to_string()];
            if t == TYPE_PATH {
                let (mut fill, mut stroke): (c_int, FPDF_BOOL) = (0, 0);
                b.FPDFPath_GetDrawMode(o, &mut fill, &mut stroke);
                let st = (stroke != 0) as u8;
                words.extend(["fill".into(), fill.to_string(), "stroke".into(), st.to_string()]);
                if st != 0 {
                    let mut w = 0f32;
                    b.FPDFPageObj_GetStrokeWidth(o, &mut w);
                    words.extend([
                        "w".into(),
                        num(w as f64),
                        "cap".into(),
                        b.FPDFPageObj_GetLineCap(o).to_string(),
                        "join".into(),
                        b.FPDFPageObj_GetLineJoin(o).to_string(),
                    ]);
                    words.extend(self.dash(o));
                }
                for i in 0..b.FPDFPath_CountSegments(o) {
                    let s = b.FPDFPath_GetPathSegment(o, i);
                    let (mut x, mut y) = (0f32, 0f32);
                    b.FPDFPathSegment_GetPoint(s, &mut x, &mut y);
                    let (px, py) = mat_apply(&world, x as f64, y as f64)?;
                    words.extend([segment_name(b.FPDFPathSegment_GetType(s)).into(), num(px), num(py)]);
                    if b.FPDFPathSegment_GetClose(s) != 0 {
                        words.push("h".into());
                    }
                }
            } else if t == TYPE_IMAGE {
                let (mut pw, mut ph) = (0, 0);
                b.FPDFImageObj_GetImagePixelSize(o, &mut pw, &mut ph);
                words.extend(["px".into(), pw.to_string(), ph.to_string(), "quad".into()]);
                for (ux, uy) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
                    let (qx, qy) = mat_apply(&world, ux, uy)?;
                    words.extend([num(qx), num(qy)]);
                }
            } else if t == TYPE_TEXT {
                let mut sz = 0f32;
                b.FPDFTextObj_GetFontSize(o, &mut sz);
                words.extend([
                    "size".into(),
                    num(sz as f64),
                    "mode".into(),
                    b.FPDFTextObj_GetTextRenderMode(o).to_string(),
                ]);
            }
            if top {
                words.extend(self.top_clips(o));
            }
            if !marks.is_empty() {
                words.push("marks".into());
                words.extend(marks);
            }
            items.push(words.join(" "));
            Ok(())
        }
    }

    /// pdfium.py's `gfx`: page 0's leaf objects in page space, then its
    /// text page's placed characters' origins; None where the page doesn't
    /// load.
    pub fn gfx(&self, data: &[u8]) -> Result<Option<Vec<String>>> {
        let b = self.b;
        let Some(doc) = self.doc(data) else { return Ok(None) };
        let Some(page) = doc.page(0) else { return Ok(None) };
        let mut items = Vec::new();
        // SAFETY: each handle is used while its document and page are open.
        unsafe {
            for i in 0..b.FPDFPage_CountObjects(page.handle) {
                self.gfx_walk(b.FPDFPage_GetObject(page.handle, i), &IDENTITY, &[], true, &mut items)?;
            }
            let text = page.text();
            let tp = text.handle;
            for i in 0..b.FPDFText_CountChars(tp) {
                if b.FPDFText_IsGenerated(tp, i) == 1 {
                    continue;
                }
                let (mut x, mut y) = (0f64, 0f64);
                b.FPDFText_GetCharOrigin(tp, i, &mut x, &mut y);
                items.push(format!("char {:04x} {} {}", b.FPDFText_GetUnicode(tp, i), num(x), num(y)));
            }
        }
        Ok(Some(items))
    }

    /// pdfium.py's `gfx_text`: the text page's reading-order characters, its
    /// merged selection rectangles' count, and each query's matches. A query
    /// must be text PDFium searches for (not empty, no NUL first, which
    /// PDFium matches without end); a search past HITS matches is refused.
    pub fn gfx_text(&self, data: &[u8], queries: &[(String, c_ulong)]) -> Result<Option<Vec<String>>> {
        let b = self.b;
        for (query, _) in queries {
            if query.is_empty() || query.starts_with('\0') {
                bail!("gfx-text: the query {:?} is empty or starts with NUL, which PDFium matches without end", query);
            }
        }
        let Some(doc) = self.doc(data) else { return Ok(None) };
        let Some(page) = doc.page(0) else { return Ok(None) };
        let text = page.text();
        let tp = text.handle;
        // SAFETY: each handle is used while its document and page are open.
        unsafe {
            let n = b.FPDFText_CountChars(tp);
            let mut tokens = Vec::new();
            let mut raw_to_logical = vec![0usize; n.max(0) as usize + 1];
            let mut i = 0;
            while i < n {
                let u = b.FPDFText_GetUnicode(tp, i);
                let generated = (b.FPDFText_IsGenerated(tp, i) == 1) as u8;
                let hyphen = b.FPDFText_IsHyphen(tp, i) == 1;
                let idx = tokens.len();
                if generated == 1
                    && u == 0x0D
                    && i + 1 < n
                    && b.FPDFText_GetUnicode(tp, i + 1) == 0x0A
                    && b.FPDFText_IsGenerated(tp, i + 1) == 1
                {
                    raw_to_logical[i as usize] = idx;
                    raw_to_logical[i as usize + 1] = idx;
                    tokens.push("000a:1:0".to_string());
                    i += 2;
                } else if hyphen {
                    raw_to_logical[i as usize] = idx;
                    tokens.push("002d:0:1".into());
                    i += 1;
                } else {
                    raw_to_logical[i as usize] = idx;
                    tokens.push(format!("{u:04x}:{generated}:0"));
                    i += 1;
                }
            }
            raw_to_logical[n.max(0) as usize] = tokens.len();
            let rc = b.FPDFText_CountRects(tp, 0, -1).max(0);
            let mut parts = vec![
                format!("chars {}", if tokens.is_empty() { "none".into() } else { tokens.join(" ") }),
                format!("rects {rc}"),
            ];
            // Python's `raw_to_logical[k]`: a negative index from the end, one
            // past either end an error.
            let at = |k: i64| -> Result<usize> {
                let len = raw_to_logical.len() as i64;
                let k = if k < 0 { k + len } else { k };
                if !(0..len).contains(&k) {
                    bail!("gfx-text: list index out of range");
                }
                Ok(raw_to_logical[k as usize])
            };
            for (query, flags) in queries {
                let mut u16s: Vec<u16> = query.encode_utf16().collect();
                u16s.push(0);
                let h = b.FPDFText_FindStart(tp, u16s.as_ptr(), *flags, 0);
                let mut hits = Vec::new();
                if !h.is_null() {
                    let search = Search { b, handle: h, _text: PhantomData };
                    let mut found = 0usize;
                    while b.FPDFText_FindNext(search.handle) != 0 {
                        found += 1;
                        if found > HITS {
                            bail!("gfx-text: the query {:?} matches more than {HITS} times", query);
                        }
                        let rs = b.FPDFText_GetSchResultIndex(search.handle) as i64;
                        let rcnt = b.FPDFText_GetSchCount(search.handle) as i64;
                        if rcnt > 0 {
                            let ls = at(rs)?;
                            let le = at(rs + rcnt - 1)? + 1;
                            hits.push(format!("{ls}..{le}"));
                        }
                    }
                }
                parts.push(format!(
                    "find {} {flags} {}",
                    esc(query.as_bytes()),
                    if hits.is_empty() { "none".into() } else { hits.join(" ") }
                ));
            }
            Ok(Some(parts))
        }
    }

    /// pdfium.py's `annots`: page 0's annotations, links, destinations and
    /// actions as fpdf_annot.h and fpdf_doc.h give them.
    pub fn annots(&self, data: &[u8]) -> Option<Vec<String>> {
        let b = self.b;
        let document = self.doc(data)?;
        let page = document.page(0)?;
        let doc = document.handle;
        let mut out = Vec::new();
        // SAFETY: each handle is used while its document, page and
        // annotation are open; each buffer is as long as said.
        unsafe {
            for i in 0..b.FPDFPage_GetAnnotCount(page.handle) {
                let Some(annot) = page.annot(i) else { continue };
                let a = annot.handle;
                let mut r = FS_RECTF { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 };
                b.FPDFAnnot_GetRect(a, &mut r);
                let sub = b.FPDFAnnot_GetSubtype(a);
                let flags = b.FPDFAnnot_GetFlags(a) as u32;
                let mut words = vec![
                    "idx".to_string(),
                    i.to_string(),
                    "sub".into(),
                    sub.to_string(),
                    "flags".into(),
                    flags.to_string(),
                    "rect".into(),
                    num(r.left as f64),
                    num(r.bottom as f64),
                    num(r.right as f64),
                    num(r.top as f64),
                ];
                let (mut hr, mut vr, mut bw) = (0f32, 0f32, 0f32);
                if b.FPDFAnnot_GetBorder(a, &mut hr, &mut vr, &mut bw) != 0 {
                    words.extend(["border".into(), num(hr as f64), num(vr as f64), num(bw as f64)]);
                }
                for (key, label) in [("Contents", "contents"), ("T", "author"), ("NM", "nm")] {
                    let slen = b.FPDFAnnot_GetStringValue(a, key, null_mut(), 0);
                    if slen > 2 {
                        let mut sbuf = vec![0u8; slen as usize];
                        b.FPDFAnnot_GetStringValue(a, key, sbuf.as_mut_ptr() as *mut FPDF_WCHAR, slen);
                        let txt = utf16le(&sbuf[..slen as usize - 2]);
                        if !txt.is_empty() {
                            words.extend([label.to_string(), esc(&txt)]);
                        }
                    }
                }
                if b.FPDFAnnot_HasAttachmentPoints(a) != 0 {
                    let qc = b.FPDFAnnot_CountAttachmentPoints(a);
                    if qc > 0 {
                        words.extend(["quads".into(), qc.to_string()]);
                        for qi in 0..qc {
                            let mut q = FS_QUADPOINTSF {
                                x1: 0.0,
                                y1: 0.0,
                                x2: 0.0,
                                y2: 0.0,
                                x3: 0.0,
                                y3: 0.0,
                                x4: 0.0,
                                y4: 0.0,
                            };
                            b.FPDFAnnot_GetAttachmentPoints(a, qi, &mut q);
                            words.extend([q.x1, q.y1, q.x2, q.y2, q.x3, q.y3, q.x4, q.y4].map(|v| num(v as f64)));
                        }
                    }
                }
                let (mut sp, mut ep) = (FS_POINTF { x: 0.0, y: 0.0 }, FS_POINTF { x: 0.0, y: 0.0 });
                if b.FPDFAnnot_GetLine(a, &mut sp, &mut ep) != 0 {
                    words.extend(["line".into()]);
                    words.extend([sp.x, sp.y, ep.x, ep.y].map(|v| num(v as f64)));
                }
                let vc = b.FPDFAnnot_GetVertices(a, null_mut(), 0);
                if vc > 0 {
                    let mut vbuf = vec![FS_POINTF { x: 0.0, y: 0.0 }; vc as usize];
                    b.FPDFAnnot_GetVertices(a, vbuf.as_mut_ptr(), vc);
                    words.extend(["verts".into(), vc.to_string()]);
                    for p in &vbuf {
                        words.extend([num(p.x as f64), num(p.y as f64)]);
                    }
                }
                let ic = b.FPDFAnnot_GetInkListCount(a);
                if ic > 0 {
                    words.extend(["ink".into(), ic.to_string()]);
                    for si in 0..ic {
                        let pc = b.FPDFAnnot_GetInkListPath(a, si, null_mut(), 0);
                        let mut pbuf = vec![FS_POINTF { x: 0.0, y: 0.0 }; (pc as usize).max(1)];
                        if pc > 0 {
                            b.FPDFAnnot_GetInkListPath(a, si, pbuf.as_mut_ptr(), pc);
                        }
                        words.extend(["stroke".into(), pc.to_string()]);
                        for p in &pbuf[..pc as usize] {
                            words.extend([num(p.x as f64), num(p.y as f64)]);
                        }
                    }
                }
                let lnk = b.FPDFAnnot_GetLink(a);
                if !lnk.is_null() {
                    let d = b.FPDFLink_GetDest(doc, lnk);
                    if !d.is_null() {
                        words.extend(self.dest_view(doc, d));
                    }
                    let act = b.FPDFLink_GetAction(lnk);
                    if !act.is_null() {
                        let at = b.FPDFAction_GetType(act);
                        words.extend(["act".into(), at.to_string()]);
                        if at == 3 {
                            if let Some(uri) = byte_text(|p, n| b.FPDFAction_GetURIPath(doc, act, p, n)) {
                                words.extend(["uri".into(), esc(&uri)]);
                            }
                        } else if (at == 2 || at == 4)
                            && let Some(file) = byte_text(|p, n| b.FPDFAction_GetFilePath(act, p, n))
                        {
                            words.extend(["file".into(), esc(&file)]);
                        }
                    }
                }
                drop(annot);
                out.push(words.join(" "));
            }
        }
        Some(out)
    }

    /// A link's destination as `annots` writes it: `dest`, its page and
    /// view, and the view's parameters. An XYZ's are those
    /// FPDFDest_GetLocationInPage gives, each `null` where the array has
    /// none, or `unread` where it can't read them (an array short of five);
    /// a FitR's are FPDFDest_GetView's four in the array's order, as ISO
    /// 32000-2 12.3.2.2 names them by place (left, bottom, right, top),
    /// never sorted.
    unsafe fn dest_view(&self, doc: FPDF_DOCUMENT, d: FPDF_DEST) -> Vec<String> {
        let b = self.b;
        // SAFETY: the caller's document and destination are live.
        unsafe {
            let pidx = b.FPDFDest_GetDestPageIndex(doc, d);
            let mut np: c_ulong = 0;
            let mut params = [0f32; 4];
            let vw = b.FPDFDest_GetView(d, &mut np, params.as_mut_ptr());
            let mut words = vec!["dest".to_string(), pidx.to_string(), vw.to_string()];
            let p = params.map(|v| v as f64);
            if vw == 1 {
                let (mut hx, mut hy, mut hz) = (0, 0, 0);
                let (mut vx, mut vy, mut vz) = (0f32, 0f32, 0f32);
                if b.FPDFDest_GetLocationInPage(d, &mut hx, &mut hy, &mut hz, &mut vx, &mut vy, &mut vz) == 0 {
                    words.push("unread".into());
                } else {
                    for (has, v) in [(hx, vx), (hy, vy), (hz, vz)] {
                        words.push(if has != 0 { num(v as f64) } else { "null".into() });
                    }
                }
            } else if [3, 4, 7, 8].contains(&vw) {
                words.push(if np >= 1 { num(p[0]) } else { "none".into() });
            } else if vw == 5 && np >= 4 {
                words.extend(p.map(num));
            }
            words
        }
    }

    /// pdfium.py's `annots_flatten`: page 0 flattened (`print` for
    /// FLAT_PRINT), reloaded, and the flatten's status, the annotations
    /// left, and each path's segments in page space, in double arithmetic.
    pub fn annots_flatten(&self, data: &[u8], print: bool) -> Option<Vec<String>> {
        let b = self.b;
        let doc = self.doc(data)?;
        let page = doc.page(0)?;
        fn mul(a: &Matrix, m: &Matrix) -> Matrix {
            [
                a[0] * m[0] + a[1] * m[2],
                a[0] * m[1] + a[1] * m[3],
                a[2] * m[0] + a[3] * m[2],
                a[2] * m[1] + a[3] * m[3],
                a[4] * m[0] + a[5] * m[2] + m[4],
                a[4] * m[1] + a[5] * m[3] + m[5],
            ]
        }
        fn walk(lib: &Lib, o: FPDF_PAGEOBJECT, parent: &Matrix, items: &mut Vec<String>) {
            let b = lib.b;
            // SAFETY: the object is live while its page is open.
            unsafe {
                let t = b.FPDFPageObj_GetType(o);
                let world = mul(&lib.matrix(o), parent);
                if t == TYPE_FORM {
                    for i in 0..b.FPDFFormObj_CountObjects(o).max(0) {
                        walk(lib, b.FPDFFormObj_GetObject(o, i as c_ulong), &world, items);
                    }
                    return;
                }
                if t == TYPE_PATH {
                    let (mut fill, mut stroke): (c_int, FPDF_BOOL) = (0, 0);
                    b.FPDFPath_GetDrawMode(o, &mut fill, &mut stroke);
                    let mut words = vec![
                        "path".to_string(),
                        "fill".into(),
                        fill.to_string(),
                        "stroke".into(),
                        ((stroke != 0) as u8).to_string(),
                    ];
                    for i in 0..b.FPDFPath_CountSegments(o) {
                        let s = b.FPDFPath_GetPathSegment(o, i);
                        let (mut x, mut y) = (0f32, 0f32);
                        b.FPDFPathSegment_GetPoint(s, &mut x, &mut y);
                        let (x, y) = (x as f64, y as f64);
                        let (px, py) = (world[0] * x + world[2] * y + world[4], world[1] * x + world[3] * y + world[5]);
                        words.extend([segment_name(b.FPDFPathSegment_GetType(s)).into(), num(px), num(py)]);
                        if b.FPDFPathSegment_GetClose(s) != 0 {
                            words.push("h".into());
                        }
                    }
                    items.push(words.join(" "));
                }
            }
        }
        // SAFETY: each handle is used while its document and page are open.
        unsafe {
            let status = b.FPDFPage_Flatten(page.handle, print as c_int);
            drop(page);
            let reloaded = doc.page(0).map(|page| {
                let left = b.FPDFPage_GetAnnotCount(page.handle);
                let mut paths = Vec::new();
                for i in 0..b.FPDFPage_CountObjects(page.handle) {
                    walk(self, b.FPDFPage_GetObject(page.handle, i), &IDENTITY, &mut paths);
                }
                (left, paths)
            });
            Some(flattened(status, reloaded))
        }
    }

    /// pdfium.py's `outlines`: the bookmark tree, depth first, to a depth of
    /// 32 and 256 bookmarks, each bookmark once.
    pub fn outlines(&self, data: &[u8]) -> Option<Vec<String>> {
        let doc = self.doc(data)?;
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        // SAFETY: the document is open.
        unsafe { self.siblings(doc.handle, null_mut(), 0, &mut seen, &mut out) };
        Some(out)
    }

    unsafe fn siblings(
        &self,
        doc: FPDF_DOCUMENT,
        parent: FPDF_BOOKMARK,
        depth: usize,
        seen: &mut std::collections::HashSet<usize>,
        out: &mut Vec<String>,
    ) {
        if depth >= 32 {
            return;
        }
        let b = self.b;
        // SAFETY: each bookmark is the document's, open while it is.
        unsafe {
            let mut bm = b.FPDFBookmark_GetFirstChild(doc, parent);
            while !bm.is_null() && !seen.contains(&(bm as usize)) && out.len() < 256 {
                seen.insert(bm as usize);
                let title = u16_text(|p, n| b.FPDFBookmark_GetTitle(bm, p, n)).unwrap_or_default();
                let count = b.FPDFBookmark_GetCount(bm);
                let style = b.FPDFBookmark_GetStyle(bm);
                let mut words = vec![
                    "bm".to_string(),
                    "depth".into(),
                    depth.to_string(),
                    "title".into(),
                    esc(&title),
                    "count".into(),
                    count.to_string(),
                    "style".into(),
                    style.to_string(),
                ];
                let (mut r, mut g, mut bl) = (0f32, 0f32, 0f32);
                if b.FPDFBookmark_GetColor(bm, &mut r, &mut g, &mut bl) != 0 {
                    words.extend(["color".into(), num(r as f64), num(g as f64), num(bl as f64)]);
                }
                let d = b.FPDFBookmark_GetDest(doc, bm);
                if !d.is_null() {
                    words.extend(["dest_page".into(), b.FPDFDest_GetDestPageIndex(doc, d).to_string()]);
                }
                let act = b.FPDFBookmark_GetAction(bm);
                if !act.is_null() {
                    let at = b.FPDFAction_GetType(act);
                    words.extend(["act".into(), at.to_string()]);
                    if at == 3
                        && let Some(uri) = byte_text(|p, n| b.FPDFAction_GetURIPath(doc, act, p, n))
                    {
                        words.extend(["uri".into(), esc(&uri)]);
                    }
                }
                out.push(words.join(" "));
                self.siblings(doc, bm, depth + 1, seen, out);
                bm = b.FPDFBookmark_GetNextSibling(doc, bm);
            }
        }
    }

    /// pdfium.py's `labels`: each page's label to one past the count (or 64).
    pub fn labels(&self, data: &[u8]) -> Option<String> {
        let b = self.b;
        let doc = self.doc(data)?;
        // SAFETY: the document is open.
        unsafe {
            let count = b.FPDF_GetPageCount(doc.handle);
            let mut each = Vec::new();
            for idx in 0..count.min(PAGES) + 1 {
                let label = u16_text(|p, n| b.FPDF_GetPageLabel(doc.handle, idx, p, n));
                each.push(label.map_or("null".into(), |l| esc(&l)));
            }
            Some(format!("count {count} : {}", each.join(" ; ")))
        }
    }

    /// pdfium.py's `attachments`: each embedded file's name, description,
    /// subtype, relationship and data.
    pub fn attachments(&self, data: &[u8]) -> Option<Vec<String>> {
        let b = self.b;
        let doc = self.doc(data)?;
        let mut out = Vec::new();
        // SAFETY: each attachment is the document's, open while it is; each
        // buffer is as long as said.
        unsafe {
            let n = b.FPDFDoc_GetAttachmentCount(doc.handle);
            for i in 0..n.max(0) {
                let att = b.FPDFDoc_GetAttachment(doc.handle, i);
                if att.is_null() {
                    out.push(format!("att {i} null"));
                    continue;
                }
                // A text PDFium gives none of (a length of 0: a description
                // or relationship where the file specification is a string,
                // not a dictionary) is `null`, told apart from an empty one.
                let word = |text: Option<Vec<u8>>| text.map_or("null".to_string(), |t| esc(&t));
                let name = word(u16_text(|p, n| b.FPDFAttachment_GetName(att, p as *mut _, n)));
                let desc = word(u16_text(|p, n| b.FPDFAttachment_GetDescription(att, p as *mut _, n)));
                let sub = word(u16_text(|p, n| b.FPDFAttachment_GetSubtype(att, p as *mut _, n)));
                let rel = word(u16_text(|p, n| b.FPDFAttachment_GetAFRelationship(att, p as *mut _, n)));
                let mut olen: c_ulong = 0;
                let fword = if b.FPDFAttachment_GetFile(att, null_mut(), 0, &mut olen) != 0 {
                    let mut fbuf = vec![0u8; (olen as usize).max(1)];
                    b.FPDFAttachment_GetFile(att, fbuf.as_mut_ptr() as *mut c_void, olen, &mut olen);
                    esc(head(&fbuf, olen as i64))
                } else {
                    "unreadable".into()
                };
                out.push(format!("att {i} name {name} desc {desc} sub {sub} rel {rel} data {fword}"));
            }
        }
        Some(out)
    }

    /// pdfium.py's `viewer`: the viewer preferences PDFium reads, and the
    /// catalog's language.
    pub fn viewer(&self, data: &[u8]) -> Option<String> {
        let b = self.b;
        let doc = self.doc(data)?;
        let doc = doc.handle;
        // SAFETY: the document is open; each buffer is as long as said.
        unsafe {
            let scaling = b.FPDF_VIEWERREF_GetPrintScaling(doc);
            let copies = b.FPDF_VIEWERREF_GetNumCopies(doc);
            let duplex = b.FPDF_VIEWERREF_GetDuplex(doc);
            let pr = b.FPDF_VIEWERREF_GetPrintPageRange(doc);
            let mut elements = Vec::new();
            if !pr.is_null() {
                let prc = b.FPDF_VIEWERREF_GetPrintPageRangeCount(pr);
                for i in 0..prc {
                    elements.push(b.FPDF_VIEWERREF_GetPrintPageRangeElement(pr, i).to_string());
                }
            }
            let mut words = vec![
                "scaling".to_string(),
                scaling.to_string(),
                "copies".into(),
                copies.to_string(),
                "duplex".into(),
                (duplex as c_int).to_string(),
                "range".into(),
                if elements.is_empty() { "none".into() } else { elements.join(",") },
            ];
            for key in ["Direction", "NonFullScreenPageMode", "ViewArea", "PrintArea"] {
                if let Some(name) = byte_text(|p, n| b.FPDF_VIEWERREF_GetName(doc, key, p as *mut _, n)) {
                    words.extend([key.to_string(), esc(&name)]);
                }
            }
            let lang = u16_text(|p, n| b.FPDFCatalog_GetLanguage(doc, p as *mut _, n));
            words.extend(["lang".into(), lang.map_or("null".into(), |l| esc(&l))]);
            Some(words.join(" "))
        }
    }

    /// pdfium.py's `pages`: the count PDFium gives, then each page to two
    /// past it (or 64), its width, height and quarter turns, or None where
    /// it doesn't load. None for a file that doesn't open.
    pub fn pages(&self, data: &[u8]) -> Option<Pages> {
        let b = self.b;
        let doc = self.doc(data)?;
        // SAFETY: each page is the document's, open while it is.
        unsafe {
            let count = b.FPDF_GetPageCount(doc.handle);
            let mut pages = Vec::new();
            for index in 0..count.min(PAGES) + 2 {
                let Some(page) = doc.page(index) else {
                    pages.push(None);
                    continue;
                };
                pages.push(Some((
                    b.FPDF_GetPageWidthF(page.handle),
                    b.FPDF_GetPageHeightF(page.handle),
                    b.FPDFPage_GetRotation(page.handle),
                )));
            }
            Some((count, pages))
        }
    }

    /// pdfium.py's `meta`: the document's /Info entry `tag` (its bytes, as
    /// pdfium.py passed them, to the first NUL) as text, UTF-8; Some(None)
    /// where PDFium gives no text at all (a length of 0, for a document
    /// with no /Info dictionary), told apart from an empty text (2, its NUL
    /// alone); None where the document doesn't load.
    pub fn meta(&self, data: &[u8], tag: &[u8]) -> Option<Option<Vec<u8>>> {
        let tag = c_string(tag);
        let doc = self.doc(data)?;
        let get = self.raw.get_meta_text;
        // SAFETY: the document is open; the tag is a C string; the buffer is
        // as long as said.
        unsafe {
            let n = get(doc.handle, tag.as_ptr(), null_mut(), 0);
            if n == 0 {
                return Some(None);
            }
            let mut out = vec![0u8; (n as usize).max(2)];
            get(doc.handle, tag.as_ptr(), out.as_mut_ptr() as *mut c_void, n);
            Some(Some(utf16le(&out[..(n as usize).saturating_sub(2)])))
        }
    }

    /// pdfium.py's `forms_kind`: the kind of form the document holds, as
    /// `FPDF_GetFormType` numbers it; None where it doesn't load.
    pub fn forms_kind(&self, data: &[u8]) -> Option<c_int> {
        let doc = self.doc(data)?;
        // SAFETY: the document is open.
        Some(unsafe { self.b.FPDF_GetFormType(doc.handle) })
    }

    /// pdfium.py's `page_mode`: the catalog's page mode, as
    /// `FPDFDoc_GetPageMode` numbers it (-1 for one it doesn't know, 0 for
    /// UseNone to 5 for UseAttachments); None where the document doesn't
    /// load.
    pub fn page_mode(&self, data: &[u8]) -> Option<c_int> {
        let doc = self.doc(data)?;
        // SAFETY: the document is open.
        Some(unsafe { self.b.FPDFDoc_GetPageMode(doc.handle) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flattened page that doesn't load again is said so, not read as
    /// one with nothing left.
    #[test]
    fn a_page_that_does_not_load_again_is_said_so() {
        assert_eq!(flattened(1, None), ["status 1 no-page"]);
        assert_eq!(flattened(1, Some((0, Vec::new()))), ["status 1 rem 0"]);
        assert_eq!(
            flattened(2, Some((1, vec!["path fill 2 stroke 0 m 0 0".into()]))),
            ["status 2 rem 1", "path fill 2 stroke 0 m 0 0"]
        );
    }

    /// A device size rounded half to even and at least 1; none past a C
    /// int, or for a size that is no number.
    #[test]
    fn device_sizes() {
        assert_eq!(device_size(612.0), Some(612));
        assert_eq!(device_size(100.5), Some(100));
        assert_eq!(device_size(101.5), Some(102));
        assert_eq!(device_size(0.2), Some(1));
        assert_eq!(device_size(-3e9), Some(1));
        assert_eq!(device_size(2147483647.0), Some(c_int::MAX));
        for v in [2147483647.5, 3e9, f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
            assert_eq!(device_size(v), None, "{v}");
        }
    }
}
