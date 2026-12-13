//! The `fax` kind, a `/CCITTFaxDecode` image asked as an image XObject and
//! as an inline image, and the CMYK check's drawing: the questions that
//! read PDFium's bitmaps (pdfium.py's `fax`, `_pixels` and `_image`, and
//! cmyk_lut.py's `render_pdfium_grid`).

use std::ffi::{c_int, c_void};
use std::ptr::null_mut;

use anyhow::{Result, bail};
use pdfium_render::prelude::*;

use super::{Bindings, Lib, TYPE_IMAGE, TYPE_PATH};
use crate::fmt::{LONG, fnv};
use crate::pdf::{FAX_IMAGE, Page, fax_xobject, pdf};

/// What follows an inline image's data, so that where PDFium ends the image
/// shows in what it keeps and in the paths drawn after it.
const FAX_TAIL: &[u8] = b" EI 0 0 m 9 9 l S EI 5 5 m 7 7 l S";
/// The color a drawing's bitmap is filled with first, magenta as ARGB.
const FAX_CANVAS: FPDF_DWORD = 0xFFFF00FF;
const FPDF_RENDER_NO_SMOOTHIMAGE: c_int = 0x2000;
const FPDF_RENDER_NO_SMOOTHPATH: c_int = 0x4000;
const FPDF_REVERSE_BYTE_ORDER: c_int = 0x10;
const FPDF_BITMAP_BGRA: c_int = 4;
/// The most pixels the drawing's canvas may have: 2^25, about a hundred
/// times the largest a case asks (5,248 × 66), and 128 MiB as BGRx.
pub const CANVAS: u64 = 1 << 25;

/// A bitmap that destroys itself.
struct Bitmap {
    b: Bindings,
    handle: FPDF_BITMAP,
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: the handle is a bitmap PDFium made, destroyed once.
        unsafe { self.b.FPDFBitmap_Destroy(self.handle) }
    }
}

/// A canvas of `width` × `height`, refused past CANVAS pixels. (PDFium
/// makes none at a size of 0 or less, which the drawing then reads as it
/// is.)
fn canvas_size(width: c_int, height: c_int) -> Result<()> {
    if width > 0 && height > 0 && (width as u64) * (height as u64) > CANVAS {
        bail!("fax: a canvas of {width} × {height} pixels, more than {CANVAS}");
    }
    Ok(())
}

/// The canvas a case's width and height (decimals) are drawn at: each the
/// C int FPDFBitmap_Create takes, a size past one refused (never drawn at
/// its low 32 bits, as ctypes passed it), held to CANVAS pixels.
fn canvas(w: &str, h: &str) -> Result<(c_int, c_int)> {
    let (Ok(width), Ok(height)) = (w.parse::<c_int>(), h.parse::<c_int>()) else {
        bail!("fax: a width or height past a C int, which FPDFBitmap_Create takes: {w} × {h}");
    };
    canvas_size(width, height)?;
    Ok((width, height))
}

/// The bytes a pixel takes in each bitmap format PDFium gives (gray, BGR,
/// BGRx, BGRA).
fn pixel_size(format: c_int) -> Option<usize> {
    match format {
        1 => Some(1),
        2 => Some(3),
        3 | 4 => Some(4),
        _ => None,
    }
}

/// An image's bitmap: its width, height and packed rows.
type Bits = (c_int, c_int, Vec<Vec<u8>>);

/// A row's blue, green and red channels, each a byte string (a gray
/// bitmap's one channel three times).
type Channels = [Vec<u8>; 3];

/// A row of pixels, each true where it is dark, packed: a 1 bit a dark
/// pixel, the leftmost in a byte's high bit, the bits past the row 0.
fn packed(dark: impl Iterator<Item = bool>) -> Vec<u8> {
    let mut out = Vec::new();
    for (x, d) in dark.enumerate() {
        if x % 8 == 0 {
            out.push(0);
        }
        if d {
            out[x >> 3] |= 0x80 >> (x & 7);
        }
    }
    out
}

