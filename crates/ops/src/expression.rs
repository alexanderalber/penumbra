//! What every node with a typed WGSL expression shares: the check that keeps the text an
//! expression. Its program holds it in one place, `let value = (...);`, and the check makes sure
//! that it cannot end that place and add code of its own, and that it does not bring down the
//! compiler.
//!
//! An expression that stays one has no loops and no functions of its own, so it always ends.

use penumbra_core::Error;

/// Longest expression, in bytes.
const MAX_BYTES: usize = 4096;

/// Most `!` and `~` in one expression: the compiler calls itself for each one in a row, and some
/// thousands of them end the process (a stack overflow).
const MAX_NEGATIONS: usize = 200;

/// `text` ready to stand between two brackets in a program: its comments blanked, every other
/// character at its place. `Err` says what is wrong and where, for text that is empty or too long,
/// that holds more than an expression (`;`, `{`, `}`, `@`), whose brackets do not match, and for
/// what the compiler does not survive.
pub(crate) fn check(text: &str) -> Result<String, Error> {
    if text.len() > MAX_BYTES {
        return Err(Error::new(format!("the expression is longer than {MAX_BYTES} characters")));
    }
    let code = without_comments(text)?;
    if code.trim().is_empty() {
        return Err(Error::new("the expression is empty"));
    }
    let mut open: Vec<(usize, char)> = Vec::new();
    for (at, c) in code.char_indices() {
        match c {
            ';' | '{' | '}' | '@' => {
                return Err(wrong(
                    text,
                    at,
                    &format!(
                        "`{c}` has no place in an expression, which is one value. For statements and functions write a shader"
                    ),
                ));
            }
            '(' | '[' => open.push((at, c)),
            ')' | ']' => {
                let opens = if c == ')' { '(' } else { '[' };
                match open.pop() {
                    Some((_, o)) if o == opens => {}
                    Some((_, o)) => {
                        return Err(wrong(text, at, &format!("`{c}` closes a `{o}`")));
                    }
                    None => return Err(wrong(text, at, &format!("`{c}` closes no bracket"))),
                }
            }
            _ => {}
        }
    }
    if let Some((at, c)) = open.pop() {
        return Err(wrong(text, at, &format!("`{c}` is never closed")));
    }
    if code.matches(['!', '~']).count() > MAX_NEGATIONS {
        return Err(Error::new(format!("the expression has more than {MAX_NEGATIONS} `!` and `~`")));
    }
    if let Some(at) = blank_array(&code) {
        return Err(wrong(text, at, "an array needs its values, such as array(1.0, 2.0, 3.0)"));
    }
    Ok(code)
}

/// `what` with the place `at` (a byte of `text`) as a person counts it, and that line with a mark
/// under the place.
pub(crate) fn wrong(text: &str, at: usize, what: &str) -> Error {
    let before = text.get(..at).unwrap_or(text);
    let line = before.matches('\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |n| n + 1);
    let column = before.get(start..).unwrap_or("").chars().count();
    let shown = text.lines().nth(line - 1).unwrap_or("");
    let place = if text.trim_end().contains('\n') {
        format!("line {line}, character {}", column + 1)
    } else {
        format!("character {}", column + 1)
    };
    Error::new(format!("{place}: {what}\n  {shown}\n  {}^", " ".repeat(column)))
}

/// `text` with a space for every byte of its comments, line ends kept, so that everything else
/// stays where it was.
fn without_comments(text: &str) -> Result<String, Error> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices().peekable();
    // Comments within comments still open, and where the outermost began.
    let mut depth = 0usize;
    let mut began = 0;
    let mut to_line_end = false;
    while let Some((at, c)) = chars.next() {
        let next = chars.peek().map(|(_, n)| *n);
        let pair = match (c, next) {
            ('/', Some('/')) if depth == 0 && !to_line_end => {
                to_line_end = true;
                true
            }
            ('/', Some('*')) if !to_line_end => {
                if depth == 0 {
                    began = at;
                }
                depth += 1;
                true
            }
            ('*', Some('/')) if depth > 0 => {
                depth -= 1;
                true
            }
            _ => false,
        };
        if pair {
            chars.next();
            out.push_str("  ");
        } else if c == '\n' {
            to_line_end = false;
            out.push(c);
        } else if depth > 0 || to_line_end {
            out.push_str(&" ".repeat(c.len_utf8()));
        } else {
            out.push(c);
        }
    }
    if depth > 0 {
        return Err(wrong(text, began, "this comment is never closed"));
    }
    Ok(out)
}

/// Where `code` makes an array without naming its values, `array<f32, 60000>()`. A few characters
/// make one of any size that way, and the Direct3D compiler works on it for minutes.
fn blank_array(code: &str) -> Option<usize> {
    let at = code.find("array")?;
    let dense: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    dense.contains(">()").then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expression_cannot_leave_its_place() {
        for (text, says) in [
            ("1.0); } fn more() { loop { } } fn x() { let y = (1.0", "character 4: `)` closes no bracket"),
            ("1.0;", "character 4: `;` has no place"),
            ("a + { b }", "character 5: `{` has no place"),
            ("@fragment", "character 1: `@` has no place"),
            ("(a + b", "character 1: `(` is never closed"),
            ("vec2f(a, b]", "`]` closes a `(`"),
            ("a /* b", "character 3: this comment is never closed"),
            ("a\n  + (b\n", "line 2, character 5: `(` is never closed"),
            ("  \n ", "is empty"),
            ("// nothing else", "is empty"),
            ("array<f32, 60000>( )[0]", "an array needs its values"),
        ] {
            let e = check(text).unwrap_err().0;
            assert!(e.contains(says), "{text}: {e}");
        }
        assert!(check(&"!".repeat(4000)).is_err());
        assert!(check(&" ".repeat(MAX_BYTES + 1)).unwrap_err().0.contains("longer"));
        // The mark stands under the place, also after letters of several bytes.
        assert_eq!(wrong("ü + ]", 5, "x").0, "character 5: x\n  ü + ]\n      ^");
    }

    #[test]
    fn what_is_an_expression_passes_as_it_is() {
        for text in [
            "position.z + sin(time) * 0.1",
            "select(a, b, a < b && !(c > d))",
            "array<vec2f, 2>(vec2f(0.0), vec2f(1.0))[index % 2u]",
            "vec3<f32>()",
        ] {
            assert_eq!(check(text).unwrap(), text);
        }
        // Comments go, brackets in them do not count, and nothing moves.
        assert_eq!(check("a // ) ;\n+ b /* ü /* } */ */ * c").unwrap(), "a       \n+ b                  * c");
        // What ends a comment in one reading and not in another: what is checked is what compiles.
        assert_eq!(check("a // \r ; }").unwrap(), "a         ");
    }
}
