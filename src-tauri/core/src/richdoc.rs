//! Reads the note format (`src/lib/richdoc.ts`, and RichDoc.kt on Android) as far as telling whether two versions of a
//! note look the same.

use serde_json::Value;

pub(crate) const UNCHECKED: &str = "☐ ";
pub(crate) const CHECKED: &str = "☑ ";
/// Android's stand-in for a table or drawing in the plain text.
const EMBED_CHAR: char = '\u{FFFC}';
const MAX_INDENT: i64 = 4;
const STYLE_BITS: i64 = 0xf;
const COLOR_SHIFT: i64 = 4;
const PALETTE_COLORS: i64 = 6;
const CUSTOM_COLOR: i64 = 1 << 24;

const STYLES: [&str; 5] = ["title", "heading", "subheading", "body", "mono"];
const LISTS: [&str; 3] = ["bullet", "dash", "number"];
const TOOLS: [&str; 2] = ["pen", "marker"];
const INKS: [&str; 4] = ["accent", "ink", "red", "green"];

#[derive(Debug, Clone, PartialEq)]
struct Stroke {
    tool: &'static str,
    color: &'static str,
    width: f32,
    points: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq)]
enum Embed {
    Table(Vec<Vec<String>>),
    Drawing { aspect: f32, strokes: Vec<Stroke> },
}

/// `text` is in UTF-16 units, which is what `marks` has a code for each of.
#[derive(Debug, Clone, Default, PartialEq)]
struct Line {
    text: Vec<u16>,
    marks: Vec<i64>,
    style: Option<&'static str>,
    list: Option<&'static str>,
    check: Option<bool>,
    quote: bool,
    indent: i64,
    embed: Option<Embed>,
}

impl Line {
    fn plain(text: &str) -> Line {
        let (text, check) = match (text.strip_prefix(UNCHECKED), text.strip_prefix(CHECKED)) {
            (Some(rest), _) => (rest, Some(false)),
            (_, Some(rest)) => (rest, Some(true)),
            _ => (text, None),
        };
        let text: Vec<u16> = text.encode_utf16().collect();
        Line { marks: vec![0; text.len()], text, check, ..Default::default() }
    }

    fn embed(embed: Embed) -> Line {
        Line { embed: Some(embed), ..Default::default() }
    }

    fn is_blank_end(&self) -> bool {
        self.embed.is_none() && self.text.is_empty() && self.list.is_none() && self.check.is_none()
    }
}

fn one_of(all: &[&'static str], value: Option<&Value>) -> Option<&'static str> {
    let name = value?.as_str()?;
    all.iter().find(|x| **x == name).copied()
}

fn string(value: Option<&Value>, fallback: &str) -> String {
    match value {
        None => fallback.into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn int(value: Option<&Value>) -> i64 {
    value.and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))).unwrap_or(0)
}

fn valid_color(color: i64) -> i64 {
    if color > 0 && color & CUSTOM_COLOR != 0 { CUSTOM_COLOR | (color & 0xff_ffff) } else { color.clamp(0, PALETTE_COLORS - 1) }
}

fn apply_runs(runs: Option<&Value>, codes: &mut [i64], apply: impl Fn(i64, i64) -> i64) {
    for run in runs.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_array) {
        let end_of_line = codes.len() as i64;
        let start = int(run.first()).clamp(0, end_of_line);
        let end = int(run.get(1)).clamp(start, end_of_line);
        for code in &mut codes[start as usize..end as usize] {
            *code = apply(*code, int(run.get(2)));
        }
    }
}

fn text_line(block: &Value) -> Line {
    let text: Vec<u16> = string(block.get("text"), "").replace('\n', " ").replace(EMBED_CHAR, "").encode_utf16().collect();
    let mut marks = vec![0; text.len()];
    apply_runs(block.get("marks"), &mut marks, |code, v| code | (v & STYLE_BITS));
    apply_runs(block.get("colors"), &mut marks, |code, v| (code & STYLE_BITS) | (valid_color(v) << COLOR_SHIFT));
    let list = one_of(&LISTS, block.get("list"));
    Line {
        text,
        marks,
        style: one_of(&STYLES, block.get("style")),
        list,
        check: block.get("check").filter(|_| list.is_none()).map(|c| c.as_bool().unwrap_or(false)),
        quote: block.get("quote").and_then(Value::as_bool).unwrap_or(false),
        indent: int(block.get("indent")).clamp(0, MAX_INDENT),
        embed: None,
    }
}

fn table(block: &Value) -> Option<Embed> {
    let mut rows: Vec<Vec<String>> = block
        .get("rows")?
        .as_array()?
        .iter()
        .filter_map(Value::as_array)
        .map(|row| row.iter().map(|cell| string(Some(cell), "").replace('\n', " ")).collect())
        .collect();
    let columns = rows.iter().map(Vec::len).max().filter(|c| *c > 0)?;
    rows.iter_mut().for_each(|row| row.resize(columns, String::new()));
    Some(Embed::Table(rows))
}