/// Packed rows as the `fax` kind writes an image: `WxH`, then each row `r`
/// and its bytes in hex, or past LONG bytes `r#` its length `:` its hash, a
/// row equal to the rows before it folded into theirs as `*N`.
fn rows_words(width: impl std::fmt::Display, rows: &[Vec<u8>]) -> String {
    let mut out = vec![format!("{width}x{}", rows.len())];
    let mut i = 0;
    while i < rows.len() {
        let mut j = i;
        while j < rows.len() && rows[j] == rows[i] {
            j += 1;
        }
        let row = &rows[i];
        let text = if row.len() <= LONG {
            row.iter().map(|b| format!("{b:02x}")).collect::<String>()
        } else {
            format!("#{}:{}", row.len(), fnv(row))
        };
        out.push(format!("r{text}{}", if j - i > 1 { format!("*{}", j - i) } else { String::new() }));
        i = j;
    }
    out.join(" ")
}

/// Any byte neither 0 nor 255: Python's `bytes.strip(b"\0\xff")` not empty.
fn grey(channel: &[u8]) -> bool {
    channel.iter().any(|&v| v != 0 && v != 0xFF)
}

/// Python's `int` of a run of ASCII digits, written back as `%d` writes it.
fn decimal(digits: &[u8]) -> String {
    let t = digits.iter().position(|&d| d != b'0').map_or(&digits[digits.len() - 1..], |p| &digits[p..]);
    String::from_utf8(t.to_vec()).expect("ASCII digits")
}

/// `re.match(rb"/Width (\d+) /Height (\d+)", entries)`: the two numbers.
fn width_height(entries: &[u8]) -> Option<(String, String)> {
    let rest = entries.strip_prefix(b"/Width ")?;
    let w = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    if w == 0 {
        return None;
    }
    let rest = rest[w..].strip_prefix(b" /Height ")?;
    let h = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    if h == 0 {
        return None;
    }
    Some((decimal(&entries[7..7 + w]), decimal(&rest[..h])))
}

impl Lib {
    /// pdfium.py's `_pixels`: a bitmap's size and its rows' channels. A
    /// format this doesn't read stops the recording.
    unsafe fn pixels(&self, bitmap: FPDF_BITMAP) -> Result<(c_int, c_int, Vec<Channels>)> {
        let b = self.b;
        // SAFETY: the caller's bitmap is live; its buffer is stride × height.
        unsafe {
            let format = b.FPDFBitmap_GetFormat(bitmap);
            let Some(size) = pixel_size(format) else { bail!("fax: a bitmap of format {format}") };
            let (width, height) = (b.FPDFBitmap_GetWidth(bitmap), b.FPDFBitmap_GetHeight(bitmap));
            let stride = b.FPDFBitmap_GetStride(bitmap);
            let len = (stride.max(0) as usize) * (height.max(0) as usize);
            let buffer = b.FPDFBitmap_GetBuffer(bitmap) as *const u8;
            let data = if len == 0 { &[][..] } else { std::slice::from_raw_parts(buffer, len) };
            let mut rows = Vec::new();
            for y in 0..height.max(0) as usize {
                let start = (y * stride as usize).min(data.len());
                let end = (start + width.max(0) as usize * size).min(data.len());
                let row = &data[start..end];
                let channel = |c: usize| row.iter().skip(c.min(size - 1)).step_by(size).copied().collect::<Vec<u8>>();
                rows.push([channel(0), channel(1), channel(2)]);
            }
            Ok((width, height, rows))
        }
    }

    /// pdfium.py's `_image`: an image object's bitmap as PDFium decodes it,
    /// as the record writes it, or `no-bitmap`; and its size and packed
    /// rows. A pixel that isn't black or white stops the recording.
    unsafe fn image(&self, o: FPDF_PAGEOBJECT) -> Result<(String, Option<Bits>)> {
        let b = self.b;
        // SAFETY: the caller's object is live.
        unsafe {
            let bitmap = b.FPDFImageObj_GetBitmap(o);
            if bitmap.is_null() {
                return Ok(("no-bitmap".into(), None));
            }
            let bitmap = Bitmap { b, handle: bitmap };
            let (width, height, pixels) = self.pixels(bitmap.handle)?;
            drop(bitmap);
            let mut rows = Vec::new();
            for [blue, green, red] in &pixels {
                if blue != green || blue != red || grey(blue) {
                    bail!("fax: a pixel of an image's bitmap that isn't black or white");
                }
                rows.push(packed(blue.iter().map(|v| *v == 0)));
            }
            Ok((rows_words(width, &rows), Some((width, height, rows))))
        }
    }

