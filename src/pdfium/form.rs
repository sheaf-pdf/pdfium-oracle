//! The form kinds' questions: `forms` and `forms-kind`'s reads, and the
//! form-fill environment `forms-ap`, `forms-ap-all` and `forms-press` save
//! a file under (pdfium.py's `forms`, `forms_ap` and `_form_saved`).

use std::ffi::{c_char, c_int, c_ulong, c_void};
use std::ptr::null_mut;

use anyhow::{Result, bail};
use pdfium_render::prelude::*;

use super::{Bindings, Doc, Lib, Page, u16_text};
use crate::fmt::{esc, utf16le};

/// An FPDF_FORMFILLINFO at version 2 in pdfium.py's 1,024 zero bytes, and
/// the page `forms-press`' callbacks answer with. PDFium keeps a pointer to
/// it until the environment exits.
#[repr(C)]
struct Info {
    base: FPDF_FORMFILLINFO,
    rest: [u8; 1024],
    page: FPDF_PAGE,
}

/// An Info PDFium holds a pointer to, reached only through that pointer
/// (by PDFium's callbacks, and by the tool) while PDFium may: never by a
/// reference to its `base`. Freed when dropped, after the environment
/// exits.
struct Held(*mut Info);

impl Held {
    fn new(info: Box<Info>) -> Held {
        Held(Box::into_raw(info))
    }

    /// The FPDF_FORMFILLINFO PDFium is given: the Info's pointer, cast.
    fn base(&self) -> *mut FPDF_FORMFILLINFO {
        self.0.cast()
    }

    /// The page the callbacks answer with.
    fn set_page(&self, page: FPDF_PAGE) {
        // SAFETY: the pointer is the live Info's, and no reference to it is
        // held while this writes.
        unsafe { (*self.0).page = page }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: the pointer came from Box::into_raw and is freed once, after
        // the environment that held it has exited.
        drop(unsafe { Box::from_raw(self.0) });
    }
}

/// A form-fill environment that exits itself, after the pages loaded into
/// it close and before the Info it was given is freed.
struct Env<'d> {
    b: Bindings,
    handle: FPDF_FORMHANDLE,
    _doc: std::marker::PhantomData<&'d ()>,
}

impl Drop for Env<'_> {
    fn drop(&mut self) {
        // SAFETY: the handle is the open document's, exited once.
        unsafe { self.b.FPDFDOC_ExitFormFillEnvironment(self.handle) }
    }
}

/// A page loaded into a form-fill environment (FORM_OnAfterLoadPage), and
/// taken out of it (FORM_OnBeforeClosePage) before it closes.
struct InForm<'a> {
    page: Page<'a>,
    form: FPDF_FORMHANDLE,
}

impl Drop for InForm<'_> {
    fn drop(&mut self) {
        // SAFETY: the page and the environment are open; the page closes after.
        unsafe { self.page.b.FORM_OnBeforeClosePage(self.page.handle, self.form) }
    }
}

/// The environment and page 0 under it, from `doc`: None where either
/// doesn't load (whichever did, closed).
fn under_form<'d>(b: Bindings, doc: &'d Doc<'_>, info: &Held) -> Option<(Env<'d>, InForm<'d>)> {
    // SAFETY: the document is open; the Info outlives the environment.
    let form = unsafe { b.FPDFDOC_InitFormFillEnvironment(doc.handle, info.base()) };
    let env = (!form.is_null()).then_some(Env { b, handle: form, _doc: std::marker::PhantomData });
    let page = doc.page(0);
    let (env, page) = (env?, page?);
    // SAFETY: the page and the environment are open.
    unsafe { b.FORM_OnAfterLoadPage(page.handle, form) };
    Some((env, InForm { page, form }))
}

impl Info {
    fn new() -> Box<Info> {
        // SAFETY: every field is an integer, a raw pointer or an Option of a
        // function pointer, each of which zero is.
        let mut info: Box<Info> = Box::new(unsafe { std::mem::zeroed() });
        info.base.version = 2;
        info
    }

