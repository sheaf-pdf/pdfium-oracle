//! An appearance's content as the record's words: from `paint` on for
//! `forms-ap`, and from `items` on for `forms-ap-all`. Every number is the
//! word the content writes, never a value read from it: how PDFium reads a
//! number's word (a spelling such as `1.2.3`, an integer past its C type, a
//! line cap's or join's byte) is PDFium's to say, and it differs from build
//! to build.

use anyhow::Result;

use crate::fmt::esc;
use crate::saved::{Value, content_tokens};

/// A color as it is held: its operator and its operands' words.
type Written = (Vec<u8>, Vec<String>);

/// The graphics state `q` saves and `Q` restores, the text font and size
/// among it (PDFium's CPDF_AllStates), each number its word.
#[derive(Clone)]
struct State {
    fill: Written,
    stroke: Written,
    w: String,
    dash: (Vec<String>, String),
    cap: String,
    join: String,
    font: Option<Vec<u8>>,
    size: Option<String>,
}

impl Default for State {
    /// PDFium's state where the content sets none: `g 0`, `G 0`, `w 1`,
    /// `cap 0`, `join 0`, `dash none phase 0`, and no font or size.
    fn default() -> Self {
        State {
            fill: (b"g".to_vec(), vec!["0".into()]),
            stroke: (b"G".to_vec(), vec!["0".into()]),
            w: "1".into(),
            dash: (Vec::new(), "0".into()),
            cap: "0".into(),
            join: "0".into(),
            font: None,
            size: None,
        }
    }
}

/// `count` operands' words, or None where there are more or fewer, or one
/// isn't a number.
fn number_words(operands: &[Value], count: usize) -> Option<Vec<String>> {
    if operands.len() != count {
        return None;
    }
    operands.iter().map(|v| if let Value::Num(_, word) = v { Some(esc(word)) } else { None }).collect()
}

/// A paint's words after its kind: the color, then a stroke's width, cap,
/// join, dash and phase.
fn paint_words(kind: &str, state: &State) -> Vec<String> {
    let color = if kind == "stroke" { &state.stroke } else { &state.fill };
    let mut out = vec![kind.to_string(), text(&color.0).to_string()];
    out.extend(color.1.iter().cloned());
    if kind == "stroke" {
        let (dash, phase) = &state.dash;
        out.extend([
            "w".into(),
            state.w.clone(),
            "cap".into(),
            state.cap.clone(),
            "join".into(),
            state.join.clone(),
            "dash".into(),
        ]);
        if dash.is_empty() {
            out.push("none".into());
        }
        out.extend(dash.iter().cloned());
        out.extend(["phase".into(), phase.clone()]);
    }
    out
}