    /// pdfium.py's `fax`: a `/CCITTFaxDecode` image, its dictionary's
    /// `entries` as written, asked as an image XObject drawn on a page of
    /// its size, and as an inline image. The answer's three parts.
    pub fn fax(&self, entries: &[u8], data: &[u8]) -> Result<String> {
        let b = self.b;
        let Some((w, h)) = width_height(entries) else {
            bail!("fax: the entries don't open with /Width and /Height");
        };
        let (width, height) = canvas(&w, &h)?;

        // The XObject: its bitmap, and the page drawn at its size.
        let file = fax_xobject(entries, data, &w, &h);
        let Some(doc) = self.doc(&file) else { bail!("fax: the XObject's page doesn't load") };
        let Some(guard) = doc.page(0) else { bail!("fax: the XObject's page doesn't load") };
        let page = guard.handle;
        // SAFETY: each handle is used while its document and page are open.
        let (xobject, bits, pixels) = unsafe {
            let mut found = None;
            for i in 0..b.FPDFPage_CountObjects(page) {
                let o = b.FPDFPage_GetObject(page, i);
                if b.FPDFPageObj_GetType(o) == TYPE_IMAGE && found.is_none() {
                    found = Some(o);
                }
            }
            let (xobject, bits) = match found {
                Some(o) => self.image(o)?,
                None => ("no-image".to_string(), None),
            };
            let canvas = Bitmap { b, handle: b.FPDFBitmap_Create(width, height, 0) };
            b.FPDFBitmap_FillRect(canvas.handle, 0, 0, width, height, FAX_CANVAS);
            b.FPDF_RenderPageBitmap(canvas.handle, page, 0, 0, width, height, 0, FPDF_RENDER_NO_SMOOTHIMAGE);
            let (_, _, pixels) = self.pixels(canvas.handle)?;
            drop(canvas);
            drop(guard);
            drop(doc);
            (xobject, bits, pixels)
        };
        let unpainted_len = w.parse::<usize>().unwrap_or(usize::MAX);
        let unpainted = |p: &Channels| {
            p[0].len() == unpainted_len
                && p[1].len() == unpainted_len
                && p[2].len() == unpainted_len
                && p[0].iter().all(|v| *v == 0xFF)
                && p[1].iter().all(|v| *v == 0)
                && p[2].iter().all(|v| *v == 0xFF)
        };
        let mut drawn = Vec::new();
        let mut odd = false;
        for [blue, green, red] in &pixels {
            drawn.push(packed(blue.iter().zip(green).zip(red).map(|((b, g), r)| *b == 0 && *g == 0 && *r == 0)));
            odd = odd || blue != green || blue != red || grey(blue);
        }
        let same = match &bits {
            Some((bw, bh, rows)) => !odd && w == bw.to_string() && h == bh.to_string() && drawn == *rows,
            None => false,
        };
        let drawing = if same {
            "same".to_string()
        } else if pixels.iter().all(unpainted) {
            "nothing".to_string()
        } else {
            rows_words(&w, &drawn) + if odd { " odd" } else { "" }
        };

        // The inline image, the tail after its data.
        let whole = [data, FAX_TAIL].concat();
        let content = [b"BI ".as_slice(), entries, FAX_IMAGE, b" ID ", &whole].concat();
        let file = pdf(&Page { content: Some(&content), ..Page::default() })?;
        let Some(doc) = self.doc(&file) else { bail!("fax: the inline image's page doesn't load") };
        let Some(guard) = doc.page(0) else { bail!("fax: the inline image's page doesn't load") };
        let page = guard.handle;
        // SAFETY: each handle is used while its document and page are open;
        // the buffer is as long as said.
        let inline = unsafe {
            let objects: Vec<FPDF_PAGEOBJECT> =
                (0..b.FPDFPage_CountObjects(page)).map(|i| b.FPDFPage_GetObject(page, i)).collect();
            let kinds: Vec<c_int> = objects.iter().map(|o| b.FPDFPageObj_GetType(*o)).collect();
            let paths = format!("paths {}", kinds.iter().filter(|k| **k == TYPE_PATH).count());
            let inline = match kinds.iter().position(|k| *k == TYPE_IMAGE) {
                Some(at) => {
                    let o = objects[at];
                    let n = b.FPDFImageObj_GetImageDataRaw(o, null_mut(), 0);
                    let mut raw = vec![0u8; (n as usize).max(1)];
                    b.FPDFImageObj_GetImageDataRaw(o, raw.as_mut_ptr() as *mut c_void, n);
                    let n = n as usize;
                    if raw[..n] != whole[..n.min(whole.len())] {
                        bail!("fax: the inline image keeps bytes that aren't those after `ID`");
                    }
                    format!("end {n} {} {paths}", self.image(o)?.0)
                }
                None => format!("none {paths}"),
            };
            drop(guard);
            drop(doc);
            inline
        };
        Ok(format!("xobject {xobject} ; drawn {drawing} ; inline {inline}"))
    }

