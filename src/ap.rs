//! An appearance's content as the record's words: from `paint` on for
//! `forms-ap`, as pdfium.py's `ap_record` writes them, and from `items` on
//! for `forms-ap-all`, as its `ap_items` writes them; each read as PDFium
//! reads it, where pdfium.py read it otherwise (`saved::content_tokens`'
//! numbers, `Q`'s text font and size, a line cap's and join's byte).

use anyhow::Result;

use crate::fmt::{IDENTITY, Matrix, esc, f32, mat_apply, mat_mul, num};
use crate::saved::{Value, content_tokens};

type Color = (Vec<u8>, Vec<f64>);

/// The graphics state `q` saves and `Q` restores, the text font and size
/// among it (PDFium's CPDF_AllStates).
#[derive(Clone)]
struct State {
    fill: Color,
    stroke: Color,
    w: f64,
    dash: (Vec<f64>, f64),
    cap: String,
    join: String,
    font: Option<Vec<u8>>,
    size: Option<f64>,
}

fn color_count(op: &[u8]) -> Option<usize> {
    match op {
        b"g" | b"G" => Some(1),
        b"rg" | b"RG" => Some(3),
        b"k" | b"K" => Some(4),
        _ => None,
    }
}

fn segment_count(op: &[u8]) -> Option<usize> {
    match op {
        b"re" => Some(4),
        b"m" | b"l" => Some(2),
        b"c" => Some(6),
        b"h" => Some(0),
        _ => None,
    }
}

fn paint_kind(op: &[u8]) -> Option<&'static str> {
    match op {
        b"f" | b"F" => Some("fill"),
        b"f*" => Some("eofill"),
        b"S" => Some("stroke"),
        _ => None,
    }
}

/// A line cap or join as PDFium holds one, from its operand's number
/// (CPDF_StreamContentParser::GetInteger, then the `uint8_t` its LineCap
/// and LineJoin are): toward zero, its low eight bits; 0 where a C int
/// can't hold it. So `3000000000 J` is a cap of 0 and `-1 J` one of 255,
/// as FPDFPageObj_GetLineCap gives them, where Python's `int` gave every
/// digit.
fn line_style(x: f64) -> String {
    let held = if (-2147483648.0..2147483648.0).contains(&x) { x.trunc() as i32 as u8 } else { 0 };
    held.to_string()
}

fn text(op: &[u8]) -> &str {
    std::str::from_utf8(op).unwrap_or("?")
}

