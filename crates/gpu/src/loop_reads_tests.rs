use super::*;

fn reads(source: &str) -> Vec<LoopRead> {
    let module =
        naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), Default::default())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
    find(&module, &info, source, source.len())
}

fn names(source: &str) -> Vec<String> {
    reads(source).into_iter().map(|r| r.name).collect()
}

const FRAGMENT: &str = "@fragment fn main(@builtin(position) p: vec4f) -> @location(0) vec4f {\n";

#[test]
fn private_arrays_read_by_the_loop_counter_are_found_with_their_lines() {
    let src = format!(
        "var<private> axes: array<mat3x3f, 6>;
var<private> pos: array<vec3f, 6>;
{FRAGMENT}    var s = vec3f(0.0);
    for (var i = 0; i < 6; i++) {{
        s += axes[i] * p.xyz;
        s -= pos[i];
    }}
    return vec4f(s, 1.0);
}}
"
    );
    let found = reads(&src);
    assert_eq!(
        found,
        vec![
            LoopRead { name: "axes".into(), line: 6, reads: 3 },
            LoopRead { name: "pos".into(), line: 7, reads: 1 }
        ]
    );
    let text = warning(&found).unwrap();
    assert!(text.contains("`axes` (line 6), `pos` (line 7)"), "{text}");
    // The matrices alone are three reads: below the limit.
    assert_eq!(warning(&found[..1]), None);
}

#[test]
fn a_function_local_array_and_a_while_loop_count_too() {
    let src = format!(
        "{FRAGMENT}    var table = array<vec4f, 4>(vec4f(1.0), vec4f(2.0), vec4f(3.0), vec4f(4.0));
    var s = vec4f(0.0);
    var i = u32(p.x) % 4u;
    while i < 4u {{
        s += table[i];
        i++;
    }}
    return s;
}}
"
    );
    assert_eq!(names(&src), ["table"]);
}

#[test]
fn a_read_in_a_function_a_loop_calls_counts() {
    let src = format!(
        "var<private> pos: array<vec3f, 8>;
fn at(i: i32) -> vec3f {{
    return pos[i];
}}
fn far(i: i32, p: vec3f) -> f32 {{
    return length(p - at(i));
}}
{FRAGMENT}    var d = 0.0;
    for (var i = 0; i < 8; i++) {{
        d += far(i, p.xyz);
    }}
    return vec4f(d);
}}
"
    );
    assert_eq!(names(&src), ["pos"]);
}

#[test]
fn a_constant_index_does_not_count() {
    let src = format!(
        "var<private> axes: array<mat3x3f, 6>;
const K: i32 = 2;
{FRAGMENT}    var s = vec3f(0.0);
    for (var i = 0; i < 6; i++) {{
        s += axes[3] * p.xyz + axes[K] * s;
    }}
    return vec4f(s, 1.0);
}}
"
    );
    assert!(names(&src).is_empty());
}

#[test]
fn a_uniform_storage_or_workgroup_array_does_not_count() {
    let src = "struct U { rows: array<vec4f, 64> }
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var<storage, read> s: array<vec4f, 64>;
@group(0) @binding(2) var<storage, read_write> o: array<vec4f>;
var<workgroup> w: array<vec4f, 64>;
@compute @workgroup_size(64) fn main(@builtin(local_invocation_index) l: u32) {
    w[l] = s[l];
    workgroupBarrier();
    var sum = vec4f(0.0);
    for (var i = 0u; i < 64u; i++) {
        sum += u.rows[i] + s[i] + w[i];
    }
    o[l] = sum;
}
";
    assert!(names(src).is_empty());
}

#[test]
fn a_read_outside_any_loop_and_a_write_inside_one_do_not_count() {
    let src = format!(
        "var<private> axes: array<mat3x3f, 6>;
{FRAGMENT}    for (var i = 0; i < 6; i++) {{
        axes[i] = mat3x3f(vec3f(f32(i)), vec3f(1.0), vec3f(0.0));
    }}
    let k = i32(p.x) % 6;
    return vec4f(axes[k] * p.xyz, 1.0);
}}
"
    );
    assert!(names(&src).is_empty());
}

