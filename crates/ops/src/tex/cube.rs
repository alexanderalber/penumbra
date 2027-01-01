//! Reading `.cube` files for `tex.lookup`: the tables of Adobe's Cube LUT Specification 1.0
//! (`LUT_1D_SIZE` or `LUT_3D_SIZE`, `DOMAIN_MIN`, `DOMAIN_MAX`) and what DaVinci Resolve writes
//! (`LUT_1D_INPUT_RANGE`, `LUT_3D_INPUT_RANGE`, and a 1D table in front of the 3D one in the same
//! file, the shaper). In both, red changes fastest in a 3D table. Where real files are looser than
//! the specification the reader is too: comments anywhere, CRLF or CR line ends, a byte order mark,
//! unknown keywords such as `BMD_TITLE`.

use std::io::Read as _;
use std::path::Path;

/// Largest file read: room for the largest table with 50 characters a row.
const MAX_FILE_BYTES: u64 = 128 << 20;

/// Most rows of a 1D table, as the specification has it.
const MAX_CURVE: usize = 65536;

/// Most points per side of a 3D table. The specification allows 256 (over 400 MB of text);
/// 17, 33 and 65 are what programs write.
const MAX_CUBE: usize = 129;

/// Largest value a half float holds.
const MAX_VALUE: f32 = 65504.0;

/// One table: its points per side, and how an input value becomes a place in it, per channel:
/// `(value - low) * scale`, 0 to `size - 1`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Stage {
    pub(super) size: usize,
    pub(super) low: [f32; 3],
    pub(super) scale: [f32; 3],
}

/// The tables of a file: `curve` first where there are both. `rows` holds the curve's entries,
/// then the cube's, red fastest. Alpha is unused.
#[derive(Debug)]
pub(super) struct Cube {
    pub(super) curve: Option<Stage>,
    pub(super) cube: Option<Stage>,
    pub(super) rows: Vec<[f32; 4]>,
}

pub(super) fn load(path: &Path) -> Result<Cube, String> {
    let name = path.display();
    let file = std::fs::File::open(path).map_err(|e| format!("{name}: {e}"))?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).map_err(|e| format!("{name}: {e}"))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(format!(
            "{name}: larger than {} MiB, the most a .cube file may have",
            MAX_FILE_BYTES >> 20
        ));
    }
    parse(&bytes).map_err(|e| format!("{name}: {e}"))
}

/// The input range of a table, per channel: from, to.
type Span = ([f32; 3], [f32; 3]);

fn parse(bytes: &[u8]) -> Result<Cube, String> {
    if bytes.contains(&0) {
        return Err("not a text file in UTF-8 (UTF-16 or binary)".into());
    }
    // Only a title or a comment holds more than ASCII, so a wrong encoding there does no harm.
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let end = if text.contains('\n') { '\n' } else { '\r' };

    let (mut curve, mut cube) = (None, None);
    let (mut low, mut high) = ([0.0; 3], [1.0; 3]);
    let (mut curve_range, mut cube_range): (Option<Span>, Option<Span>) = (None, None);
    let mut total = 0;
    let mut rows: Vec<[f32; 4]> = Vec::new();
    for (i, line) in text.split(end).enumerate() {
        let n = i + 1;
        let line = line.trim();
        let Some(word) = line.split_whitespace().next().filter(|w| !w.starts_with('#')) else { continue };
        if word.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c)) || word.parse::<f32>().is_ok()
        {
            let [r, g, b] = numbers(line).map_err(|e| format!("line {n}: {e}"))?;
            if total == 0 {
                return Err(format!("line {n}: a row before LUT_1D_SIZE or LUT_3D_SIZE"));
            }
            if rows.len() == total {
                return Err(format!("line {n}: more rows than the {total} the size asks for"));
            }
            rows.push([r, g, b, 1.0].map(|v| v.clamp(-MAX_VALUE, MAX_VALUE)));
            continue;
        }
        if !rows.is_empty() {
            return Err(format!("line {n}: `{}` between the rows of the table", short(line)));
        }
        let rest = line.get(word.len()..).unwrap_or("");
        let at = |e: String| format!("line {n}: {word}: {e}");
        match word.to_ascii_uppercase().as_str() {
            "LUT_1D_SIZE" => size(&mut curve, rest, MAX_CURVE).map_err(at)?,
            "LUT_3D_SIZE" => size(&mut cube, rest, MAX_CUBE).map_err(at)?,
            "DOMAIN_MIN" => low = numbers(rest).map_err(at)?,
            "DOMAIN_MAX" => high = numbers(rest).map_err(at)?,
            "LUT_1D_INPUT_RANGE" => curve_range = Some(range(rest).map_err(at)?),
            "LUT_3D_INPUT_RANGE" => cube_range = Some(range(rest).map_err(at)?),
            "LUT_IN_VIDEO_RANGE" | "LUT_OUT_VIDEO_RANGE" => {
                return Err(at("tables for video levels (64 to 940) are not read, only full range".into()));
            }
            // A title, or a program's own note.
            _ => {}
        }
        total = curve.unwrap_or(0) + cube.map_or(0, |n| n * n * n);
    }
    if total == 0 {
        return Err("no line LUT_1D_SIZE or LUT_3D_SIZE, so this is no .cube file".into());
    }
    if rows.len() < total {
        return Err(format!("the file ends after {} of {total} rows", rows.len()));
    }
    // DOMAIN belongs to what the file takes in: the first table.
    let domain = (low, high);
    let cube_domain = if curve.is_some() { ([0.0; 3], [1.0; 3]) } else { domain };
    Ok(Cube {
        curve: curve.map(|n| stage(n, curve_range.unwrap_or(domain))).transpose()?,
        cube: cube.map(|n| stage(n, cube_range.unwrap_or(cube_domain))).transpose()?,
        rows,
    })
}

