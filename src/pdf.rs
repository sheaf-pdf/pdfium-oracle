//! The files a case's fragments are wrapped in, byte for byte as
//! pdfium.py's `pdf`, `contents_pdf` and `fax` wrote them, and the CMYK
//! check's page as cmyk_lut.py's `build_swatch_pdf` wrote it.

use anyhow::{Result, bail};

use crate::fmt::num;

pub const COURIER: &[u8] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>";

/// `<< /Font << /F0 COURIER >> >>`, the resources of the token kinds.
pub fn fonts() -> Vec<u8> {
    [b"<< /Font << /F0 ".as_slice(), COURIER, b" >> >>"].concat()
}

/// `objects`, each as written between its `n 0 obj` and `endobj`, each
/// followed by a line `endobj`, as a list of their bodies; none for None.
pub fn bodies(objects: Option<&[u8]>) -> Result<Vec<Vec<u8>>> {
    let Some(objects) = objects else { return Ok(Vec::new()) };
    // Python's `bytes.split(b"\nendobj\n")`, whose last part must be empty.
    let sep = b"\nendobj\n";
    let mut split = Vec::new();
    let mut rest = objects;
    while let Some(at) = rest.windows(sep.len()).position(|w| w == sep) {
        split.push(rest[..at].to_vec());
        rest = &rest[at + sep.len()..];
    }
    if !rest.is_empty() {
        bail!("a case's objects each end in a line `endobj`");
    }
    Ok(split)
}

/// The file `objs` make, numbered from 1, with a cross-reference table and
/// a trailer of `/Size`, `/Root 1 0 R` and `trailer` after them.
fn file(objs: &[Vec<u8>], trailer: &str) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {} /Root 1 0 R{trailer} >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes(),
    );
    out
}

/// The parts of pdfium.py's one-page PDF.
pub struct Page<'a> {
    /// Its content stream, none if None.
    pub content: Option<&'a [u8]>,
    pub resources: &'a [u8],
    pub mediabox: &'a [u8],
    /// The trailer's /Info dictionary, none if None.
    pub info: Option<&'a [u8]>,
    /// The page tree's /Kids as written; its page is object 3.
    pub kids: &'a [u8],
    /// The objects after those (`bodies`), numbered on from them: from 4
    /// with neither a content stream nor /Info, from 5 with one.
    pub objects: Option<&'a [u8]>,
}

impl Default for Page<'_> {
    fn default() -> Self {
        Page {
            content: None,
            resources: b"<< >>",
            mediabox: b"[0 0 200 200]",
            info: None,
            kids: b"3 0 R",
            objects: None,
        }
    }
}

/// pdfium.py's `pdf`: a one-page PDF.
pub fn pdf(p: &Page) -> Result<Vec<u8>> {
    let mut page = b"<< /Type /Page /Parent 2 0 R /MediaBox ".to_vec();
    page.extend_from_slice(p.mediabox);
    if p.content.is_some() {
        page.extend_from_slice(b" /Contents 4 0 R");
    }
    page.extend_from_slice(b" /Resources ");
    page.extend_from_slice(p.resources);
    page.extend_from_slice(b" >>");
    let mut objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        [b"<< /Type /Pages /Kids [".as_slice(), p.kids, b"] /Count 1 >>"].concat(),
        page,
    ];
    if let Some(content) = p.content {
        let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
        stream.extend_from_slice(content);
        stream.extend_from_slice(b"\nendstream");
        objs.push(stream);
    }
    if let Some(info) = p.info {
        objs.push(info.to_vec());
    }
    let info_at = objs.len();
    objs.extend(bodies(p.objects)?);
    let trailer = if p.info.is_some() { format!(" /Info {info_at} 0 R") } else { String::new() };
    Ok(file(&objs, &trailer))
}