#[test]
fn a_vector_read_by_a_loop_index_is_no_array() {
    let src = format!(
        "{FRAGMENT}    var v = p;
    var s = 0.0;
    for (var i = 0; i < 4; i++) {{
        s += v[i];
    }}
    return vec4f(s);
}}
"
    );
    assert!(names(&src).is_empty());
}

#[test]
fn reads_after_the_users_part_of_the_source_do_not_count() {
    let user = format!("{FRAGMENT}    return helper(p);\n}}\n");
    let prelude = "var<private> pal: array<vec4f, 32>;
fn helper(p: vec4f) -> vec4f {
    var s = vec4f(0.0);
    for (var i = 0; i < 32; i++) { s += pal[i]; }
    return s * p;
}
";
    let full = format!("{user}{prelude}");
    let module = naga::front::wgsl::parse_str(&full).unwrap();
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), Default::default())
        .validate(&module)
        .unwrap();
    assert!(find(&module, &info, &full, user.len()).is_empty());
    assert_eq!(find(&module, &info, &full, full.len()).len(), 1);
}

#[test]
fn one_array_finds_a_read_but_no_warning() {
    let src = format!(
        "var<private> colour: array<vec3f, 6>;
{FRAGMENT}    var c = vec3f(0.0);
    for (var i = 0; i < 6; i++) {{
        c += colour[i];
    }}
    return vec4f(c, 1.0);
}}
"
    );
    let found = reads(&src);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].reads, 1);
    assert_eq!(warning(&found), None);
}

/// The node kind a shipped shader file is for, told by its text: a material defines a hook, a
/// texture shader has an entry point, a points program has neither.
fn full_source_of(source: &str) -> Result<String, String> {
    let defines = |name: &str| source.contains(&format!("fn {name}("));
    if defines("pn_surface") || defines("pn_vertex") {
        let header = crate::header::parse(source).map_err(|e| e.0)?;
        Ok(crate::render::program::full_source(source, &header.params))
    } else if source.contains("@fragment") || source.contains("@compute") {
        let header = crate::header::parse(source).map_err(|e| e.0)?;
        Ok(crate::pass::full_source(source, &header.params, crate::FORMAT))
    } else {
        use crate::points::AttrType;
        use crate::points::program::{Shape, Spec, generate_near, parse_header};
        let header = parse_header(source).map_err(|e| e.0)?;
        let spec = Spec {
            label: "shipped".into(),
            source: source.to_string(),
            decls: header.decls,
            params: header.params,
        };
        let shape = Shape::new(&[
            ("position", AttrType::Vec3),
            ("normal", AttrType::Vec3),
            ("uv", AttrType::Vec2),
            ("color", AttrType::Vec4),
            ("velocity", AttrType::Vec3),
            ("weight", AttrType::F32),
        ]);
        let generated = generate_near(&spec, &shape, 8, header.near.is_some()).map_err(|e| e.0)?;
        Ok(crate::compute::full_source(generated.source(), generated.params()))
    }
}

fn wgsl_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            wgsl_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "wgsl") {
            out.push(path);
        }
    }
}

/// No shipped example or library shader gets the warning. Several read one to three arrays in a
/// loop (the raymarch example its colours, the sand step three arrays of four), below the limit.
#[test]
fn no_shipped_shader_gets_the_loop_index_warning() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    wgsl_files(&repo.join("examples"), &mut files);
    wgsl_files(&repo.join("library"), &mut files);
    assert!(files.len() > 100, "{}", files.len());
    let mut warned = Vec::new();
    let mut found = Vec::new();
    for file in &files {
        let source = std::fs::read_to_string(file).unwrap();
        let full = full_source_of(&source).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        let module = naga::front::wgsl::parse_str(&full)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string_with_path(&full, &file.display().to_string())));
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), Default::default())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string_with_path(&full, &file.display().to_string())));
        let reads = find(&module, &info, &full, source.len());
        if let Some(w) = warning(&reads) {
            warned.push(format!("{}: {w}", file.display()));
        }
        if !reads.is_empty() {
            found.push(format!("{}: {reads:?}", file.display()));
        }
    }
    eprintln!("{} files; reads below the limit:\n{}", files.len(), found.join("\n"));
    assert!(warned.is_empty(), "{}", warned.join("\n"));
}