/// A `Tj`'s words after its color: its font, size (`font % size %` before
/// any `Tf`), `bt` where it is its text object's first (whose `Td`s move
/// from the origin, where `BT` puts the text matrix), the `Td`s since the
/// text object began or the `Tj` before it, and its codes.
fn run_words(state: &State, moves: &mut Vec<String>, codes: &[u8]) -> Vec<String> {
    let mut run = vec![
        "font".to_string(),
        esc(state.font.as_deref().unwrap_or(b"")),
        "size".into(),
        state.size.clone().unwrap_or_else(|| esc(b"")),
    ];
    run.append(moves);
    run.extend(["codes".into(), esc(codes)]);
    run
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

fn text(op: &[u8]) -> &str {
    std::str::from_utf8(op).unwrap_or("?")
}

/// Each path painted before `/Tx BMC`, in order, with its color (and a
/// stroke's width, cap, join and dash) and its segments; then `tx none`
/// where there is no `/Tx BMC`, or the clip in it and its text, each `Tj`
/// by its font, size, `bt` where it is its text object's first, the `Td`s
/// since the text object began or the `Tj` before it (`td X Y` each), and
/// codes. Every number is the word the
/// content writes, never a value read from it: how a number's word is read
/// is PDFium's to say, and it differs from build to build. A state never
/// set is PDFium's default (`g 0`, `G 0`, `w 1`, `cap 0`, `join 0`, `dash
/// none phase 0`), and a `Tj` before any `Tf` is in no font at no size
/// (`font % size %`). An operator PDFium doesn't write in a text field's
/// appearance stops the recording.
pub fn record(content: &[u8]) -> Result<String> {
    let fail = |why: &str| -> anyhow::Error {
        let shown = &content[..content.len().min(200)];
        anyhow::anyhow!("forms-ap: {why} in {:?}", String::from_utf8_lossy(shown))
    };
    let mut state = State::default();
    let mut saved: Vec<State> = Vec::new();
    // Each segment's operator and its numbers' words.
    let mut path: Vec<(Vec<u8>, Vec<String>)> = Vec::new();
    let mut operands: Vec<Value> = Vec::new();
    let (mut paint, mut runs, mut colors): (Vec<String>, Vec<String>, Vec<Written>) =
        (Vec::new(), Vec::new(), Vec::new());
    let mut clip: Option<Vec<String>> = None;
    let (mut tx, mut in_tx, mut in_bt, mut pending_clip) = (false, false, false, false);
    // `bt` where no `Tj` has been shown since the text object began, and the
    // `Td`s since it began or the last `Tj`.
    let mut moves: Vec<String> = Vec::new();

    let words = |operands: &[Value], count: usize| -> Result<Vec<String>> {
        number_words(operands, count).ok_or_else(|| fail(&format!("{count} numbers wanted")))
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
            words(&operands, 0)?;
            saved.push(state.clone());
        } else if op == b"Q" {
            words(&operands, 0)?;
            state = saved.pop().ok_or_else(|| fail("`Q` with no `q`"))?;
        } else if let Some(n) = color_count(op) {
            let color = (op.to_vec(), words(&operands, n)?);
            // `op.islower()`: g, rg and k set the fill.
            if op.iter().any(u8::is_ascii_lowercase) && !op.iter().any(u8::is_ascii_uppercase) {
                state.fill = color;
            } else {
                state.stroke = color;
            }
        } else if op == b"w" {
            state.w = words(&operands, 1)?.remove(0);
        } else if op == b"J" {
            state.cap = words(&operands, 1)?.remove(0);
        } else if op == b"j" {
            state.join = words(&operands, 1)?.remove(0);
        } else if op == b"d" {
            let (Some(Value::Array(dash)), Some(Value::Num(_, phase)), 2) =
                (operands.first(), operands.get(1), operands.len())
            else {
                return Err(fail("`d` wants an array and a number"));
            };
            let dash = number_words(dash, dash.len()).ok_or_else(|| fail("a dash that isn't a number"))?;
            state.dash = (dash, esc(phase));
        } else if let Some(n) = segment_count(op) {
            if in_bt {
                return Err(fail("a path in a text object"));
            }
            path.push((op.to_vec(), words(&operands, n)?));
        } else if let Some(kind) = paint_kind(op) {
            words(&operands, 0)?;
            if tx || path.is_empty() || pending_clip {
                return Err(fail("a path painted in /Tx, a clip painted, or no path"));
            }
            let mut out = paint_words(kind, &state);
            for (seg, args) in &path {
                out.push(text(seg).to_string());
                out.extend(args.iter().cloned());
            }
            paint.push(out.join(" "));
            path.clear();
        } else if op == b"W" {
            words(&operands, 0)?;
            pending_clip = true;
        } else if op == b"n" {
            words(&operands, 0)?;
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
            words(&operands, 0)?;
            if !in_tx {
                return Err(fail("`EMC` with no `BMC`"));
            }
            in_tx = false;
        } else if op == b"BT" {
            words(&operands, 0)?;
            if in_bt || !in_tx {
                return Err(fail("`BT` outside /Tx, or within a text object"));
            }
            in_bt = true;
            moves = vec!["bt".into()];
        } else if op == b"ET" {
            words(&operands, 0)?;
            in_bt = false;
        } else if op == b"Td" {
            if !in_bt {
                return Err(fail("`Td` outside a text object"));
            }
            moves.push("td".into());
            moves.extend(words(&operands, 2)?);
        } else if op == b"Tf" {
            let (Some(Value::Name(name)), Some(Value::Num(_, size)), 2) =
                (operands.first(), operands.get(1), operands.len())
            else {
                return Err(fail("`Tf` wants a name and a number"));
            };
            (state.font, state.size) = (Some(name.clone()), Some(esc(size)));
        } else if op == b"Tj" {
            let (true, Some(Value::Str(codes)), 1) = (in_bt, operands.first(), operands.len()) else {
                return Err(fail("`Tj` outside a text object, or with no string"));
            };
            if !colors.contains(&state.fill) {
                colors.push(state.fill.clone());
            }
            runs.push(run_words(&state, &mut moves, codes).join(" "));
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
    let mut out = vec!["paint".to_string()];
    if paint.is_empty() {
        out.push("none".into());
    }
    out.extend(paint);
    if !tx {
        out.extend(["tx".into(), "none".into()]);
        return Ok(out.join(" "));
    }
    out.push("clip".into());
    match clip {
        Some(c) => out.extend(c),
        None => out.push("none".into()),
    }
    if runs.is_empty() {
        out.extend(["text".into(), "none".into()]);
        return Ok(out.join(" "));
    }
    if colors.len() != 1 {
        return Err(fail("text in more than one color"));
    }
    let (op, comps) = colors.pop().unwrap();
    out.extend(["color".into(), text(&op).to_string()]);
    out.extend(comps);
    out.extend(runs);
    Ok(out.join(" "))
}

/// The graphics state `items` keeps: `record`'s, and how many `cm`s and
/// clips it holds, so that a `Q` says which of them it ends.
#[derive(Clone, Default)]
struct ItemsState {
    held: State,
    cms: usize,
    clips: usize,
}

/// Each item in the order the content has it, paths and text in any
/// order, in or out of `/Tx`: a path painted, with its color (and a
/// stroke's width, cap, join and dash) and its segments; `clip` and its
/// segments where a path is made the clip, and `]clip` at the `Q` that ends
/// it; `cm` and its six numbers, and `]cm` at the `Q` that ends it; `tx[`
/// and `]tx` where the `/Tx` sequence begins and ends; and `text`, each
/// `Tj` with its own color, its font, size, `bt` where it is its text
/// object's first, the `Td`s since the text object began or the `Tj` before
/// it (`td X Y` each), and codes. Every number is
/// the word the content writes, never a value read from it, and no `cm` is
/// applied: how a number's word is read is PDFium's to say, and it differs
/// from build to build. A state never set is PDFium's default, and a `Tj`
/// before any `Tf` is `font % size %`, as in `record`. `items none` where
/// the content draws nothing. An operator PDFium doesn't write in a
/// button's or a choice's appearance stops the recording.
pub fn items(content: &[u8]) -> Result<String> {
    let fail = |why: &str| -> anyhow::Error {
        let shown = &content[..content.len().min(200)];
        anyhow::anyhow!("forms-ap-all: {why} in {:?}", String::from_utf8_lossy(shown))
    };
    let mut state = ItemsState::default();
    let mut saved: Vec<ItemsState> = Vec::new();
    // Each segment's operator and its numbers' words.
    let mut path: Vec<(Vec<u8>, Vec<String>)> = Vec::new();
    let mut operands: Vec<Value> = Vec::new();
    let mut items: Vec<String> = Vec::new();
    let (mut in_tx, mut in_bt, mut pending_clip) = (false, false, false);
    // `bt` where no `Tj` has been shown since the text object began, and the
    // `Td`s since it began or the last `Tj`.
    let mut moves: Vec<String> = Vec::new();

    let words = |operands: &[Value], count: usize| -> Result<Vec<String>> {
        number_words(operands, count).ok_or_else(|| fail(&format!("{count} numbers wanted")))
    };
    let segment_words = |path: &[(Vec<u8>, Vec<String>)]| -> Vec<String> {
        let mut words = Vec::new();
        for (seg, args) in path {
            words.push(text(seg).to_string());
            words.extend(args.iter().cloned());
        }
        words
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
            words(&operands, 0)?;
            saved.push(state.clone());
        } else if op == b"Q" {
            words(&operands, 0)?;
            if saved.is_empty() {
                return Err(fail("`Q` with no `q`"));
            }
            if in_bt {
                return Err(fail("`Q` in a text object"));
            }
            let ended = std::mem::replace(&mut state, saved.pop().expect("saved isn't empty"));
            for _ in state.clips..ended.clips {
                items.push("]clip".into());
            }
            for _ in state.cms..ended.cms {
                items.push("]cm".into());
            }
        } else if op == b"cm" {
            items.push("cm".into());
            items.extend(words(&operands, 6)?);
            state.cms += 1;
        } else if let Some(n) = color_count(op) {
            let color = (op.to_vec(), words(&operands, n)?);
            if op.iter().any(u8::is_ascii_lowercase) && !op.iter().any(u8::is_ascii_uppercase) {
                state.held.fill = color;
            } else {
                state.held.stroke = color;
            }
        } else if op == b"w" {
            state.held.w = words(&operands, 1)?.remove(0);
        } else if op == b"J" {
            state.held.cap = words(&operands, 1)?.remove(0);
        } else if op == b"j" {
            state.held.join = words(&operands, 1)?.remove(0);
        } else if op == b"d" {
            let (Some(Value::Array(dash)), Some(Value::Num(_, phase)), 2) =
                (operands.first(), operands.get(1), operands.len())
            else {
                return Err(fail("`d` wants an array and a number"));
            };
            let dash = number_words(dash, dash.len()).ok_or_else(|| fail("a dash that isn't a number"))?;
            state.held.dash = (dash, esc(phase));
        } else if let Some(n) = segment_count(op) {
            if in_bt {
                return Err(fail("a path in a text object"));
            }
            path.push((op.to_vec(), words(&operands, n)?));
        } else if let Some(kind) = paint_kind(op) {
            words(&operands, 0)?;
            if path.is_empty() || pending_clip {
                return Err(fail("a clip painted, or no path"));
            }
            items.extend(paint_words(kind, &state.held));
            items.extend(segment_words(&path));
            path.clear();
        } else if op == b"W" {
            words(&operands, 0)?;
            pending_clip = true;
        } else if op == b"n" {
            words(&operands, 0)?;
            if pending_clip {
                if path.is_empty() {
                    return Err(fail("a clip of no path"));
                }
                items.push("clip".into());
                items.extend(segment_words(&path));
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
            words(&operands, 0)?;
            if !in_tx {
                return Err(fail("`EMC` with no `BMC`"));
            }
            in_tx = false;
            items.push("]tx".into());
        } else if op == b"BT" {
            words(&operands, 0)?;
            if in_bt || !path.is_empty() {
                return Err(fail("`BT` within a text object or a path"));
            }
            in_bt = true;
            moves = vec!["bt".into()];
        } else if op == b"ET" {
            words(&operands, 0)?;
            if !in_bt {
                return Err(fail("`ET` with no `BT`"));
            }
            in_bt = false;
        } else if op == b"Td" {
            if !in_bt {
                return Err(fail("`Td` outside a text object"));
            }
            moves.push("td".into());
            moves.extend(words(&operands, 2)?);
        } else if op == b"Tf" {
            let (Some(Value::Name(name)), Some(Value::Num(_, size)), 2) =
                (operands.first(), operands.get(1), operands.len())
            else {
                return Err(fail("`Tf` wants a name and a number"));
            };
            (state.held.font, state.held.size) = (Some(name.clone()), Some(esc(size)));
        } else if op == b"Tj" {
            let (true, Some(Value::Str(codes)), 1) = (in_bt, operands.first(), operands.len()) else {
                return Err(fail("`Tj` outside a text object, or with no string"));
            };
            items.push("text".into());
            items.push(text(&state.held.fill.0).to_string());
            items.extend(state.held.fill.1.iter().cloned());
            items.extend(run_words(&state.held, &mut moves, codes));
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

    /// Both kinds write a cap's or join's word, whatever PDFium holds of it.
    /// Beside each word is the cap FPDFPageObj_GetLineCap and _GetLineJoin
    /// gave for it in a direct call of chromium/8152 (toward zero, its low
    /// eight bits; 0 past a C `int`), which a reader of the record works out
    /// as its own build does.
    #[test]
    fn a_line_style_is_its_word() {
        for (word, _held) in [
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
            let written = format!("stroke G 0 w 1 cap {word} join {word} dash none phase 0 m 0 0 l 1 1");
            assert_eq!(items(content.as_bytes()).unwrap(), format!("items {written}"), "{word}");
            assert_eq!(record(content.as_bytes()).unwrap(), format!("paint {written} tx none"), "{word}");
        }
    }

    /// `forms-ap` writes every number as the content writes it: never a
    /// value read from it, so no spelling and no number past its C type is
    /// read as some build of PDFium would read it. Each `Tj` has the `Td`s
    /// since the text object began (`bt` first) or the `Tj` before it, none
    /// or several.
    #[test]
    fn record_writes_each_numbers_word() {
        let content = b"q 0.90 g 0 0 100 20.0 re f Q q 0 G 3000000000 w +.5 J 2 j [3 3.0] 0 d \
            0 0 m 5- 5 l S Q /Tx BMC q 1 1 98 18 re W n BT 0.0 g 1 55.788 Td /Cour 4 Tf (AB) Tj \
            0 -4.2039986 Td (C) Tj (D) Tj 1 2 Td 3 4 Td /Cour 99999999999 Tf (E) Tj ET Q EMC";
        assert_eq!(
            record(content).unwrap(),
            "paint fill g 0.90 re 0 0 100 20.0 stroke G 0 w 3000000000 cap +.5 join 2 dash 3 3.0 phase 0 \
             m 0 0 l 5- 5 clip 1 1 98 18 color g 0.0 font Cour size 4 bt td 1 55.788 codes AB \
             font Cour size 4 td 0 -4.2039986 codes C font Cour size 4 codes D \
             font Cour size 99999999999 td 1 2 td 3 4 codes E"
        );
    }

    /// `Q` restores the text font and size `q` saved, with the rest of the
    /// graphics state: a `Tj` after it is shown in no font, as PDFium draws
    /// no text for one.
    #[test]
    fn q_saves_the_font() {
        let content = b"/Tx BMC q BT /Helv 5 Tf ET Q BT 0 g 2 3 Td (Hi) Tj ET EMC";
        assert_eq!(record(content).unwrap(), "paint none clip none color g 0 font % size % bt td 2 3 codes Hi");
        assert_eq!(items(content).unwrap(), "items tx[ text g 0 font % size % bt td 2 3 codes Hi ]tx");
        let kept = b"/Tx BMC BT /Helv 5 Tf ET BT 0 g 2 3 Td (Hi) Tj ET EMC";
        assert_eq!(record(kept).unwrap(), "paint none clip none color g 0 font Helv size 5 bt td 2 3 codes Hi");
    }

    /// `forms-ap-all` writes every number as the content writes it, and
    /// each `cm` where the content has it, not applied, with `]cm` at the
    /// `Q` that ends it as `]clip` is at the one that ends a clip. A text
    /// object's first `Tj` has `bt`, as its `Td`s move from the origin.
    #[test]
    fn items_writes_each_numbers_word_and_each_cm() {
        let content = b"q 0 1 -1 0 14 0 cm 0.50 g 0 0 14 14.0 re f 3000000000 w -1 J +.5 j [2 2.0] 0 d \
            1 1 m 13 13 l S q 1 1 12 12 re W n /Tx BMC BT 0 g 1 2 Td /Helv 1.2.3 Tf (A) Tj 0 -4.20 Td \
            (B) Tj ET BT 5 6 Td (C) Tj ET EMC Q Q 0 0 m 1 1 l S";
        assert_eq!(
            items(content).unwrap(),
            "items cm 0 1 -1 0 14 0 fill g 0.50 re 0 0 14 14.0 \
             stroke G 0 w 3000000000 cap -1 join +.5 dash 2 2.0 phase 0 m 1 1 l 13 13 \
             clip re 1 1 12 12 tx[ text g 0 font Helv size 1.2.3 bt td 1 2 codes A \
             text g 0 font Helv size 1.2.3 td 0 -4.20 codes B text g 0 font Helv size 1.2.3 bt td 5 6 codes C \
             ]tx ]clip ]cm \
             stroke G 0 w 1 cap 0 join 0 dash none phase 0 m 0 0 l 1 1"
        );
    }
}