    /// pdfium.py's `forms_press` environment: the first callbacks each a
    /// function that does nothing, or answers the one page there is; the
    /// rest, `Release` and `FFI_GetLocalTime` among them, null.
    fn pressing() -> Box<Info> {
        let mut info = Info::new();
        let f = &mut info.base;
        f.FFI_Invalidate = Some(rect_nothing);
        f.FFI_OutputSelectedRect = Some(rect_nothing);
        f.FFI_SetCursor = Some(int_nothing);
        f.FFI_SetTimer = Some(set_timer);
        f.FFI_KillTimer = Some(int_nothing);
        f.FFI_OnChange = Some(nothing);
        f.FFI_GetPage = Some(get_page);
        f.FFI_GetCurrentPage = Some(get_current_page);
        f.FFI_GetRotation = Some(get_rotation);
        f.FFI_ExecuteNamedAction = Some(text_nothing);
        f.FFI_SetTextFieldFocus = Some(focus_nothing);
        f.FFI_DoURIAction = Some(text_nothing);
        f.FFI_DoGoToAction = Some(go_to_nothing);
        info
    }
}

unsafe extern "C" fn nothing(_: *mut FPDF_FORMFILLINFO) {}
unsafe extern "C" fn rect_nothing(_: *mut FPDF_FORMFILLINFO, _: FPDF_PAGE, _: f64, _: f64, _: f64, _: f64) {}
unsafe extern "C" fn int_nothing(_: *mut FPDF_FORMFILLINFO, _: c_int) {}
unsafe extern "C" fn text_nothing(_: *mut FPDF_FORMFILLINFO, _: *const c_char) {}
unsafe extern "C" fn focus_nothing(_: *mut FPDF_FORMFILLINFO, _: FPDF_WIDESTRING, _: FPDF_DWORD, _: FPDF_BOOL) {}
unsafe extern "C" fn go_to_nothing(_: *mut FPDF_FORMFILLINFO, _: c_int, _: c_int, _: *mut f32, _: c_int) {}
unsafe extern "C" fn set_timer(_: *mut FPDF_FORMFILLINFO, _: c_int, _: Option<unsafe extern "C" fn(c_int)>) -> c_int {
    0
}
unsafe extern "C" fn get_rotation(_: *mut FPDF_FORMFILLINFO, _: FPDF_PAGE) -> c_int {
    0
}

unsafe extern "C" fn get_page(this: *mut FPDF_FORMFILLINFO, _: FPDF_DOCUMENT, index: c_int) -> FPDF_PAGE {
    // SAFETY: `this` is the Info's own pointer, cast (Held::base), alive
    // while its environment is.
    let page = unsafe { (*this.cast::<Info>()).page };
    if index == 0 { page } else { null_mut() }
}

unsafe extern "C" fn get_current_page(this: *mut FPDF_FORMFILLINFO, _: FPDF_DOCUMENT) -> FPDF_PAGE {
    // SAFETY: as get_page's.
    unsafe { (*this.cast::<Info>()).page }
}

/// What `form_saved` gives: each annotation's FPDFAnnot_GetAP text (None
/// where PDFium gave none or the annotation didn't load), the saved file,
/// and whether PDFium took each press.
pub struct Saved {
    pub given: Vec<Option<Vec<u8>>>,
    pub bytes: Vec<u8>,
    pub taken: Vec<bool>,
}

/// An FPDF_FILEWRITE with the bytes written to it after it.
#[repr(C)]
struct Writer {
    base: FPDF_FILEWRITE,
    bytes: Vec<u8>,
}

unsafe extern "C" fn write_block(this: *mut FPDF_FILEWRITE, data: *const c_void, size: c_ulong) -> c_int {
    // SAFETY: `this` is the Writer's own pointer, cast, passed to
    // FPDF_SaveAsCopy; PDFium gives `size` readable bytes at `data`.
    unsafe {
        let writer = &mut *this.cast::<Writer>();
        if size > 0 {
            writer.bytes.extend_from_slice(std::slice::from_raw_parts(data as *const u8, size as usize));
        }
    }
    1
}

