//! A made appearance's content as the `forms-ap` record's words from
//! `paint` on, as pdfium.py's `ap_record` writes them.

use anyhow::{Result, bail};

use crate::fmt::{esc, f32, num};
use crate::saved::{Value, content_tokens};

type Color = (Vec<u8>, Vec<f64>);

#[derive(Clone)]
struct State {
    fill: Color,
    stroke: Color,
    w: f64,
    dash: (Vec<f64>, f64),
    cap: i64,
    join: i64,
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

/// Python's `int(x)` of a float: toward zero, refusing NaN and infinity.
fn int(x: f64) -> Result<i64> {
    if !x.is_finite() {
        bail!("cannot convert float {x} to integer");
    }
    Ok(x.trunc() as i64)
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
        cap: 0,
        join: 0,
    };
    let mut saved: Vec<State> = Vec::new();
    // Each segment's operator and its numbers.
    let mut path: Vec<(Vec<u8>, Vec<f64>)> = Vec::new();
    let mut operands: Vec<Value> = Vec::new();
    let (mut paint, mut runs, mut colors): (Vec<String>, Vec<String>, Vec<Color>) =
        (Vec::new(), Vec::new(), Vec::new());
    let mut clip: Option<Vec<f64>> = None;
    let (mut tx, mut in_tx, mut in_bt, mut pending_clip) = (false, false, false, false);
    let (mut font, mut size): (Option<Vec<u8>>, Option<f64>) = (None, None);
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
            state.cap = int(nums(&operands, 1)?[0])?;
        } else if op == b"j" {
            state.join = int(nums(&operands, 1)?[0])?;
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
                    state.cap.to_string(),
                    "join".into(),
                    state.join.to_string(),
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
            (font, size) = (Some(name.clone()), Some(f32(*s)?));
        } else if op == b"Tj" {
            let (true, Some(Value::Str(codes)), 1) = (in_bt, operands.first(), operands.len()) else {
                return Err(fail("`Tj` outside a text object, or with no string"));
            };
            if !colors.contains(&state.fill) {
                colors.push(state.fill.clone());
            }
            // A `Tj` before any `Tf`, which PDFium writes for a box with no
            // room, is shown in no font: `%`, the empty word, at size 0.
            // Python's `size or 0.0` takes -0.0 for 0.0 too.
            let shown_size = size.filter(|s| *s != 0.0).unwrap_or(0.0);
            runs.push(format!(
                "font {} size {} at {} {} codes {}",
                esc(font.as_deref().unwrap_or(b"")),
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
