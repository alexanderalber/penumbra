//! The header of a shader file: comment lines that declare its parameters and metadata, so the
//! UI can show controls for them.
//!
//! ```wgsl
//! // @param scale float = 4 1..32 -- cells per image height
//! // @param tint color = [1, 0.5, 0.2, 1]
//! // @param octaves int = 3 1..8
//! // @param invert bool
//! // @param mode choice(add|multiply|screen) = multiply
//! // @group detail
//! // @param warp float = 0 0..1
//! // @density 0.5
//! // @dispatch in0
//! ```
//!
//! `@param <name> <kind> [= <default>] [<min>..<max>] [-- <doc>]`. Kinds: `float`, `int`, `bool`,
//! `vec2`, `vec3`, `vec4`, `color`, `palette`, `choice(a|b|c)`. The default is JSON (`1.5`,
//! `[1, 0, 0, 1]`, `true`) or, for a choice, a bare word, for a palette a name or hex colours
//! (`blood`, `31aaa9 f8e0a4`); without one it is zero, false, the first choice or no palette.
//! A range is a soft range (slider only). `@density` is the resolution the shader needs of its
//! inputs per unit of its output's (default 1; 2 when it magnifies by 2, 0.5 when it shrinks),
//! for `res.analyze`. `@group <name>` puts the params declared after it in a section of the
//! panel that is folded away until opened; `@group` alone goes back to the main rows.
//! `@dispatch` sets how many invocations a compute shader runs ([`Dispatch`]). Lines may
//! appear anywhere in the file. The grammar of `@param` and `@group` is
//! [`penumbra_core::declare`], shared with the params a component declares; a shader adds
//! `@density` and refuses param names WGSL reserves.
//!
//! Any other `// @word` line is an ordinary comment (`// @@LAB@@`, `// @todo`), unless the word
//! looks like a misspelt header: one of the four names in other letter case, with a letter or
//! two more, fewer or different, or with letters after it (`@parm`, `@Param`, `@params`). Such
//! a line refuses the shader, since the param it meant to declare would be missing.

use penumbra_core::declare::{self, GROUP, PARAM};
use penumbra_core::{Error, ParamSpec};

/// What a shader file declares about itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub params: Vec<ParamSpec>,
    pub density: f64,
    /// How many invocations a compute shader runs. A fragment shader refuses anything but the
    /// default.
    pub dispatch: Dispatch,
}

/// The invocations of a compute shader, from its `// @dispatch` line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dispatch {
    /// One per pixel of the output: no `@dispatch` line.
    #[default]
    Output,
    /// One per texel of input `k`: `// @dispatch in<k>`. None while it is unwired.
    Input(usize),
    /// This many, along x: `// @dispatch 1000`.
    Count(u32),
}

/// Most invocations `// @dispatch <count>` asks for: as many as a picture of 4096 x 4096 has.
pub const MAX_DISPATCH: u32 = 1 << 24;

/// How many invocations a compute shader runs.
const DISPATCH: &str = "@dispatch";

/// The resolution a shader needs of its inputs.
const DENSITY: &str = "@density";

/// Parses every `// @...` line of `source`. Errors name the line.
pub fn parse(source: &str) -> Result<Header, Error> {
    let mut header = Header { params: Vec::new(), density: 1.0, dispatch: Dispatch::Output };
    let mut group = String::new();
    for (i, line) in source.lines().enumerate() {
        let Some((word, args)) = declare::split(line, true) else { continue };
        let ctx = || format!("line {}", i + 1);
        if word == PARAM {
            let spec = declare::param(args, wgsl_name).map_err(|e| e.context(ctx()))?.group(&group);
            spec.validate_spec().map_err(|e| e.context(ctx()))?;
            if header.params.iter().any(|p| p.name == spec.name) {
                return Err(Error::new(format!("param `{}` declared twice", spec.name)).context(ctx()));
            }
            header.params.push(spec);
        } else if word == GROUP {
            group = args.trim().to_string();
        } else if word == DENSITY {
            let d = args;
            header.density =
                d.trim().parse::<f64>().ok().filter(|d| d.is_finite() && *d > 0.0).ok_or_else(|| {
                    Error::new(format!("@density wants a positive number, got `{}`", d.trim())).context(ctx())
                })?;
        } else if word == DISPATCH {
            header.dispatch = dispatch(args.trim()).map_err(|e| e.context(ctx()))?;
        } else if let Some(meant) = declare::misspelt(word, &HEADERS) {
            return Err(Error::new(format!(
                "`{word}` looks like a misspelt `{meant}`; headers are @param, @group, @density and @dispatch. Other words after `// @` are fine in a comment"
            ))
            .context(ctx()));
        }
    }
    Ok(header)
}

