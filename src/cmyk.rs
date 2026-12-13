//! cmyk_lut.py: PDFium's 9x9x9x9 grid of unprofiled DeviceCMYK colors as
//! sRGB, drawn one point each on an 81 point square page, held to a Rust
//! table (`[r, g, b]` entries in grid order) or printed as one.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, bail};
use regex::Regex;

use crate::pdf::swatch;
use crate::pdfium::Lib;

const SIDE: usize = 81;
const ENTRIES: usize = 6561;

/// The grid's colors, C outermost, K innermost, each at 0, 1/8, ... 1.
fn grid() -> Vec<[f64; 4]> {
    let mut out = Vec::with_capacity(ENTRIES);
    for c in 0..9 {
        for m in 0..9 {
            for y in 0..9 {
                for k in 0..9 {
                    out.push([c as f64 / 8.0, m as f64 / 8.0, y as f64 / 8.0, k as f64 / 8.0]);
                }
            }
        }
    }
    out
}

/// What PDFium draws each of the grid's colors as.
pub fn drawn(lib: &Lib) -> Result<Vec<[u8; 3]>> {
    let coords = grid();
    lib.grid(&swatch(SIDE, &coords), SIDE as i32, coords.len())
}

/// The table, as rows of eight entries, as a Rust array's body.
pub fn print(lib: &Lib, out: &mut dyn Write) -> Result<()> {
    for chunk in drawn(lib)?.chunks(8) {
        let row: Vec<String> = chunk.iter().map(|[r, g, b]| format!("[{r}, {g}, {b}]")).collect();
        writeln!(out, "    {},", row.join(", "))?;
    }
    Ok(())
}

/// The table at `path` held to what PDFium draws.
pub fn check(lib: &Lib, path: &Path, shown: &str, out: &mut dyn Write) -> Result<()> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let entry = Regex::new(r"\[(\d+),\s*(\d+),\s*(\d+)\]").expect("a regex");
    let recorded: Vec<[u64; 3]> =
        entry.captures_iter(&text).map(|c| [1, 2, 3].map(|i| c[i].parse::<u64>().unwrap_or(u64::MAX))).collect();
    if recorded.len() != ENTRIES {
        bail!("expected {ENTRIES} entries in {shown}, found {}", recorded.len());
    }
    let table = drawn(lib)?;
    let wrong: Vec<usize> = (0..ENTRIES).filter(|&i| recorded[i] != table[i].map(u64::from)).collect();
    if let Some(&first) = wrong.first() {
        let [r, g, b] = recorded[first];
        let [pr, pg, pb] = table[first];
        bail!(
            "{} grid entries differ (first at {first}: rust=[{r}, {g}, {b}] vs pdfium=[{pr}, {pg}, {pb}])",
            wrong.len()
        );
    }
    writeln!(out, "{shown}: {ENTRIES} grid entries match PDFium exactly")?;
    Ok(())
}