impl Lib {
    /// pdfium.py's `forms`: page 0's widgets as the form-fill environment
    /// reads their fields: each one's field type, flags, fully qualified
    /// name, and a text field's value.
    pub fn forms(&self, data: &[u8]) -> Option<Vec<String>> {
        let b = self.b;
        let doc = self.doc(data)?;
        let info = Held::new(Info::new());
        let (env, in_form) = under_form(b, &doc, &info)?;
        let (form, page) = (env.handle, &in_form.page);
        // SAFETY: each handle is used while its owner is open.
        unsafe {
            // `text`: nothing where PDFium asks two bytes or fewer.
            let text = |get: &dyn Fn(*mut FPDF_WCHAR, c_ulong) -> c_ulong| -> Vec<u8> {
                let size = get(null_mut(), 0);
                if size <= 2 {
                    return Vec::new();
                }
                let mut buf = vec![0u8; size as usize];
                get(buf.as_mut_ptr() as *mut FPDF_WCHAR, size);
                utf16le(&buf[..size as usize - 2])
            };
            let mut out = Vec::new();
            for i in 0..b.FPDFPage_GetAnnotCount(page.handle) {
                let Some(annot) = page.annot(i) else { continue };
                let a = annot.handle;
                let kind = b.FPDFAnnot_GetFormFieldType(form, a);
                if kind < 0 {
                    out.push(format!("idx {i} none"));
                } else {
                    let flags = b.FPDFAnnot_GetFormFieldFlags(form, a) as u32;
                    let name = text(&|p, n| b.FPDFAnnot_GetFormFieldName(form, a, p, n));
                    let mut words = format!("idx {i} type {kind} flags {flags} name {}", esc(&name));
                    if kind == 6 {
                        let value = text(&|p, n| b.FPDFAnnot_GetFormFieldValue(form, a, p, n));
                        words += &format!(" value {}", esc(&value));
                    }
                    out.push(words);
                }
            }
            Some(out)
        }
    }

    /// pdfium.py's `_form_saved` (and `forms_ap` before the save): the
    /// file loaded under a form-fill environment, page 0 loaded into it,
    /// each widget of `presses` pressed where given, and the file saved:
    /// each annotation's normal appearance as FPDFAnnot_GetAP gave it before
    /// the save, and the saved bytes. `forms_press`' environment where there
    /// are presses, else `forms`', every callback null. None where the file,
    /// its page or the environment doesn't load.
    pub fn form_saved(&self, data: &[u8], presses: Option<&[i64]>) -> Result<Option<Saved>> {
        let b = self.b;
        let Some(doc) = self.doc(data) else { return Ok(None) };
        let info = Held::new(if presses.is_some() { Info::pressing() } else { Info::new() });
        let Some((env, in_form)) = under_form(b, &doc, &info) else { return Ok(None) };
        let (form, guard) = (env.handle, &in_form.page);
        let page = guard.handle;
        // SAFETY: each handle is used while its owner is open; each buffer is
        // as long as said.
        unsafe {
            let mut taken = Vec::new();
            if let Some(presses) = presses {
                info.set_page(page);
                for &index in presses {
                    // ctypes' c_int: the index's low 32 bits.
                    let Some(annot) = guard.annot(index as c_int) else {
                        bail!("forms-press: no annotation {index} to press");
                    };
                    let a = annot.handle;
                    let mut rect = FS_RECTF { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 };
                    b.FPDFAnnot_GetRect(a, &mut rect);
                    let x = (rect.left as f64 + rect.right as f64) / 2.0;
                    let y = (rect.top as f64 + rect.bottom as f64) / 2.0;
                    b.FORM_OnMouseMove(form, page, 0, x, y);
                    let down = b.FORM_OnLButtonDown(form, page, 0, x, y);
                    let up = b.FORM_OnLButtonUp(form, page, 0, x, y);
                    // Python's `down and up`, held to be true.
                    taken.push(down != 0 && up != 0);
                }
                b.FORM_ForceToKillFocus(form);
            }
            let mut given = Vec::new();
            for i in 0..b.FPDFPage_GetAnnotCount(page) {
                let Some(annot) = guard.annot(i) else {
                    given.push(None);
                    continue;
                };
                given.push(u16_text(|p, n| b.FPDFAnnot_GetAP(annot.handle, 0, p as *mut FPDF_WCHAR, n)));
            }
            let mut writer =
                Writer { base: FPDF_FILEWRITE { version: 1, WriteBlock: Some(write_block) }, bytes: Vec::new() };
            // The Writer's own pointer, cast: write_block reaches the Writer
            // through it.
            let saved = b.FPDF_SaveAsCopy(doc.handle, (&raw mut writer).cast::<FPDF_FILEWRITE>(), 0);
            // As pdfium.py: the page out of the form and closed, the
            // environment exited, then the document closed.
            drop(in_form);
            drop(env);
            drop(info);
            drop(doc);
            if saved == 0 {
                bail!("PDFium didn't save the file");
            }
            Ok(Some(Saved { given, bytes: writer.bytes, taken }))
        }
    }
}