const HEADERS: [&str; 4] = [PARAM, GROUP, DENSITY, DISPATCH];

/// `in<k>` or a count of invocations.
fn dispatch(args: &str) -> Result<Dispatch, Error> {
    let inputs = crate::pass::INPUTS;
    if let Some(k) = args.strip_prefix("in") {
        return match k.parse::<usize>() {
            Ok(k) if k < inputs => Ok(Dispatch::Input(k)),
            _ => Err(Error::new(format!(
                "@dispatch names input `{args}`; the inputs are in0 to in{}",
                inputs - 1
            ))),
        };
    }
    match args.parse::<u64>() {
        Ok(n) if (1..=u64::from(MAX_DISPATCH)).contains(&n) => Ok(Dispatch::Count(n as u32)),
        _ => Err(Error::new(format!(
            "@dispatch wants an input (in0 to in{}) or a count from 1 to {MAX_DISPATCH}, got `{args}`",
            inputs - 1
        ))),
    }
}

/// A param's name becomes a field of the shader's `params` struct, so it cannot be a word WGSL
/// reserves.
fn wgsl_name(name: &str) -> Result<(), Error> {
    if naga::keywords::wgsl::RESERVED.contains(&name) {
        return Err(Error::new(format!("`{name}` is a reserved word in WGSL; give the param another name")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use penumbra_core::{ParamKind, Value};

    #[test]
    fn declarations() {
        let h = parse(
            "// @param scale float = 4 1..32 -- cells per image height\n\
             fn x() {}\n\
             // @param tint color = [1, 0.5, 0.2, 1]\n\
             //@param octaves int 1..8\n\
             // @param invert bool\n\
             // @param mode choice(add|multiply) = multiply\n\
             // @param look palette = 31aaa9 f8e0a4 -- the colours\n\
             // @group detail\n\
             // @param warp float\n\
             // @group\n\
             // @param last bool\n\
             // @density 0.5\n\
             // @dispatch in3\n\
             // a normal comment\n\
             // @@LAB@@ a marker\n\
             // @todo tidy up\n\
             // @ alone\n\
             // @see pn_hash
             // @arm and @hack",
        )
        .unwrap();
        assert_eq!(h.density, 0.5);
        assert_eq!(h.dispatch, Dispatch::Input(3));
        assert_eq!(parse("// @dispatch 1000").unwrap().dispatch, Dispatch::Count(1000));
        assert_eq!(parse("").unwrap().dispatch, Dispatch::Output);
        let names: Vec<&str> = h.params.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["scale", "tint", "octaves", "invert", "mode", "look", "warp", "last"]);
        let groups: Vec<&str> = h.params.iter().map(|p| p.group.as_str()).collect();
        assert_eq!(groups, ["", "", "", "", "", "", "detail", ""]);
        assert_eq!(h.params[5].kind, ParamKind::Palette);
        assert_eq!(h.params[5].default, Value::Text("31aaa9 f8e0a4".into()));
        assert_eq!(h.params[5].doc, "the colours");
        let scale = &h.params[0];
        assert_eq!(scale.default, Value::Float(4.0));
        assert_eq!(scale.range.map(|r| (r.min, r.max, r.hard)), Some((1.0, 32.0, false)));
        assert_eq!(scale.doc, "cells per image height");
        assert_eq!(h.params[1].default, Value::Vec4([1.0, 0.5, 0.2, 1.0]));
        assert_eq!(h.params[2].default, Value::Int(0));
        assert!(h.params[2].range.is_some());
        assert_eq!(h.params[4].kind, ParamKind::Choice(vec!["add".into(), "multiply".into()]));
        assert_eq!(h.params[4].default, Value::Text("multiply".into()));
    }

    #[test]
    fn mistakes_name_the_line() {
        for (src, needle) in [
            ("\n// @param x quaternion", "line 2"),
            ("// @param x float = abc", "line 1"),
            ("// @param x float\n// @param x int", "twice"),
            ("// @density -1", "positive"),
            ("// @paramx float", "misspelt `@param`"),
            ("// @parm x float", "misspelt `@param`"),
            ("// @Param x float", "misspelt `@param`"),
            ("// @grup detail", "misspelt `@group`"),
            ("// @densty 2", "misspelt `@density`"),
            ("// @dispach in0", "misspelt `@dispatch`"),
            ("// @dispatch in8", "in0 to in7"),
            ("// @dispatch pts", "a count from 1"),
            ("// @dispatch 0", "a count from 1"),
            ("// @dispatch 99999999", "a count from 1"),
            ("// @param active bool", "`active` is a reserved word in WGSL"),
            ("// @param mode choice(a|b) = c", "must be one of"),
            ("// @group a group name far longer than it may be\n// @param x float", "line 2"),
        ] {
            let e = parse(src).err().unwrap_or_else(|| panic!("{src} parsed"));
            assert!(e.0.contains(needle), "{src}: {e}");
        }
    }

    /// Every shader that ships parses to the specs the header parser gave before its grammar
    /// moved to `penumbra_core::declare`.
    #[test]
    fn shipped_shaders_parse_as_before_the_grammar_moved() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = entry.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|e| e == "wgsl") {
                    out.push(p);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = Vec::new();
        for dir in ["library", "examples", "crates"] {
            walk(&root.join(dir), &mut files);
        }
        assert!(files.len() > 100, "{}", files.len());
        let mut declared = 0;
        for f in files {
            let source = std::fs::read_to_string(&f).unwrap();
            let now = parse(&source).map(|h| (h.params, h.density)).map_err(|e| e.0);
            let before = old::parse(&source).map(|h| (h.params, h.density)).map_err(|e| e.0);
            assert_eq!(now, before, "{}", f.display());
            declared += now.map(|(p, _)| p.len()).unwrap_or(0);
        }
        assert!(declared > 500, "{declared}");
    }

    /// The header parser as it was before its grammar moved to `penumbra_core::declare`.
    mod old {
        use penumbra_core::{Error, ParamSpec, Value};

        #[derive(Clone, Debug, PartialEq)]
        pub struct OldHeader {
            pub params: Vec<ParamSpec>,
            pub density: f64,
        }

        /// Parses every `// @...` line of `source`. Errors name the line.
        pub fn parse(source: &str) -> Result<OldHeader, Error> {
            let mut header = OldHeader { params: Vec::new(), density: 1.0 };
            let mut group = String::new();
            for (i, line) in source.lines().enumerate() {
                let Some(rest) = line.trim_start().strip_prefix("//") else { continue };
                let rest = rest.trim();
                let ctx = || format!("line {}", i + 1);
                if !rest.starts_with('@') {
                    continue;
                }
                let (word, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                if word == "@param" {
                    let decl = args;
                    let spec = param(decl).map_err(|e| e.context(ctx()))?.group(&group);
                    spec.validate_spec().map_err(|e| e.context(ctx()))?;
                    if header.params.iter().any(|p| p.name == spec.name) {
                        return Err(
                            Error::new(format!("param `{}` declared twice", spec.name)).context(ctx())
                        );
                    }
                    header.params.push(spec);
                } else if word == "@group" {
                    group = args.trim().to_string();
                } else if word == "@density" {
                    let d = args;
                    header.density =
                        d.trim().parse::<f64>().ok().filter(|d| d.is_finite() && *d > 0.0).ok_or_else(
                            || {
                                Error::new(format!("@density wants a positive number, got `{}`", d.trim()))
                                    .context(ctx())
                            },
                        )?;
                } else if let Some(meant) = misspelt(word) {
                    return Err(Error::new(format!(
                    "`{word}` looks like a misspelt `{meant}`; headers are @param, @group and @density. Other words after `// @` are fine in a comment"
                ))
                .context(ctx()));
                }
            }
            Ok(header)
        }

        const HEADERS: [&str; 3] = ["@param", "@group", "@density"];

        /// The header `word` (with its `@`) seems to mean, when it is none but close to one.
        fn misspelt(word: &str) -> Option<&'static str> {
            let lower = word.to_ascii_lowercase();
            let letters = lower.strip_prefix('@')?;
            if letters.len() < 3 || !letters.bytes().all(|b| b.is_ascii_alphabetic()) {
                return None;
            }
            HEADERS.into_iter().find(|h| {
                let name = &h[1..];
                // Three letters are too few for two edits: `@arm` is no `@param`.
                let edits = if letters.len() > 3 { 2 } else { 1 };
                letters.starts_with(name) || distance(letters, name) <= edits
            })
        }

        /// Edits (insert, delete, replace one letter) from `a` to `b`, for ASCII words.
        fn distance(a: &str, b: &str) -> usize {
            let (a, b) = (a.as_bytes(), b.as_bytes());
            let mut row: Vec<usize> = (0..=b.len()).collect();
            for (i, ca) in a.iter().enumerate() {
                let mut diagonal = row.first().copied().unwrap_or(0);
                if let Some(first) = row.first_mut() {
                    *first = i + 1;
                }
                for (j, cb) in b.iter().enumerate() {
                    let above = row.get(j + 1).copied().unwrap_or(usize::MAX);
                    let left = row.get(j).copied().unwrap_or(usize::MAX);
                    let here = (diagonal + usize::from(ca != cb))
                        .min(above.saturating_add(1))
                        .min(left.saturating_add(1));
                    diagonal = above;
                    if let Some(cell) = row.get_mut(j + 1) {
                        *cell = here;
                    }
                }
            }
            row.last().copied().unwrap_or(0)
        }

        fn param(decl: &str) -> Result<ParamSpec, Error> {
            let (decl, doc) = match decl.split_once("--") {
                Some((d, doc)) => (d, doc.trim()),
                None => (decl, ""),
            };
            let decl = decl.trim();
            let (head, default) = match decl.split_once('=') {
                Some((h, d)) => (h.trim(), Some(d.trim())),
                None => (decl, None),
            };
            // A range is the last token of whatever follows the kind (or the default).
            let (head, default, range) = {
                let tail = default.unwrap_or(head);
                let (before, last) = tail.rsplit_once(char::is_whitespace).unwrap_or(("", tail));
                match range(last) {
                    Some(r) if default.is_some() => (head, Some(before.trim()), Some(r)),
                    Some(r) => (before.trim(), None, Some(r)),
                    None => (head, default, None),
                }
            };
            let mut words = head.split_whitespace();
            let (Some(name), Some(kind), None) = (words.next(), words.next(), words.next()) else {
                return Err(Error::new("expected `@param <name> <kind> [= default] [min..max] [-- doc]`"));
            };
            // The name becomes a field of the shader's `params` struct.
            if naga::keywords::wgsl::RESERVED.contains(&name) {
                return Err(Error::new(format!(
                    "`{name}` is a reserved word in WGSL; give the param another name"
                )));
            }
            let default = default.filter(|d| !d.is_empty());
            let mut spec = match kind {
                "float" => ParamSpec::float(name, 0.0),
                "int" => ParamSpec::int(name, 0),
                "bool" => ParamSpec::bool(name, false),
                "vec2" => ParamSpec::vec2(name, [0.0; 2]),
                "vec3" => ParamSpec::vec3(name, [0.0; 3]),
                "vec4" => ParamSpec::vec4(name, [0.0; 4]),
                "color" => ParamSpec::color(name, [0.0, 0.0, 0.0, 1.0]),
                "palette" => ParamSpec::palette(name, ""),
                k => match k.strip_prefix("choice(").and_then(|c| c.strip_suffix(')')) {
                    Some(list) => {
                        let choices: Vec<&str> = list.split('|').map(str::trim).collect();
                        ParamSpec::choice(name, &choices)
                    }
                    None => {
                        return Err(Error::new(format!(
                            "unknown kind `{k}`; kinds: float, int, bool, vec2, vec3, vec4, color, palette, choice(a|b)"
                        )));
                    }
                },
            };
            if let Some(d) = default {
                let value = match serde_json::from_str::<Value>(d) {
                    // A palette's default is always text: `123456` is a colour, not a place in the list.
                    _ if spec.kind == penumbra_core::ParamKind::Palette => Value::Text(d.to_string()),
                    Ok(v) => v,
                    Err(_) => Value::Text(d.to_string()),
                };
                spec.default = spec.check(&value)?;
            }
            if let Some((min, max)) = range {
                spec = spec.range(min, max);
            }
            spec = spec.doc(doc);
            spec.validate_spec()?;
            Ok(spec)
        }

        fn range(token: &str) -> Option<(f64, f64)> {
            let (a, b) = token.split_once("..")?;
            Some((a.parse().ok()?, b.parse().ok()?))
        }
    }
}