/// pdfium.py's `contents_pdf`: a one-page PDF whose page's /Contents is
/// `contents` as written, and whose objects from 4 on are `objects`.
pub fn contents_pdf(contents: &[u8], objects: &[u8]) -> Result<Vec<u8>> {
    let page = [
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents ".as_slice(),
        contents,
        b" /Resources << >> >>",
    ]
    .concat();
    let mut objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        page,
    ];
    objs.extend(bodies(Some(objects))?);
    Ok(file(&objs, ""))
}

/// What the `fax` kind gives an image's dictionary after its entries.
pub const FAX_IMAGE: &[u8] = b" /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter /CCITTFaxDecode";

/// The `fax` kind's XObject file: the image `entries` and `data` make,
/// drawn on a page of its size.
pub fn fax_xobject(entries: &[u8], data: &[u8], width: &str, height: &str) -> Vec<u8> {
    let content = format!("q {width} 0 0 {height} 0 0 cm /Im Do Q").into_bytes();
    let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
    stream.extend_from_slice(&content);
    stream.extend_from_slice(b"\nendstream");
    let mut image = b"<< /Type /XObject /Subtype /Image ".to_vec();
    image.extend_from_slice(entries);
    image.extend_from_slice(FAX_IMAGE);
    image.extend_from_slice(format!(" /Length {} >>\nstream\n", data.len()).as_bytes());
    image.extend_from_slice(data);
    image.extend_from_slice(b"\nendstream");
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Contents 4 0 R \
             /Resources << /XObject << /Im 5 0 R >> >> >>"
        )
        .into_bytes(),
        stream,
        image,
    ];
    file(&objs, "")
}

/// cmyk_lut.py's `build_swatch_pdf`: a page `side` points square painting
/// one 1x1 point rectangle in DeviceCMYK for each of `coords`, row 0 at the
/// top, its content compressed.
pub fn swatch(side: usize, coords: &[[f64; 4]]) -> Vec<u8> {
    let mut lines = String::new();
    for (idx, [c, m, y, k]) in coords.iter().enumerate() {
        let (col, row) = (idx % side, idx / side);
        // PDF space's y = 0 is the bottom; a bitmap's row 0 is the top.
        let py = side as i64 - 1 - row as i64;
        lines += &format!("{} {} {} {} k {col} {py} 1 1 re f\n", num(*c), num(*m), num(*y), num(*k));
    }
    let comp = miniz_oxide::deflate::compress_to_vec_zlib(lines.as_bytes(), 6);
    let mut stream = format!("<< /Filter /FlateDecode /Length {} >>\nstream\n", comp.len()).into_bytes();
    stream.extend_from_slice(&comp);
    stream.extend_from_slice(b"\nendstream");
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 {side} {side}] >>").into_bytes(),
        b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << >> >>".to_vec(),
        stream,
    ];
    file(&objs, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bodies_split_as_python_does() {
        assert_eq!(bodies(None).unwrap(), Vec::<Vec<u8>>::new());
        assert_eq!(bodies(Some(b"")).unwrap(), Vec::<Vec<u8>>::new());
        assert_eq!(bodies(Some(b"1\nendobj\n<< >>\nendobj\n")).unwrap(), vec![b"1".to_vec(), b"<< >>".to_vec()]);
        assert!(bodies(Some(b"1\nendobj\n2")).is_err());
        // An empty body between two separators is kept.
        assert_eq!(bodies(Some(b"\nendobj\n")).unwrap(), vec![Vec::<u8>::new()]);
    }

    #[test]
    fn info_is_numbered_before_the_objects() {
        let made = pdf(&Page { info: Some(b"<< >>"), objects: Some(b"(x)\nendobj\n"), ..Page::default() }).unwrap();
        let text = String::from_utf8(made).unwrap();
        assert!(text.contains("4 0 obj\n<< >>\nendobj\n5 0 obj\n(x)\nendobj\n"));
        assert!(text.contains("<< /Size 6 /Root 1 0 R /Info 4 0 R >>"));
    }
}
