//! The `avail` kind: a file given PDFium only as its availability API
//! (fpdf_dataavail.h) asks, as pdfium.py's `avail` gave it.

use std::cell::RefCell;
use std::ffi::{c_int, c_uchar, c_ulong, c_void};

use anyhow::Result;
use pdfium_render::prelude::*;

use super::{Lib, PAGES, c_str};
use crate::fmt::num;

/// What PDFium has been given of the file, and what it asked for since the
/// last stage began.
struct Feed<'a> {
    data: &'a [u8],
    have: RefCell<Vec<bool>>,
    got: RefCell<u64>,
    wanted: RefCell<Vec<(usize, usize)>>,
}

impl Feed<'_> {
    /// `length` bytes from `at` made available, counting those that weren't.
    fn give(&self, at: usize, length: usize) {
        if at >= self.data.len() {
            return;
        }
        let length = length.min(self.data.len() - at);
        let mut have = self.have.borrow_mut();
        let new = have[at..at + length].iter().filter(|h| !**h).count();
        *self.got.borrow_mut() += new as u64;
        have[at..at + length].fill(true);
    }

    fn got(&self) -> u64 {
        *self.got.borrow()
    }
}

/// An FX_FILEAVAIL and the feed it reads.
#[repr(C)]
struct Avail<'a> {
    base: FX_FILEAVAIL,
    feed: &'a Feed<'a>,
}

/// An FX_DOWNLOADHINTS and the feed it writes to.
#[repr(C)]
struct Hints<'a> {
    base: FX_DOWNLOADHINTS,
    feed: &'a Feed<'a>,
}

unsafe extern "C" fn is_avail(this: *mut FX_FILEAVAIL, at: usize, length: usize) -> FPDF_BOOL {
    // SAFETY: `this` is the base of the Avail PDFium was given, alive while
    // its availability provider is.
    let feed = unsafe { (*(this as *const Avail)).feed };
    let have = feed.have.borrow();
    match at.checked_add(length) {
        Some(end) if end <= feed.data.len() => have[at..end].iter().all(|h| *h) as FPDF_BOOL,
        _ => 0,
    }
}

unsafe extern "C" fn add_segment(this: *mut FX_DOWNLOADHINTS, at: usize, length: usize) {
    // SAFETY: as is_avail's, for the Hints.
    let feed = unsafe { (*(this as *const Hints)).feed };
    feed.wanted.borrow_mut().push((at, length));
}

unsafe extern "C" fn get_block(param: *mut c_void, at: c_ulong, buffer: *mut c_uchar, length: c_ulong) -> c_int {
    // SAFETY: `param` is the Feed the FPDF_FILEACCESS was given; PDFium gives
    // `length` writable bytes at `buffer`.
    unsafe {
        let feed = &*(param as *const Feed);
        let (at, length) = (at as usize, length as usize);
        match at.checked_add(length) {
            Some(end) if end <= feed.data.len() => {
                std::ptr::copy_nonoverlapping(feed.data[at..end].as_ptr(), buffer, length);
                1
            }
            _ => 0,
        }
    }
}

/// What a stage says: PDFium's number, or `stuck` where it asks for nothing
/// more (or 4,096 rounds pass).
enum Said {
    Number(c_int),
    Stuck,
}

impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Said::Number(n) => write!(f, "{n}"),
            Said::Stuck => f.write_str("stuck"),
        }
    }
}

impl Lib {
    /// pdfium.py's `avail`: the file given PDFium only as its availability
    /// API asks, its first 1,024 bytes to start with, opened by `password`
    /// if there is one; what each stage took, as the answer's words.
    pub fn avail(&self, data: &[u8], password: Option<&[u8]>) -> Result<Vec<String>> {
        let b = self.b;
        let password = password.map(c_str).transpose()?;
        let feed = Feed {
            data,
            have: RefCell::new(vec![false; data.len()]),
            got: RefCell::new(0),
            wanted: RefCell::new(Vec::new()),
        };
        // The callbacks' structures are kept for as long as PDFium holds them.
        let mut avail = Avail { base: FX_FILEAVAIL { version: 1, IsDataAvail: Some(is_avail) }, feed: &feed };
        let mut access = FPDF_FILEACCESS {
            m_FileLen: data.len() as c_ulong,
            m_GetBlock: Some(get_block),
            m_Param: &feed as *const Feed as *mut c_void,
        };
        let mut hints = Hints { base: FX_DOWNLOADHINTS { version: 1, AddSegment: Some(add_segment) }, feed: &feed };
        feed.give(0, 1024);
        // Giving PDFium what it asks until the stage says other than not yet.
        let until = |stage: &mut dyn FnMut() -> c_int| -> Said {
            for _ in 0..4096 {
                feed.wanted.borrow_mut().clear();
                let said = stage();
                if said != 0 {
                    return Said::Number(said);
                }
                let wanted = std::mem::take(&mut *feed.wanted.borrow_mut());
                if wanted.is_empty() {
                    return Said::Stuck;
                }
                for (at, length) in wanted {
                    feed.give(at, length);
                }
            }
            Said::Stuck
        };
        // SAFETY: the structures and the feed outlive the provider, which is
        // destroyed before they are; each handle is used while it's open.
        unsafe {
            let handle = b.FPDFAvail_Create(&mut avail.base, &mut access);
            let hints_ptr: *mut FX_DOWNLOADHINTS = &mut hints.base;
            let mut out = vec!["linearized".to_string(), b.FPDFAvail_IsLinearized(handle).to_string()];
            let said = until(&mut || b.FPDFAvail_IsDocAvail(handle, hints_ptr));
            out.extend(["doc".into(), said.to_string(), "open".into(), feed.got().to_string()]);
            let doc = match said {
                Said::Number(1) => b.FPDFAvail_GetDocument(handle, password),
                _ => std::ptr::null_mut(),
            };
            if doc.is_null() {
                b.FPDFAvail_Destroy(handle);
                out.extend(["no-document".into(), "got".into(), feed.got().to_string(), "of".into()]);
                out.push(data.len().to_string());
                return Ok(out);
            }
            let count = b.FPDF_GetPageCount(doc);
            let first = b.FPDFAvail_GetFirstPageNum(doc);
            out.extend(["count".into(), count.to_string(), "first".into(), first.to_string()]);
            let order = std::iter::once(first).chain((0..count.min(PAGES)).filter(|p| *p != first));
            for index in order {
                let before = feed.got();
                let said = until(&mut || b.FPDFAvail_IsPageAvail(handle, index, hints_ptr));
                let page = b.FPDF_LoadPage(doc, index);
                let mut size = "null".to_string();
                if !page.is_null() {
                    size = num(b.FPDF_GetPageWidthF(page) as f64);
                    b.FPDF_ClosePage(page);
                }
                out.extend([";".into(), "page".into(), index.to_string(), said.to_string(), "took".into()]);
                out.extend([(feed.got() - before).to_string(), "width".into(), size]);
            }
            out.extend([";".into(), "got".into(), feed.got().to_string(), "of".into(), data.len().to_string()]);
            b.FPDF_CloseDocument(doc);
            b.FPDFAvail_Destroy(handle);
            Ok(out)
        }
    }
}
