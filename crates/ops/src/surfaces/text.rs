//! The text of the surfaces: reading, writing, and the edits that rewrite single lines of it.

use std::collections::BTreeSet;

use penumbra_core::Name;

use super::{
    Kind, MAX_ALL_POINTS, MAX_COORD, MAX_INPUTS, MAX_POINTS, MAX_SURFACES, Point, Surface, Turn, tidy,
};
use crate::mapping::number;

/// The line without its comment, and the comment without its `#`.
fn split_comment(line: &str) -> (&str, Option<&str>) {
    match line.split_once('#') {
        Some((body, comment)) => (body, Some(comment)),
        None => (line, None),
    }
}

/// Parses the text; an error names the line.
pub fn parse(text: &str) -> Result<Vec<Surface>, String> {
    let mut surfaces: Vec<Surface> = Vec::new();
    let mut names = BTreeSet::new();
    let mut points = 0usize;
    for (n, line) in text.lines().enumerate() {
        let body = split_comment(line).0.trim();
        if body.is_empty() {
            continue;
        }
        let at = |e: String| format!("surfaces, line {}: {e}", n + 1);
        if surfaces.len() >= MAX_SURFACES {
            return Err(at(format!("more than {MAX_SURFACES} surfaces")));
        }
        let surface = parse_line(body).map_err(at)?;
        points += surface.points.len();
        if points > MAX_ALL_POINTS {
            return Err(at(format!("more than {MAX_ALL_POINTS} points in all")));
        }
        if !names.insert(surface.name.clone()) {
            return Err(at(format!("the name `{}` is taken by a line above", surface.name)));
        }
        surfaces.push(surface);
    }
    Ok(surfaces)
}

fn parse_line(body: &str) -> Result<Surface, String> {
    let mut words = body.split_whitespace().peekable();
    let name = words.next().unwrap_or_default();
    Name::new(name).map_err(|e| e.to_string())?;
    let kind = match words.next() {
        Some("quad") => Kind::Quad,
        Some("path") => Kind::Path,
        other => return Err(format!("the second word is `quad` or `path`, not `{}`", short(other))),
    };
    let input = words.next();
    let input = input.and_then(input_index).ok_or_else(|| {
        format!("the third word is an input, in0 to in{}, not `{}`", MAX_INPUTS - 1, short(input))
    })?;
    let mut points = Vec::new();
    while let Some(word) =
        words.next_if(|w| w.contains(',') || !w.starts_with(|c: char| c.is_ascii_alphabetic()))
    {
        if points.len() >= MAX_POINTS {
            return Err(format!("more than {MAX_POINTS} points"));
        }
        points.push(point(word)?);
    }
    match (kind, points.len()) {
        (Kind::Quad, n) if n != 4 => return Err(format!("a quad has 4 corners, not {n}")),
        (Kind::Path, n) if n < 3 => return Err(format!("a path has 3 points or more, not {n}")),
        _ => {}
    }
    let mut s = Surface { kind, points, ..Surface::path(name, input, &[]) };
    while let Some(word) = words.next() {
        match word {
            "part" => {
                let (Some([x, y]), Some([w, h])) = (words.next().and_then(pair), words.next().and_then(pair))
                else {
                    return Err("`part` takes `x,y w,h`".into());
                };
                if !(w > 0.0 && h > 0.0) {
                    return Err("the width and height of `part` are above 0".into());
                }
                s.part = [x, y, w, h];
            }
            "mirror" => s.turn = s.turn.then(Turn::MIRROR_LEFT_RIGHT),
            "turn" => {
                let by = words.next().and_then(|w| w.parse().ok()).and_then(Turn::by);
                s.turn = s.turn.then(by.ok_or("`turn` takes 90, 180 or 270, the degrees clockwise")?);
            }
            "soft" => {
                let v = words.next().and_then(finite).ok_or("`soft` takes a number, in picture heights")?;
                s.soft = v;
            }
            "off" => s.off = true,
            other => {
                return Err(format!("`{}` is not one of part, mirror, turn, soft, off", short(Some(other))));
            }
        }
    }
    Ok(s.tidied())
}

/// At most 40 characters of a word for an error.
fn short(word: Option<&str>) -> String {
    word.unwrap_or_default().chars().take(40).collect()
}

