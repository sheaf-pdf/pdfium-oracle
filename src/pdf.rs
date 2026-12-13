//! The one-page PDF a fragment is wrapped in, byte for byte as pdfium.py's
//! `pdf` writes it.

pub const COURIER: &[u8] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>";

/// `<< /Font << /F0 COURIER >> >>`, the resources of the token kinds.
pub fn fonts() -> Vec<u8> {
    [b"<< /Font << /F0 ".as_slice(), COURIER, b" >> >>"].concat()
}

/// A one-page PDF: `content` its content stream (none if None), `info` the
/// trailer's /Info dictionary (none if None), `kids` the page tree's /Kids
/// as written, its page object 3.
pub fn pdf(content: Option<&[u8]>, resources: &[u8], mediabox: &[u8], info: Option<&[u8]>, kids: &[u8]) -> Vec<u8> {
    let mut page = b"<< /Type /Page /Parent 2 0 R /MediaBox ".to_vec();
    page.extend_from_slice(mediabox);
    if content.is_some() {
        page.extend_from_slice(b" /Contents 4 0 R");
    }
    page.extend_from_slice(b" /Resources ");
    page.extend_from_slice(resources);
    page.extend_from_slice(b" >>");
    let mut objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        [b"<< /Type /Pages /Kids [".as_slice(), kids, b"] /Count 1 >>"].concat(),
        page,
    ];
    if let Some(content) = content {
        let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
        stream.extend_from_slice(content);
        stream.extend_from_slice(b"\nendstream");
        objs.push(stream);
    }
    if let Some(info) = info {
        objs.push(info.to_vec());
    }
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
    let trailer = if info.is_some() { format!(" /Info {} 0 R", objs.len()) } else { String::new() };
    out.extend_from_slice(
        format!("trailer\n<< /Size {} /Root 1 0 R{trailer} >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes(),
    );
    out
}