fn stage(size: usize, (low, high): Span) -> Result<Stage, String> {
    let mut scale = [0.0; 3];
    for ((scale, low), high) in scale.iter_mut().zip(low).zip(high) {
        // In f64: the difference of two large f32 may not fit one.
        *scale = ((size - 1) as f64 / (f64::from(high) - f64::from(low))) as f32;
        if !scale.is_normal() || *scale < 0.0 {
            return Err(format!("the input range from {low} to {high} is empty, turned round or too wide"));
        }
    }
    Ok(Stage { size, low, scale })
}

fn size(slot: &mut Option<usize>, text: &str, most: usize) -> Result<(), String> {
    if slot.is_some() {
        return Err("given twice".into());
    }
    match text.trim().parse() {
        Ok(n) if (2..=most).contains(&n) => {
            *slot = Some(n);
            Ok(())
        }
        _ => Err(format!("`{}` is no size from 2 to {most}", short(text.trim()))),
    }
}

fn range(text: &str) -> Result<Span, String> {
    let [low, high] = numbers(text)?;
    Ok(([low; 3], [high; 3]))
}

/// The `N` finite numbers that `text` consists of.
fn numbers<const N: usize>(text: &str) -> Result<[f32; N], String> {
    let mut out = [0.0; N];
    let mut count = 0;
    for word in text.split_whitespace() {
        let v = word.parse::<f32>().ok().filter(|v| v.is_finite());
        let v = v.ok_or_else(|| format!("`{}` is no finite number", short(word)))?;
        if let Some(slot) = out.get_mut(count) {
            *slot = v;
        }
        count += 1;
    }
    if count == N { Ok(out) } else { Err(format!("{count} numbers where {N} belong")) }
}

