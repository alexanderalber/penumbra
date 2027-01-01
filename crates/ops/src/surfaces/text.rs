//! The text of the surfaces: reading, writing, and the edits that rewrite single lines of it.

use std::collections::BTreeSet;

use penumbra_core::Name;

use super::{Kind, MAX_ALL_POINTS, MAX_COORD, MAX_INPUTS, MAX_POINTS, MAX_SURFACES, Point, Surface, tidy};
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
    while let Some(word) = words.next_if(|w| !matches!(*w, "part" | "soft" | "group" | "off")) {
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
            "soft" => {
                let v = words.next().and_then(finite).ok_or("`soft` takes a number, in picture heights")?;
                s.soft = v;
            }
            "group" => {
                let group = words.next().ok_or("`group` takes a name")?;
                Name::new(group).map_err(|e| format!("group: {e}"))?;
                s.group = Some(group.to_string());
            }
            "off" => s.off = true,
            other => {
                return Err(format!("`{}` is not one of part, soft, group, off", short(Some(other))));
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
    if s.soft >= 5e-6 {
        out.push_str(&format!(" soft {}", number(s.soft)));
    }
    if let Some(g) = &s.group {
        out.push_str(&format!(" group {g}"));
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

/// What decides which inputs are needed, without reading a single number ([`brief`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Brief<'a> {
    pub name: &'a str,
    pub input: usize,
    pub group: Option<&'a str>,
    pub off: bool,
}

/// The names, inputs, groups and `off` marks of the surfaces, cheap enough for every frame.
/// Lines that [`parse`] would refuse may be missing.
pub fn brief(text: &str) -> impl Iterator<Item = Brief<'_>> {
    text.lines().filter_map(|line| {
        let mut words = split_comment(line).0.split_whitespace();
        let (name, _, input) = (words.next()?, words.next()?, input_index(words.next()?)?);
        let mut out = Brief { name, input, group: None, off: false };
        while let Some(word) = words.next() {
            match word {
                "group" => out.group = words.next(),
                "off" => out.off = true,
                _ => {}
            }
        }
        Some(out)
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

/// Runs `change` on the surfaces `which` and writes the lines of those it changed. Comments and
/// every other line stay as they are. An error (a name that is taken or not a name) changes
/// nothing.
pub fn edit(text: &str, which: &[usize], mut change: impl FnMut(&mut Surface)) -> Result<String, String> {
    let mut surfaces = parse(text)?;
    let (mut lines, places) = lines(text);
    let mut names: BTreeSet<String> = surfaces.iter().map(|s| s.name.clone()).collect();
    let which: BTreeSet<usize> = which.iter().copied().collect();
    for i in which {
        let (Some(s), Some(l)) = (surfaces.get_mut(i), places.get(i).and_then(|p| lines.get_mut(*p))) else {
            return Err(format!("there is no surface {i}"));
        };
        let old = s.clone();
        change(s);
        *s = s.clone().tidied();
        if *s == old {
            continue;
        }
        if s.name != old.name {
            Name::new(&s.name).map_err(|e| e.to_string())?;
            names.remove(&old.name);
            if !names.insert(s.name.clone()) {
                return Err(format!("the name `{}` is taken", s.name));
            }
        }
        if let Some(g) = &s.group {
            Name::new(g).map_err(|e| format!("group: {e}"))?;
        }
        let end = if l.ends_with('\r') { "\r" } else { "" };
        *l = match split_comment(l.trim_end_matches('\r')).1 {
            Some(comment) => format!("{}  #{comment}{end}", line(s)),
            None => format!("{}{end}", line(s)),
        };
    }
    checked(&lines)
}

/// `base`, or when that is taken the next free of `base_2`, `base_3`, ... (`win_1` gives `win_2`).
pub fn unique_name(taken: &BTreeSet<String>, base: &str) -> String {
    if !taken.contains(base) {
        return base.to_string();
    }
    let (stem, from) = match base.rsplit_once('_') {
        Some((stem, n)) if !stem.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
            (stem, n.parse::<u32>().map_or(2, |n| n.saturating_add(1)))
        }
        _ => (base, 2),
    };
    // Room for the number within a name's length; names are ASCII.
    let stem = stem.get(..stem.len().min(Name::MAX_LEN - 11)).unwrap_or(stem);
    (from..=u32::MAX).map(|n| format!("{stem}_{n}")).find(|n| !taken.contains(n)).unwrap_or_default()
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

/// Copies the surfaces `which`, moved by `shift`, to in front of the foremost of them, under free
/// names. With `new_group` (a group copied as a whole) each group among them gets a new name too.
/// Gives the text and the indices of the copies.
pub fn duplicate(
    text: &str,
    which: &[usize],
    shift: [f64; 2],
    new_group: bool,
) -> Result<(String, Vec<usize>), String> {
    let surfaces = parse(text)?;
    let which: BTreeSet<usize> = which.iter().copied().filter(|i| *i < surfaces.len()).collect();
    let Some(&last) = which.last() else { return Err("there is nothing to duplicate".into()) };
    let mut taken = names(&surfaces);
    let mut groups: BTreeSet<String> = surfaces.iter().filter_map(|s| s.group.clone()).collect();
    let mut renamed: Vec<(String, String)> = Vec::new();
    let mut copies = Vec::new();
    for s in which.iter().filter_map(|i| surfaces.get(*i)) {
        let mut s = s.clone();
        s.move_by(shift);
        s.name = unique_name(&taken, &s.name);
        taken.insert(s.name.clone());
        if let Some(g) = s.group.as_mut().filter(|_| new_group) {
            let new = match renamed.iter().find(|(old, _)| old == g) {
                Some((_, new)) => new.clone(),
                None => {
                    let new = unique_name(&groups, g);
                    groups.insert(new.clone());
                    renamed.push((g.clone(), new.clone()));
                    new
                }
            };
            *g = new;
        }
        copies.push(line(&s));
    }
    let (mut lines, places) = lines(text);
    let after = places.get(last).map_or(lines.len(), |p| (p + 1).min(lines.len()));
    let n = copies.len();
    let at_end = after == lines.len();
    lines.splice(after..after, copies);
    if at_end {
        lines.push(String::new());
    }
    Ok((checked(&lines)?, (last + 1..=last + n).collect()))
}

/// Removes the surfaces `which` with their lines, comments behind them included.
pub fn delete(text: &str, which: &[usize]) -> Result<String, String> {
    parse(text)?;
    let (lines, places) = lines(text);
    let gone: BTreeSet<usize> = which.iter().filter_map(|i| places.get(*i).copied()).collect();
    let kept: Vec<String> =
        lines.into_iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|(_, l)| l).collect();
    checked(&kept)
}

/// Where [`reorder`] takes surfaces: in front is later in the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// Past the next surface in front.
    Forward,
    /// Behind the next surface behind.
    Backward,
    Front,
    Back,
}

/// Moves the surfaces `which` in the drawing order, keeping their order among themselves. Their
/// lines change places with others, comments behind them included; lines of their own stay. Gives
/// the text and the new indices of `which`.
pub fn reorder(text: &str, which: &[usize], order: Order) -> Result<(String, Vec<usize>), String> {
    let n = parse(text)?.len();
    let which: BTreeSet<usize> = which.iter().copied().filter(|i| *i < n).collect();
    let mut list: Vec<usize> = (0..n).collect();
    let moved = |i: &usize| which.contains(i);
    match order {
        // A stable sort by whether a surface is among the moved ones.
        Order::Front => list.sort_by_key(moved),
        Order::Back => list.sort_by_key(|i| !moved(i)),
        Order::Forward => {
            for i in (1..n).rev() {
                if let [a, b] = list.get_mut(i - 1..=i).unwrap_or_default()
                    && moved(a)
                    && !moved(b)
                {
                    std::mem::swap(a, b);
                }
            }
        }
        Order::Backward => {
            for i in 1..n {
                if let [a, b] = list.get_mut(i - 1..=i).unwrap_or_default()
                    && moved(b)
                    && !moved(a)
                {
                    std::mem::swap(a, b);
                }
            }
        }
    }
    let (mut out, places) = lines(text);
    let old: Vec<String> = places.iter().filter_map(|p| out.get(*p).cloned()).collect();
    for (place, from) in places.iter().zip(&list) {
        if let (Some(l), Some(o)) = (out.get_mut(*place), old.get(*from)) {
            l.clone_from(o);
        }
    }
    let new = list.iter().enumerate().filter(|(_, i)| moved(i)).map(|(at, _)| at).collect();
    Ok((checked(&out)?, new))
}

/// The indices of the surfaces in `group`.
pub fn members(surfaces: &[Surface], group: &str) -> Vec<usize> {
    surfaces.iter().enumerate().filter(|(_, s)| s.group.as_deref() == Some(group)).map(|(i, _)| i).collect()
}

/// Gives the group `from` the name `to` on all its surfaces. A name another group has is an error:
/// the two would become one.
pub fn rename_group(text: &str, from: &str, to: &str) -> Result<String, String> {
    let surfaces = parse(text)?;
    if from != to && surfaces.iter().any(|s| s.group.as_deref() == Some(to)) {
        return Err(format!("there is a group `{to}` already"));
    }
    edit(text, &members(&surfaces, from), |s| s.group = Some(to.to_string()))
}
