//! What a typed expression gives, found before its shader is compiled for the GPU: how many
//! numbers, or the error in words and the place it is about, for a node that builds a pass
//! around the expression.

use std::error::Error as _;
use std::ops::Range;

use naga::TypeInner;
use penumbra_core::ParamSpec;

use crate::{FORMAT, pass};

/// An error in a shader's source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub message: String,
    /// The bytes of the source it is about, where the compiler names any.
    pub at: Option<Range<usize>>,
}

/// How many numbers `let NAME = ...` in the fragment entry point `main` of `source` holds: 1, or 2
/// to 4 for a vector. Whole numbers and bools count as numbers. `source` is a pass as
/// [`crate::Pass::compile`] takes it, with the same `params`; nothing is compiled for the GPU.
pub fn width(source: &str, params: &[ParamSpec], name: &str) -> Result<u32, Problem> {
    let full = pass::full_source(source, params, FORMAT);
    let module = naga::front::wgsl::parse_str(&full).map_err(|e| {
        let mut message = e.message().to_string();
        for note in e.notes() {
            message.push_str(&format!(" ({note})"));
        }
        Problem { message, at: e.labels().next().and_then(|(span, _)| span.to_range()) }
    })?;
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), Default::default())
        .validate(&module)
        .map_err(|e| {
            let at = e.spans().next().and_then(|(span, _)| span.to_range());
            // The outer errors only say which function is invalid, the innermost says why.
            let error = e.into_inner();
            let mut message = error.to_string();
            let mut cause = error.source();
            while let Some(c) = cause {
                message = c.to_string();
                cause = c.source();
            }
            Problem { message: in_words(message), at }
        })?;
    let other = |what: &str| Problem { message: what.to_string(), at: None };
    let entry = module
        .entry_points
        .iter()
        .position(|e| e.name == "main")
        .ok_or_else(|| other("the source has no entry point `main`"))?;
    let handle = module
        .entry_points
        .get(entry)
        .and_then(|e| e.function.named_expressions.iter().find(|(_, n)| n.as_str() == name))
        .map(|(h, _)| *h)
        .ok_or_else(|| other("the source has no such value"))?;
    match info.get_entry_point(entry)[handle].ty.inner_with(&module.types) {
        TypeInner::Scalar(_) => Ok(1),
        TypeInner::Vector { size, .. } => Ok(u32::from(u8::from(*size))),
        TypeInner::Matrix { .. } => Err(other("this gives a matrix; a number or a vector is needed")),
        _ => Err(other("this gives neither a number nor a vector")),
    }
}

/// `message` with naga's picture of a type, `Vector { size: Bi, scalar: ... }`, as the name a
/// shader gives it, `vec2f`.
fn in_words(mut message: String) -> String {
    for (kind, width, name, short) in [
        ("Float", 4, "f32", "f"),
        ("Sint", 4, "i32", "i"),
        ("Uint", 4, "u32", "u"),
        ("Bool", 1, "bool", "<bool>"),
    ] {
        let scalar = format!("Scalar {{ kind: {kind}, width: {width} }}");
        for (size, n) in [("Bi", 2), ("Tri", 3), ("Quad", 4)] {
            message = message
                .replace(&format!("Vector {{ size: {size}, scalar: {scalar} }}"), &format!("vec{n}{short}"));
        }
        message = message.replace(&format!("Scalar({scalar})"), name).replace(&scalar, name);
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(expression: &str) -> Result<u32, Problem> {
        let source = format!(
            "@fragment\nfn main(v: PnVertex) -> @location(0) vec4f {{\n    let value = (\n{expression}\n);\n    return vec4f(0.0);\n}}\n"
        );
        width(&source, &[], "value")
    }

    #[test]
    fn the_width_of_an_expression_is_known() {
        for (e, n) in [
            ("1.0", 1),
            ("3", 1),
            ("v.uv.x > 0.5", 1),
            ("v.uv", 2),
            ("vec3i(1)", 3),
            ("textureLoad(in0, vec2i(0), 0)", 4),
        ] {
            assert_eq!(of(e), Ok(n), "{e}");
        }
        assert!(of("mat2x2f(1.0, 0.0, 0.0, 1.0)").unwrap_err().message.contains("matrix"));
        assert!(of("v").unwrap_err().message.contains("neither"));
    }

    #[test]
    fn an_error_names_its_place() {
        let e = of("1.0 + foo").unwrap_err();
        assert!(e.message.contains("foo"), "{e:?}");
        assert_eq!(e.at.map(|r| r.len()), Some(3));
        // Found by the validator.
        let e = of("vec3f(v.uv > vec2f(0.5), 1.0)").unwrap_err();
        assert!(e.at.is_some() && !e.message.contains("Entry point"), "{e:?}");
        // With the types as a shader names them.
        let e = of("v.uv + vec3f(1.0)").unwrap_err();
        assert!(e.message.contains("vec2f") && e.message.contains("vec3f"), "{e:?}");
    }
}
