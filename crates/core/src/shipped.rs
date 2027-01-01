//! Where the files that ship with penumbra lie: the documentation, the examples, the content
//! library, the beat network and the licences.
//!
//! - Windows and Linux packages: beside the executable.
//! - macOS: the executable is `penumbra.app/Contents/MacOS/penumbra`, and the files are in
//!   `penumbra.app/Contents/Resources`. Nothing may be written in there: a changed file breaks
//!   the app's signature.
//! - A checkout: a few directories above the executable (`target/debug`, for tests
//!   `target/debug/deps` or `target/debug/build/<package>/<hash>/out`).

use std::path::{Path, PathBuf};

/// How many directories above the executable's own are looked in.
const SEARCH_DEPTH: usize = 5;

/// This program's file. On macOS with every link on the way followed, so an app started through
/// a link finds its bundle; Linux does that by itself.
pub fn executable() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(if cfg!(target_os = "macos") { exe.canonicalize().unwrap_or(exe) } else { exe })
}

/// The directories shipped files are looked for in, the nearest first; none when the system
/// does not say where the executable is.
pub fn places() -> Vec<PathBuf> {
    executable().map(|exe| places_for(&exe)).unwrap_or_default()
}

/// The app bundle (`penumbra.app`) this program runs from, if it does.
pub fn bundle() -> Option<PathBuf> {
    bundle_of(&executable().ok()?)
}

/// [`places`] for the executable `exe`. An app bundle has everything in its `Resources`, so
/// nothing is looked for around it.
fn places_for(exe: &Path) -> Vec<PathBuf> {
    match bundle_of(exe) {
        Some(app) => vec![app.join("Contents").join("Resources")],
        None => exe.ancestors().skip(1).take(SEARCH_DEPTH + 1).map(Path::to_path_buf).collect(),
    }
}

/// The bundle `exe` is a program of: the directory holding `Contents/MacOS/<exe>`.
fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let programs = exe.parent().filter(|d| d.ends_with("Contents/MacOS"))?;
    programs.ancestors().nth(2).filter(|app| app.file_name().is_some()).map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::ScratchDir;

    /// What the app looks for, by its path below one of the [`places`].
    const SHIPPED: [&str; 5] = [
        "assets/models/beat.safetensors",
        "examples/demo/project.ron",
        "library/glow/glow.comp.ron",
        "docs/penumbra.html",
        "THIRD-PARTY-NOTICES.html",
    ];

    fn touch(file: &Path) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"").unwrap();
    }

    /// Every shipped file put into `root` is the one found from the executable `exe`.
    #[track_caller]
    fn finds_all(exe: &Path, root: &Path) {
        for file in SHIPPED {
            touch(&root.join(file));
            let found = places_for(exe).into_iter().map(|d| d.join(file)).find(|f| f.is_file());
            assert_eq!(found, Some(root.join(file)));
        }
    }

    #[test]
    fn an_app_bundle_has_them_in_resources() {
        let dir = ScratchDir::new("shipped-bundle").unwrap();
        let app = dir.join("penumbra.app");
        let exe = app.join("Contents/MacOS/penumbra");
        // Files of the same name around the bundle belong to something else.
        for file in SHIPPED {
            touch(&dir.join(file));
        }
        finds_all(&exe, &app.join("Contents/Resources"));
        assert_eq!(bundle_of(&exe), Some(app.clone()));
        assert_eq!(bundle_of(&app.join("Contents/MacOS/penumbra-cli")), Some(app));
    }

    #[test]
    fn a_package_has_them_beside_the_executable() {
        let dir = ScratchDir::new("shipped-package").unwrap();
        let exe = dir.join("penumbra");
        finds_all(&exe, &dir);
        assert_eq!(bundle_of(&exe), None);
    }

    #[test]
    fn a_checkout_has_them_above_the_build() {
        for build in ["target/debug", "target/debug/deps", "target/x86_64-pc-windows-msvc/release/deps"] {
            let dir = ScratchDir::new("shipped-checkout").unwrap();
            finds_all(&dir.join(build).join("penumbra"), &dir);
        }
    }

    #[test]
    fn the_nearest_one_wins() {
        let dir = ScratchDir::new("shipped-nearest").unwrap();
        touch(&dir.join("docs/penumbra.html"));
        finds_all(&dir.join("package/penumbra"), &dir.join("package"));
    }

    #[test]
    fn other_places_are_no_bundle() {
        for exe in
            ["/opt/MacOS/penumbra", "/Contents/MacOS/penumbra", "/a/Contents/Helpers/penumbra", "penumbra"]
        {
            assert_eq!(bundle_of(Path::new(exe)), None, "{exe}");
        }
    }
}