fn input_index(word: &str) -> Option<usize> {
    let digits = word.strip_prefix("in")?;
    let plain = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    digits.parse().ok().filter(|i| plain && *i < MAX_INPUTS)
}

fn finite(word: &str) -> Option<f64> {
    word.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn pair(word: &str) -> Option<[f64; 2]> {
    let (x, y) = word.split_once(',')?;
    Some([finite(x)?, finite(y)?])
}

fn point(word: &str) -> Result<Point, String> {
    let wrong = || format!("`{}` is not a point `x,y` or a bent one `x,y~dx,dy~dx,dy`", short(Some(word)));
    let mut parts = word.split('~');
    let at = parts.next().and_then(pair).ok_or_else(wrong)?;
    let bend = match (parts.next(), parts.next(), parts.next()) {
        (None, ..) => None,
        (Some(a), Some(b), None) => tidy([pair(a).ok_or_else(wrong)?, pair(b).ok_or_else(wrong)?]),
        _ => return Err(wrong()),
    };
    Ok(Point { at: at.map(|v| v.clamp(-MAX_COORD, MAX_COORD)), bend })
}

/// A surface as its line, numbers with at most five decimals (a fifth of a pixel at 16K).
pub fn line(s: &Surface) -> String {
    let pair = |p: [f64; 2]| format!("{},{}", number(p[0]), number(p[1]));
    let mut out = format!("{} {} in{}", s.name, s.kind.name(), s.input);
    for p in &s.points {
        out.push(' ');
        out.push_str(&pair(p.at));
        if let Some([a, b]) = p.bend {
            out.push_str(&format!("~{}~{}", pair(a), pair(b)));
        }
    }
    let [x, y, w, h] = s.part;
    if s.part != [0.0, 0.0, 1.0, 1.0] {
        out.push_str(&format!(" part {} {}", pair([x, y]), pair([w, h])));
    }
    if s.turn.is_mirrored() {
        out.push_str(" mirror");
    }
    if s.turn.degrees() > 0 {
        out.push_str(&format!(" turn {}", s.turn.degrees()));
    }
    if s.soft >= 5e-6 {
        out.push_str(&format!(" soft {}", number(s.soft)));
    }
    if s.off {
        out.push_str(" off");
    }
    out
}

/// All surfaces as text, one line each.
pub fn to_text(surfaces: &[Surface]) -> String {
    surfaces.iter().map(|s| line(s) + "\n").collect()
}

/// The inputs of the surfaces that are not hidden, cheap enough for every frame: no number is read.
/// Lines that [`parse`] would refuse may be missing.
pub fn visible_inputs(text: &str) -> impl Iterator<Item = usize> {
    text.lines().filter_map(|line| {
        let mut words = split_comment(line).0.split_whitespace().skip(2);
        let input = input_index(words.next()?)?;
        (!words.any(|w| w == "off")).then_some(input)
    })
}

/// The lines of `text` (without line ends), and which of them holds which surface.
fn lines(text: &str) -> (Vec<String>, Vec<usize>) {
    let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    let places = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| !split_comment(l).0.trim().is_empty())
        .map(|(i, _)| i)
        .collect();
    (lines, places)
}

/// Checks the result of an edit as [`parse`] would read it, and gives its text.
fn checked(lines: &[String]) -> Result<String, String> {
    let text = lines.join("\n");
    parse(&text)?;
    Ok(text)
}

/// What an edit of a surface that is not there says.
fn missing(i: usize) -> String {
    format!("there is no surface {i}")
}

/// Runs `change` on surface `i` and writes its line when that changed it. A comment behind it and
/// every other line stay as they are. An error (a name that is taken or not a name) changes nothing.
pub fn edit(text: &str, i: usize, change: impl FnOnce(&mut Surface)) -> Result<String, String> {
    let surfaces = parse(text)?;
    let (mut lines, places) = lines(text);
    let (Some(old), Some(l)) = (surfaces.get(i), places.get(i).and_then(|p| lines.get_mut(*p))) else {
        return Err(missing(i));
    };
    let mut s = old.clone();
    change(&mut s);
    let s = s.tidied();
    if s == *old {
        return Ok(text.to_string());
    }
    if s.name != old.name {
        Name::new(&s.name).map_err(|e| e.to_string())?;
        if surfaces.iter().any(|o| o.name == s.name) {
            return Err(format!("the name `{}` is taken", s.name));
        }
    }
    let end = if l.ends_with('\r') { "\r" } else { "" };
    *l = match split_comment(l.trim_end_matches('\r')).1 {
        Some(comment) => format!("{}  #{comment}{end}", line(&s)),
        None => format!("{}{end}", line(&s)),
    };
    checked(&lines)
}