/// Each path painted before `/Tx BMC`, in order, with its color (and a
/// stroke's width, cap, join and dash) and its segments; then `tx none`
/// where there is no `/Tx BMC`, or the clip in it and its text, each `Tj`
/// by its font, size, origin (the `Td`s summed in f32) and codes. An
/// operator PDFium doesn't write in a text field's appearance stops the
/// recording.
pub fn record(content: &[u8]) -> Result<String> {
    let fail = |why: &str| -> anyhow::Error {
        let shown = &content[..content.len().min(200)];
        anyhow::anyhow!("forms-ap: {why} in {:?}", String::from_utf8_lossy(shown))
    };
    let mut state = State {
        fill: (b"g".to_vec(), vec![0.0]),
        stroke: (b"G".to_vec(), vec![0.0]),
        w: 1.0,
        dash: (Vec::new(), 0.0),
        cap: "0".into(),
        join: "0".into(),
        font: None,
        size: None,
    };
    let mut saved: Vec<State> = Vec::new();
    // Each segment's operator and its numbers.
    let mut path: Vec<(Vec<u8>, Vec<f64>)> = Vec::new();
    let mut operands: Vec<Value> = Vec::new();
    let (mut paint, mut runs, mut colors): (Vec<String>, Vec<String>, Vec<Color>) =
        (Vec::new(), Vec::new(), Vec::new());
    let mut clip: Option<Vec<f64>> = None;
    let (mut tx, mut in_tx, mut in_bt, mut pending_clip) = (false, false, false, false);
    let (mut x, mut y) = (0f64, 0f64);

    let nums = |operands: &[Value], count: usize| -> Result<Vec<f64>> {
        if operands.len() != count {
            return Err(fail(&format!("{count} numbers wanted")));
        }
        operands
            .iter()
            .map(|v| match v {
                Value::Num(n) => f32(*n),
                _ => Err(fail(&format!("{count} numbers wanted"))),
            })
            .collect()
    };

    for token in content_tokens(content)? {
        let op = match token {
            Value::Op(op) => op,
            other => {
                operands.push(other);
                continue;
            }
        };
        let op = op.as_slice();
        if op == b"q" {
            nums(&operands, 0)?;
            saved.push(state.clone());
        } else if op == b"Q" {
            nums(&operands, 0)?;
            state = saved.pop().ok_or_else(|| fail("`Q` with no `q`"))?;
        } else if let Some(n) = color_count(op) {
            let color = (op.to_vec(), nums(&operands, n)?);
            // `op.islower()`: g, rg and k set the fill.
            if op.iter().any(u8::is_ascii_lowercase) && !op.iter().any(u8::is_ascii_uppercase) {
                state.fill = color;
            } else {
                state.stroke = color;
            }
        } else if op == b"w" {
            state.w = nums(&operands, 1)?[0];
        } else if op == b"J" {
            state.cap = line_style(nums(&operands, 1)?[0]);
        } else if op == b"j" {
            state.join = line_style(nums(&operands, 1)?[0]);
        } else if op == b"d" {
            let (Some(Value::Array(dash)), Some(Value::Num(phase)), 2) =
                (operands.first(), operands.get(1), operands.len())
            else {
                return Err(fail("`d` wants an array and a number"));
            };
            let dash = dash
                .iter()
                .map(|v| match v {
                    Value::Num(n) => f32(*n),
                    _ => Err(fail("a dash that isn't a number")),
                })
                .collect::<Result<Vec<_>>>()?;
            state.dash = (dash, f32(*phase)?);
        } else if let Some(n) = segment_count(op) {
            if in_bt {
                return Err(fail("a path in a text object"));
            }
            path.push((op.to_vec(), nums(&operands, n)?));
        } else if let Some(kind) = paint_kind(op) {
            nums(&operands, 0)?;
            if tx || path.is_empty() || pending_clip {
                return Err(fail("a path painted in /Tx, a clip painted, or no path"));
            }
            let color = if kind == "stroke" { &state.stroke } else { &state.fill };
            let mut words = vec![kind.to_string(), text(&color.0).to_string()];
            words.extend(color.1.iter().map(|v| num(*v)));
            if kind == "stroke" {
                let (dash, phase) = &state.dash;
                words.extend([
                    "w".into(),
                    num(state.w),
                    "cap".into(),
                    state.cap.clone(),
                    "join".into(),
                    state.join.clone(),
                    "dash".into(),
                ]);
                if dash.is_empty() {
                    words.push("none".into());
                }
                words.extend(dash.iter().map(|v| num(*v)));
                words.extend(["phase".into(), num(*phase)]);
            }
            for (seg, args) in &path {
                words.push(text(seg).to_string());
                words.extend(args.iter().map(|v| num(*v)));
            }
            paint.push(words.join(" "));
            path.clear();
        } else if op == b"W" {
            nums(&operands, 0)?;
            pending_clip = true;
        } else if op == b"n" {
            nums(&operands, 0)?;
            if pending_clip {
                if !in_tx || clip.is_some() || path.len() != 1 || path[0].0 != b"re" {
                    return Err(fail("a clip other than one rectangle in /Tx"));
                }
                clip = Some(path[0].1.clone());
            }
            path.clear();
            pending_clip = false;
        } else if op == b"BMC" {
            if operands.len() != 1 || !operands[0].is_bytes(b"Tx") || tx {
                return Err(fail("a marked sequence other than one /Tx"));
            }
            operands.clear();
            tx = true;
            in_tx = true;
        } else if op == b"EMC" {
            nums(&operands, 0)?;
            if !in_tx {
                return Err(fail("`EMC` with no `BMC`"));
            }
            in_tx = false;
        } else if op == b"BT" {
            nums(&operands, 0)?;
            if in_bt || !in_tx {
                return Err(fail("`BT` outside /Tx, or within a text object"));
            }
            (in_bt, x, y) = (true, 0.0, 0.0);
        } else if op == b"ET" {
            nums(&operands, 0)?;
            in_bt = false;
        } else if op == b"Td" {
            if !in_bt {
                return Err(fail("`Td` outside a text object"));
            }
            let d = nums(&operands, 2)?;
            (x, y) = (f32(x + d[0])?, f32(y + d[1])?);
        } else if op == b"Tf" {
            let (Some(Value::Name(name)), Some(Value::Num(s)), 2) = (operands.first(), operands.get(1), operands.len())
            else {
                return Err(fail("`Tf` wants a name and a number"));
            };
            (state.font, state.size) = (Some(name.clone()), Some(f32(*s)?));
        } else if op == b"Tj" {
            let (true, Some(Value::Str(codes)), 1) = (in_bt, operands.first(), operands.len()) else {
                return Err(fail("`Tj` outside a text object, or with no string"));
            };
            if !colors.contains(&state.fill) {
                colors.push(state.fill.clone());
            }
            // A `Tj` before any `Tf` (or after the `Q` that undoes it),
            // which PDFium writes for a box with no room, is shown in no
            // font: `%`, the empty word, at size 0. Python's `size or 0.0`
            // takes -0.0 for 0.0 too.
            let shown_size = state.size.filter(|s| *s != 0.0).unwrap_or(0.0);
            runs.push(format!(
                "font {} size {} at {} {} codes {}",
                esc(state.font.as_deref().unwrap_or(b"")),
                num(shown_size),
                num(x),
                num(y),
                esc(codes)
            ));
        } else {
            return Err(fail(&format!("operator {:?}", text(op))));
        }
        if op != b"BMC" {
            operands.clear();
        }
    }
    if !operands.is_empty() || !saved.is_empty() || in_tx || in_bt || !path.is_empty() {
        return Err(fail("an unfinished stream"));
    }
    let mut words = vec!["paint".to_string()];
    if paint.is_empty() {
        words.push("none".into());
    }
    words.extend(paint);
    if !tx {
        words.extend(["tx".into(), "none".into()]);
        return Ok(words.join(" "));
    }
    words.push("clip".into());
    match clip {
        Some(c) => words.extend(c.iter().map(|v| num(*v))),
        None => words.push("none".into()),
    }
    if runs.is_empty() {
        words.extend(["text".into(), "none".into()]);
        return Ok(words.join(" "));
    }
    if colors.len() != 1 {
        return Err(fail("text in more than one color"));
    }
    let (op, comps) = colors.pop().unwrap();
    words.extend(["color".into(), text(&op).to_string()]);
    words.extend(comps.iter().map(|v| num(*v)));
    words.extend(runs);
    Ok(words.join(" "))
}