fn stroke(value: &Value) -> Option<Stroke> {
    let points = value.get("points")?.as_array()?;
    let points: Vec<f32> = points[..points.len() / 2 * 2].iter().map(|p| p.as_f64().map(|p| p as f32)).collect::<Option<_>>()?;
    if points.is_empty() {
        return None;
    }
    Some(Stroke {
        tool: one_of(&TOOLS, value.get("tool")).unwrap_or("pen"),
        color: one_of(&INKS, value.get("color")).unwrap_or("ink"),
        width: value.get("width").and_then(Value::as_f64).map(|w| w as f32).filter(|w| *w > 0.0).unwrap_or(0.01),
        points,
    })
}

fn drawing(block: &Value) -> Embed {
    let aspect = block.get("aspect").and_then(Value::as_f64).map(|a| a as f32).filter(|a| *a > 0.0).map_or(0.6, |a| a.clamp(0.1, 4.0));
    let strokes = block.get("strokes").and_then(Value::as_array).into_iter().flatten().filter_map(stroke).collect();
    Embed::Drawing { aspect, strokes }
}

/// None when `json` isn't a doc this version can read.
fn parse(json: &str) -> Option<Vec<Line>> {
    let root: Value = serde_json::from_str(json).ok()?;
    let blocks = root.get("blocks")?.as_array()?;
    if !blocks.iter().all(Value::is_object) {
        return None;
    }
    let line = |block: &Value| match string(block.get("type"), "text").as_str() {
        "text" => Some(text_line(block)),
        "table" => table(block).map(Line::embed),
        "drawing" => Some(Line::embed(drawing(block))),
        _ => None,
    };
    Some(blocks.iter().filter_map(line).collect())
}

/// What Kotlin's `trimEnd` takes off, so both apps agree on which ends are blank.
fn is_space(unit: u16) -> bool {
    char::from_u32(unit.into()).is_some_and(|c| (c.is_whitespace() && c != '\u{85}') || ('\u{1c}'..='\u{1f}').contains(&c))
}

fn shown_lines(body: &str, doc: Option<&str>) -> Vec<Line> {
    let mut lines = doc.and_then(parse).unwrap_or_else(|| body.replace(EMBED_CHAR, "").split('\n').map(Line::plain).collect());
    for line in &mut lines {
        let end = line.text.iter().rposition(|unit| !is_space(*unit)).map_or(0, |last| last + 1);
        line.text.truncate(end);
        line.marks.truncate(end);
    }
    while lines.last().is_some_and(Line::is_blank_end) {
        lines.pop();
    }
    lines
}

/// Whether two versions, each a body and a doc, read the same. Blank ends and how the formatting is written down don't
/// show, so they don't count.
pub(crate) fn reads_the_same(a: (&str, Option<&str>), b: (&str, Option<&str>)) -> bool {
    a == b || shown_lines(a.0, a.1) == shown_lines(b.0, b.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(a: (&str, Option<&str>), b: (&str, Option<&str>)) -> bool {
        reads_the_same(a, b) && reads_the_same(b, a)
    }

    #[test]
    fn what_nobody_can_see_does_not_count() {
        assert!(same(("Plan\nsteps", None), ("Plan \nsteps\u{a0}\n\n", None)));
        assert!(same(("Plan", Some(r#"{"v":1,"blocks":[{"text":"Plan","marks":[[0,4,1]]}]}"#)), ("Plan", Some(r#"{"blocks":[{"marks":[[0,4,1]],"text":"Plan"},{"text":" "}], "v":1}"#))));
        assert!(same(("☐ Milk", None), ("☐ Milk", Some(r#"{"blocks":[{"text":"Milk","check":false}]}"#))));
        assert!(same(("Trip", Some("not json")), ("Trip", None)));
        let drawing = |aspect: &str| format!(r#"{{"blocks":[{{"type":"drawing","aspect":{aspect},"strokes":[{{"width":0.01,"points":[0.1,0.2]}}]}}]}}"#);
        assert!(same(("", Some(&drawing("0.6"))), ("", Some(&drawing("0.60000001")))));
    }

    #[test]
    fn anything_visible_counts() {
        let plain = ("Plan", None);
        for (body, doc) in [
            ("plan", None),
            ("\nPlan", None),
            ("Plan\n☐ ", None),
            ("Plan", Some(r#"{"blocks":[{"text":"Plan","marks":[[0,4,1]]}]}"#)),
            ("Plan", Some(r#"{"blocks":[{"text":"Plan","colors":[[0,1,2]]}]}"#)),
            ("Plan", Some(r#"{"blocks":[{"text":"Plan","style":"title"}]}"#)),
            ("Plan", Some(r#"{"blocks":[{"text":"Plan"},{"type":"table","rows":[[""]]}]}"#)),
        ] {
            assert!(!same(plain, (body, doc)), "{body:?} {doc:?}");
        }
    }

    #[test]
    fn marks_count_in_utf_16_units() {
        let bold = |end: usize| format!(r#"{{"blocks":[{{"text":"😀a","marks":[[0,{end},1]]}}]}}"#);
        assert!(same(("", Some(&bold(3))), ("", Some(&bold(9)))));
        assert!(!same(("", Some(&bold(2))), ("", Some(&bold(3)))));
    }
}