/// A name as its stem and the number behind its last `_`; 1 for a name without one.
pub(super) fn numbered(name: &str) -> (&str, u32) {
    match name.rsplit_once('_') {
        Some((stem, n)) if !stem.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
            (stem, n.parse().unwrap_or(1))
        }
        _ => (name, 1),
    }
}

/// `base`, or when that is taken the next free of `base_2`, `base_3`, ... (`win_1` gives `win_2`).
pub fn unique_name(taken: &BTreeSet<String>, base: &str) -> String {
    if !taken.contains(base) {
        return base.to_string();
    }
    let (stem, number) = numbered(base);
    // Room for the number within a name's length; names are ASCII.
    let stem = stem.get(..stem.len().min(Name::MAX_LEN - 11)).unwrap_or(stem);
    (number.saturating_add(1)..=u32::MAX)
        .map(|n| format!("{stem}_{n}"))
        .find(|n| !taken.contains(n))
        .unwrap_or_default()
}

fn names(surfaces: &[Surface]) -> BTreeSet<String> {
    surfaces.iter().map(|s| s.name.clone()).collect()
}

/// Adds `surface` in front of all others, under a free name when its own is taken. Gives the text
/// and the new surface's index.
pub fn add(text: &str, surface: &Surface) -> Result<(String, usize), String> {
    let surfaces = parse(text)?;
    let mut s = surface.clone().tidied();
    s.name = unique_name(&names(&surfaces), &s.name);
    let (mut lines, _) = lines(text);
    // The text ends with a line end, or the last line gets one.
    if lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    lines.push(line(&s));
    lines.push(String::new());
    Ok((checked(&lines)?, surfaces.len()))
}

/// Copies surface `i`, moved by `shift`, to just in front of it, under a free name. Gives the text and
/// the index of the copy.
pub fn duplicate(text: &str, i: usize, shift: [f64; 2]) -> Result<(String, usize), String> {
    let surfaces = parse(text)?;
    let (mut lines, places) = lines(text);
    let (Some(s), Some(place)) = (surfaces.get(i), places.get(i)) else { return Err(missing(i)) };
    let mut s = s.clone();
    s.move_by(shift);
    s.name = unique_name(&names(&surfaces), &s.name);
    let after = (place + 1).min(lines.len());
    let at_end = after == lines.len();
    lines.insert(after, line(&s));
    if at_end {
        lines.push(String::new());
    }
    Ok((checked(&lines)?, i + 1))
}

/// Removes surface `i` with its line, a comment behind it included.
pub fn delete(text: &str, i: usize) -> Result<String, String> {
    parse(text)?;
    let (mut lines, places) = lines(text);
    let Some(place) = places.get(i).filter(|p| **p < lines.len()) else { return Err(missing(i)) };
    lines.remove(*place);
    checked(&lines)
}

/// Where [`reorder`] takes a surface: in front is later in the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// Past the next surface in front.
    Forward,
    /// Behind the next surface behind.
    Backward,
    Front,
    Back,
}

/// Moves surface `i` in the drawing order. Its line changes places with others, comments behind them
/// included; lines of their own stay.
pub fn reorder(text: &str, i: usize, order: Order) -> Result<String, String> {
    parse(text)?;
    let (mut lines, places) = lines(text);
    let mut own: Vec<String> = places.iter().filter_map(|p| lines.get(*p).cloned()).collect();
    if i >= own.len() {
        return Err(missing(i));
    }
    let moved = own.remove(i);
    let front = own.len();
    let to = match order {
        Order::Forward => (i + 1).min(front),
        Order::Backward => i.saturating_sub(1),
        Order::Front => front,
        Order::Back => 0,
    };
    own.insert(to, moved);
    for (place, new) in places.iter().zip(own) {
        if let Some(l) = lines.get_mut(*place) {
            *l = new;
        }
    }
    checked(&lines)
}