/// The start of a text from the file, short enough for a message.
fn short(text: &str) -> String {
    let mut s: String = text.chars().take(40).collect();
    if s.len() < text.len() {
        s.push_str("...");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: &str = "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";

    fn red(c: &Cube) -> Vec<f32> {
        c.rows.iter().map(|r| r[0]).collect()
    }

    fn error(text: &str) -> String {
        parse(text.as_bytes()).unwrap_err()
    }

    #[test]
    fn reads_what_adobe_and_resolve_write() {
        // The specification's own example, comment between the rows included.
        let c = parse(
            b"TITLE \"Demo\"\nLUT_1D_SIZE 3\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 1 2 3\n0 0 0\n# Comments can go anywhere\n0.5 1 1.5\n1 1 1\n",
        )
        .unwrap();
        assert!(c.cube.is_none());
        assert_eq!(c.curve, Some(Stage { size: 3, low: [0.0; 3], scale: [2.0, 1.0, 2.0 / 3.0] }));
        assert_eq!(c.rows[1], [0.5, 1.0, 1.5, 1.0]);

        // A shaper and a cube in one file, each with its range.
        let rows = SMALL.split_once('\n').unwrap().1;
        let both = format!(
            "LUT_1D_SIZE 2\nLUT_1D_INPUT_RANGE -1.0 3.0\nLUT_3D_SIZE 2\nLUT_3D_INPUT_RANGE 0.5 1.5\n9 9 9\n8 8 8\n{rows}"
        );
        let c = parse(both.as_bytes()).unwrap();
        assert_eq!(c.curve, Some(Stage { size: 2, low: [-1.0; 3], scale: [0.25; 3] }));
        assert_eq!(c.cube, Some(Stage { size: 2, low: [0.5; 3], scale: [1.0; 3] }));
        assert_eq!(red(&c), [9.0, 8.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0]);

        // Line ends, a byte order mark, tabs, lower case, exponents, blank lines, other
        // keywords, a title that is not UTF-8.
        for text in [
            SMALL.to_string(),
            SMALL.replace('\n', "\r\n"),
            SMALL.replace('\n', "\r"),
            format!("\u{feff}BMD_TITLE a \"b\"\n\n  {}", SMALL.replace("1 0 0", "\t1.0e0\t+0 \t-0. ")),
            SMALL.to_lowercase(),
        ] {
            let c = parse(text.as_bytes()).unwrap_or_else(|e| panic!("{text:?}: {e}"));
            assert_eq!(red(&c), [0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0]);
        }
        let mut latin = b"TITLE \"gr\xfcn\"\n".to_vec();
        latin.extend(SMALL.as_bytes());
        assert!(parse(&latin).is_ok());
    }

    #[test]
    fn a_bad_file_says_what_is_wrong_and_where() {
        for (text, want) in [
            ("", "no line LUT_1D_SIZE or LUT_3D_SIZE"),
            ("<html><body>404</body></html>", "no line LUT_1D_SIZE or LUT_3D_SIZE"),
            ("0 0 0\n", "line 1: a row before LUT_1D_SIZE"),
            ("# x\r\nLUT_3D_SIZE 1\r\n", "line 2: LUT_3D_SIZE: `1` is no size from 2 to 129"),
            ("LUT_3D_SIZE 256", "from 2 to 129"),
            ("LUT_1D_SIZE 99999999999999999999999", "from 2 to 65536"),
            ("LUT_1D_SIZE -4", "from 2 to 65536"),
            ("LUT_1D_SIZE", "`` is no size"),
            ("LUT_1D_SIZE 2\nLUT_1D_SIZE 2", "line 2: LUT_1D_SIZE: given twice"),
            ("LUT_1D_SIZE 2\n0 0 0\n", "the file ends after 1 of 2 rows"),
            ("LUT_1D_SIZE 2\n0 0 0\n1 1 1\n2 2 2\n", "line 4: more rows than the 2"),
            ("LUT_1D_SIZE 2\n0 0\n", "line 2: 2 numbers where 3 belong"),
            ("LUT_1D_SIZE 2\n0 0 0 0\n", "line 2: 4 numbers where 3 belong"),
            ("LUT_1D_SIZE 2\n0 nan 0\n", "line 2: `nan` is no finite number"),
            ("LUT_1D_SIZE 2\nnan 0 0\n", "line 2: `nan` is no finite number"),
            ("LUT_1D_SIZE 2\n0 0 0\ninf 0 0\n", "line 3: `inf` is no finite number"),
            ("LUT_1D_SIZE 2\n1e99 0 0\n", "line 2: `1e99` is no finite number"),
            ("LUT_1D_SIZE 2\n0,5 0,5 0,5\n", "line 2: `0,5` is no finite number"),
            ("LUT_1D_SIZE 2\n0 0 0\nLUT_3D_SIZE 2\n", "line 3: `LUT_3D_SIZE 2` between the rows"),
            ("LUT_1D_SIZE 2\nDOMAIN_MIN 0 0\n", "line 2: DOMAIN_MIN: 2 numbers where 3 belong"),
            ("DOMAIN_MIN 0 0 1\nLUT_1D_SIZE 2\n0 0 0\n1 1 1", "from 1 to 1 is empty"),
            ("DOMAIN_MAX 1 -1 1\nLUT_1D_SIZE 2\n0 0 0\n1 1 1", "from 0 to -1 is empty, turned round"),
            ("DOMAIN_MAX 1e-44 1 1\nLUT_1D_SIZE 2\n0 0 0\n1 1 1", "is empty"),
            ("LUT_IN_VIDEO_RANGE\n", "line 1: LUT_IN_VIDEO_RANGE: tables for video levels"),
            ("L\0U\0T\0", "UTF-16"),
        ] {
            let e = error(text);
            assert!(e.contains(want), "{text:?}: {e}");
        }
        // A whole binary in one line is not repeated in the message.
        let e = error(&format!("LUT_1D_SIZE 2\n0 0 0\n{}", "\u{fc}x".repeat(5000)));
        assert!(e.len() < 200, "{e}");
        // Huge values end where half floats do, and the widest range still has a scale.
        let c = parse(b"DOMAIN_MIN -1e37 -1e37 0\nDOMAIN_MAX 1e37 1 1\nLUT_1D_SIZE 2\n-1e37 0 0\n1e37 1 1");
        assert_eq!(red(&c.unwrap()), [-MAX_VALUE, MAX_VALUE]);
    }

    #[test]
    fn a_folder_or_a_missing_file_is_an_error() {
        let dir = penumbra_core::scratch::ScratchDir::new("cube").unwrap();
        assert!(load(&dir.join("none.cube")).unwrap_err().contains("none.cube"));
        assert!(load(&dir).is_err());
    }
}