#[derive(Clone)]
struct ItemsState {
    fill: Color,
    stroke: Color,
    w: f64,
    dash: (Vec<f64>, f64),
    cap: String,
    join: String,
    ctm: Matrix,
    clips: i64,
    font: Option<Vec<u8>>,
    size: Option<f64>,
}

fn color_words(color: &Color) -> Vec<String> {
    let mut words = vec![text(&color.0).to_string()];
    words.extend(color.1.iter().map(|v| num(*v)));
    words
}

/// Each item in the order the content has it, paths and text in any
/// order, in or out of `/Tx`: a path painted, with its color (and a
/// stroke's width, cap, join and dash) and its segments; `clip` and its
/// segments where a path is made the clip, and `]clip` at the `Q` that ends
/// it; `tx[` and `]tx` where the `/Tx` sequence begins and ends; and
/// `text`, each `Tj` with its own color, its font, size, origin (the `Td`s
/// summed in f32) and codes. A `cm` is applied to what it moves, so every
/// point is the form's own (a rectangle under a turn as its four corners);
/// a stroke's width and a text's size are scaled with it, which only a
/// turn, a move or an even scale may be. `items none` where the content
/// draws nothing. An operator PDFium doesn't write in a button's or a
/// choice's appearance stops the recording.
pub fn items(content: &[u8]) -> Result<String> {
    let fail = |why: &str| -> anyhow::Error {
        let shown = &content[..content.len().min(200)];
        anyhow::anyhow!("forms-ap-all: {why} in {:?}", String::from_utf8_lossy(shown))
    };
    let mut state = ItemsState {
        fill: (b"g".to_vec(), vec![0.0]),
        stroke: (b"G".to_vec(), vec![0.0]),
        w: 1.0,
        dash: (Vec::new(), 0.0),
        cap: "0".into(),
        join: "0".into(),
        ctm: IDENTITY,
        clips: 0,
        font: None,
        size: None,
    };
    let mut saved: Vec<ItemsState> = Vec::new();
    let mut path: Vec<(Vec<u8>, Vec<f64>)> = Vec::new();
    let mut operands: Vec<Value> = Vec::new();
    let mut items: Vec<String> = Vec::new();
    let (mut in_tx, mut in_bt, mut pending_clip) = (false, false, false);
    let (mut x, mut y) = (0f64, 0f64);

    let nums = |operands: &[Value], count: usize| -> Result<Vec<f64>> {
        if operands.len() != count {
            return Err(fail(&format!("{count} numbers wanted")));
        }
        operands
            .iter()
            .map(|v| match v {
                Value::Num(n) => f32(*n),
                _ => Err(fail(&format!("{count} numbers wanted"))),
            })
            .collect()
    };
    // How far the CTM stretches a length: a turn's or an even scale's
    // factor, and nothing else.
    let scale = |ctm: &Matrix| -> Result<f64> {
        let [a, b, c, d, _, _] = *ctm;
        let even = (a - d).abs() < 1e-6 && (b + c).abs() < 1e-6;
        let mirrored = (a + d).abs() < 1e-6 && (b - c).abs() < 1e-6;
        if !(even || mirrored) {
            return Err(fail("a `cm` that isn't a turn, a move or an even scale"));
        }
        f32((a * d - b * c).abs().powf(0.5))
    };
    let segment_words = |path: &[(Vec<u8>, Vec<f64>)], ctm: &Matrix| -> Result<Vec<String>> {
        let mut words = Vec::new();
        for (seg, args) in path {
            if *ctm == IDENTITY {
                words.push(text(seg).to_string());
                words.extend(args.iter().map(|v| num(*v)));
            } else if seg == b"re" {
                let [x0, y0, w, h] = args[..] else { return Err(fail("`re` wants four numbers")) };
                let corners = [(x0, y0), (f32(x0 + w)?, y0), (f32(x0 + w)?, f32(y0 + h)?), (x0, f32(y0 + h)?)];
                for (i, (px, py)) in corners.into_iter().enumerate() {
                    let (mx, my) = mat_apply(ctm, px, py)?;
                    words.extend([if i == 0 { "m" } else { "l" }.to_string(), num(mx), num(my)]);
                }
                words.push("h".into());
            } else {
                words.push(text(seg).to_string());
                for pair in args.chunks(2) {
                    let [px, py] = pair[..] else { return Err(fail("a point of one number")) };
                    let (mx, my) = mat_apply(ctm, px, py)?;
                    words.extend([num(mx), num(my)]);
                }
            }
        }
        Ok(words)
    };

    for token in content_tokens(content)? {
        let op = match token {
            Value::Op(op) => op,
            other => {
                operands.push(other);
                continue;
            }
        };
        let op = op.as_slice();
        if op == b"q" {
            nums(&operands, 0)?;
            saved.push(state.clone());
        } else if op == b"Q" {
            nums(&operands, 0)?;
            if saved.is_empty() {
                return Err(fail("`Q` with no `q`"));
            }
            if in_bt {
                return Err(fail("`Q` in a text object"));
            }
            let clips = state.clips;
            state = saved.pop().expect("saved isn't empty");
            for _ in state.clips..clips {
                items.push("]clip".into());
            }
        } else if op == b"cm" {
            let m = nums(&operands, 6)?;
            state.ctm = mat_mul(&[m[0], m[1], m[2], m[3], m[4], m[5]], &state.ctm)?;
        } else if let Some(n) = color_count(op) {
            let color = (op.to_vec(), nums(&operands, n)?);
            if op.iter().any(u8::is_ascii_lowercase) && !op.iter().any(u8::is_ascii_uppercase) {
                state.fill = color;
            } else {
                state.stroke = color;
            }
        } else if op == b"w" {
            state.w = nums(&operands, 1)?[0];
        } else if op == b"J" {
            state.cap = line_style(nums(&operands, 1)?[0]);
        } else if op == b"j" {
            state.join = line_style(nums(&operands, 1)?[0]);
        } else if op == b"d" {
            let (Some(Value::Array(dash)), Some(Value::Num(phase)), 2) =
                (operands.first(), operands.get(1), operands.len())
            else {
                return Err(fail("`d` wants an array and a number"));
            };
            let dash = dash
                .iter()
                .map(|v| match v {
                    Value::Num(n) => f32(*n),
                    _ => Err(fail("a dash that isn't a number")),
                })
                .collect::<Result<Vec<_>>>()?;
            state.dash = (dash, f32(*phase)?);
        } else if let Some(n) = segment_count(op) {
            if in_bt {
                return Err(fail("a path in a text object"));
            }
            path.push((op.to_vec(), nums(&operands, n)?));
        } else if let Some(kind) = paint_kind(op) {
            nums(&operands, 0)?;
            if path.is_empty() || pending_clip {
                return Err(fail("a clip painted, or no path"));
            }
            let mut words = vec![kind.to_string()];
            words.extend(color_words(if kind == "stroke" { &state.stroke } else { &state.fill }));
            if kind == "stroke" {
                let k = scale(&state.ctm)?;
                let (dash, phase) = &state.dash;
                words.extend([
                    "w".into(),
                    num(f32(state.w * k)?),
                    "cap".into(),
                    state.cap.clone(),
                    "join".into(),
                    state.join.clone(),
                    "dash".into(),
                ]);
                if dash.is_empty() {
                    words.push("none".into());
                }
                for v in dash {
                    words.push(num(f32(v * k)?));
                }
                words.extend(["phase".into(), num(f32(phase * k)?)]);
            }
            items.extend(words);
            items.extend(segment_words(&path, &state.ctm)?);
            path.clear();
        } else if op == b"W" {
            nums(&operands, 0)?;
            pending_clip = true;
        } else if op == b"n" {
            nums(&operands, 0)?;
            if pending_clip {
                if path.is_empty() {
                    return Err(fail("a clip of no path"));
                }
                items.push("clip".into());
                items.extend(segment_words(&path, &state.ctm)?);
                state.clips += 1;
            }
            path.clear();
            pending_clip = false;
        } else if op == b"BMC" {
            if operands.len() != 1 || !operands[0].is_bytes(b"Tx") || in_tx {
                return Err(fail("a marked sequence other than one /Tx at a time"));
            }
            operands.clear();
            in_tx = true;
            items.push("tx[".into());
        } else if op == b"EMC" {
            nums(&operands, 0)?;
            if !in_tx {
                return Err(fail("`EMC` with no `BMC`"));
            }
            in_tx = false;
            items.push("]tx".into());
        } else if op == b"BT" {
            nums(&operands, 0)?;
            if in_bt || !path.is_empty() {
                return Err(fail("`BT` within a text object or a path"));
            }
            (in_bt, x, y) = (true, 0.0, 0.0);
        } else if op == b"ET" {
            nums(&operands, 0)?;
            if !in_bt {
                return Err(fail("`ET` with no `BT`"));
            }
            in_bt = false;
        } else if op == b"Td" {
            if !in_bt {
                return Err(fail("`Td` outside a text object"));
            }
            let d = nums(&operands, 2)?;
            (x, y) = (f32(x + d[0])?, f32(y + d[1])?);
        } else if op == b"Tf" {
            let (Some(Value::Name(name)), Some(Value::Num(s)), 2) = (operands.first(), operands.get(1), operands.len())
            else {
                return Err(fail("`Tf` wants a name and a number"));
            };
            (state.font, state.size) = (Some(name.clone()), Some(f32(*s)?));
        } else if op == b"Tj" {
            let (true, Some(Value::Str(codes)), 1) = (in_bt, operands.first(), operands.len()) else {
                return Err(fail("`Tj` outside a text object, or with no string"));
            };
            let at = if state.ctm == IDENTITY { (x, y) } else { mat_apply(&state.ctm, x, y)? };
            // Python's `size or 0.0`: none, 0 and -0 are 0.
            let mut size = state.size.filter(|s| *s != 0.0).unwrap_or(0.0);
            if state.ctm != IDENTITY {
                size = f32(size * scale(&state.ctm)?)?;
            }
            // A `Tj` before any `Tf` is shown in no font: `%`, the empty
            // word, at size 0, as `record` writes it.
            items.push("text".into());
            items.extend(color_words(&state.fill));
            items.extend([
                "font".into(),
                esc(state.font.as_deref().unwrap_or(b"")),
                "size".into(),
                num(size),
                "at".into(),
                num(at.0),
                num(at.1),
                "codes".into(),
                esc(codes),
            ]);
        } else {
            return Err(fail(&format!("operator {:?}", text(op))));
        }
        if op != b"BMC" {
            operands.clear();
        }
    }
    if !operands.is_empty() || !saved.is_empty() || in_tx || in_bt || !path.is_empty() || pending_clip {
        return Err(fail("an unfinished stream"));
    }
    let mut words = vec!["items".to_string()];
    if items.is_empty() {
        words.push("none".into());
    }
    words.extend(items);
    Ok(words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cap or join as FPDFPageObj_GetLineCap and _GetLineJoin gave it in
    /// a direct call of chromium/8152, for the same operand.
    #[test]
    fn a_line_style_is_the_one_pdfium_holds() {
        for (word, want) in [
            ("0", "0"),
            ("2", "2"),
            ("1.7", "1"),
            ("-0.5", "0"),
            ("-0.9", "0"),
            ("-1.9", "255"),
            ("-1", "255"),
            ("255.9", "255"),
            ("256", "0"),
            ("300", "44"),
            ("16777217", "0"),
            ("2147483520", "128"),
            ("2147483583", "128"),
            ("2147483584", "0"),
            ("2147483647", "0"),
            ("+2147483647", "0"),
            ("-2147483520", "128"),
            ("-2147483647", "0"),
            ("-2147483648", "0"),
            ("-2147483649", "0"),
            ("3000000000", "0"),
            ("3000000000.5", "0"),
            ("4294967295", "0"),
            ("4294967296", "0"),
            ("99999999999", "0"),
        ] {
            let content = format!("{word} J {word} j 0 0 m 1 1 l S");
            let stroke = format!("stroke G 0 w 1 cap {want} join {want} dash none phase 0 m 0 0 l 1 1");
            assert_eq!(record(content.as_bytes()).unwrap(), format!("paint {stroke} tx none"), "{word}");
            assert_eq!(items(content.as_bytes()).unwrap(), format!("items {stroke}"), "{word}");
        }
    }

    /// `Q` restores the text font and size `q` saved, with the rest of the
    /// graphics state: a `Tj` after it is shown in no font, as PDFium draws
    /// no text for one.
    #[test]
    fn q_saves_the_font() {
        let content = b"/Tx BMC q BT /Helv 5 Tf ET Q BT 0 g 2 3 Td (Hi) Tj ET EMC";
        assert_eq!(record(content).unwrap(), "paint none clip none color g 0 font % size 0 at 2 3 codes Hi");
        assert_eq!(items(content).unwrap(), "items tx[ text g 0 font % size 0 at 2 3 codes Hi ]tx");
        let kept = b"/Tx BMC BT /Helv 5 Tf ET BT 0 g 2 3 Td (Hi) Tj ET EMC";
        assert_eq!(record(kept).unwrap(), "paint none clip none color g 0 font Helv size 5 at 2 3 codes Hi");
    }
}