    /// cmyk_lut.py's `render_pdfium_grid`: the page `file` drawn into a
    /// `side` square BGRA bitmap, unsmoothed, its bytes in RGBA order, and
    /// the first `count` pixels' red, green and blue.
    pub fn grid(&self, file: &[u8], side: c_int, count: usize) -> Result<Vec<[u8; 3]>> {
        let b = self.b;
        let Some(doc) = self.doc(file) else { bail!("FPDF_LoadMemDocument failed") };
        let mut pixels = vec![0u8; (side as usize) * (side as usize) * 4];
        let Some(page) = doc.page(0) else { bail!("FPDF_LoadPage failed") };
        // SAFETY: the bitmap writes into `pixels`, side × side × 4 bytes, and
        // is destroyed before they are; each handle is used while it's open.
        unsafe {
            let bmp = b.FPDFBitmap_CreateEx(side, side, FPDF_BITMAP_BGRA, pixels.as_mut_ptr() as *mut c_void, side * 4);
            if bmp.is_null() {
                bail!("FPDFBitmap_CreateEx failed");
            }
            let bmp = Bitmap { b, handle: bmp };
            b.FPDF_RenderPageBitmap(
                bmp.handle,
                page.handle,
                0,
                0,
                side,
                side,
                0,
                FPDF_REVERSE_BYTE_ORDER | FPDF_RENDER_NO_SMOOTHPATH,
            );
            drop(bmp);
            drop(page);
        }
        Ok((0..count).map(|i| [pixels[i * 4], pixels[i * 4 + 1], pixels[i * 4 + 2]]).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_fold_and_pack() {
        assert_eq!(packed([true, false, false, false, false, false, false, false, true].into_iter()), [0x80, 0x80]);
        let rows = vec![vec![0u8], vec![0], vec![0xFF]];
        assert_eq!(rows_words(3, &rows), "3x3 r00*2 rff");
        assert_eq!(width_height(b"/Width 007 /Height 6 /K -1"), Some(("7".into(), "6".into())));
        assert_eq!(width_height(b"/Height 6"), None);
    }

    /// A width or height past a C int is refused, not drawn at its low 32
    /// bits (4,294,967,304 as 8).
    #[test]
    fn a_size_past_a_c_int_is_refused() {
        assert_eq!(canvas("20", "6").unwrap(), (20, 6));
        assert_eq!(canvas("0", "6").unwrap(), (0, 6));
        assert_eq!(canvas("2147483647", "0").unwrap(), (c_int::MAX, 0));
        for (w, h) in [("4294967304", "6"), ("20", "2147483648"), ("99999999999999999999", "1")] {
            let e = canvas(w, h).unwrap_err().to_string();
            assert!(e.contains("past a C int"), "{e}");
        }
        assert!(canvas("15000", "15000").unwrap_err().to_string().contains("more than"));
    }

    #[test]
    fn a_canvas_past_the_cap_is_refused() {
        assert!(canvas_size(5248, 66).is_ok());
        assert!(canvas_size(1 << 15, 1 << 10).is_ok());
        assert!(canvas_size(15000, 15000).is_err());
        assert!(canvas_size(c_int::MAX, 2).is_err());
        // PDFium makes no bitmap at a size of 0 or less.
        assert!(canvas_size(-1, c_int::MAX).is_ok());
    }
}
