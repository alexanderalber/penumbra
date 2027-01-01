//! The Debian package of the folder `dist` made on Linux. The folder goes to
//! `/usr/lib/penumbra` as it is, with links in `/usr/bin`: Linux names a program by its real
//! file, so the app finds the docs, the examples and the rest beside it also when it is started
//! through a link (`penumbra_core::shipped`).

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

const CONTROL: &str = include_str!("../dist/deb-control");
const DESKTOP: &str = include_str!("../dist/penumbra.desktop");

/// Packs the folder `target/dist/penumbra-VERSION-linux-ARCH` as a `.deb` beside it.
pub fn pack(root: &Path, platform: &str, version: &str) -> Result<PathBuf, String> {
    let dist = root.join("target").join("dist");
    let name = format!("penumbra-{version}-{platform}");
    let from = dist.join(&name);
    if !from.join("penumbra").is_file() {
        return Err(format!("{} is missing; `cargo xtask dist` makes it", from.display()));
    }
    let stage = dist.join(format!("{name}-deb"));
    if stage.exists() {
        std::fs::remove_dir_all(&stage).map_err(|e| format!("cannot clear {}: {e}", stage.display()))?;
    }
    let lib = stage.join("usr/lib/penumbra");
    crate::copy_dir(&from, &lib)?;
    // It tells how to start from an unpacked folder.
    std::fs::remove_file(lib.join("README.txt")).map_err(|e| format!("cannot remove README.txt: {e}"))?;

    let bin = stage.join("usr/bin");
    make_dir(&bin)?;
    for program in ["penumbra", "penumbra-cli"] {
        symlink(Path::new("../lib/penumbra").join(program), bin.join(program))
            .map_err(|e| format!("cannot link {program}: {e}"))?;
    }
    write(&stage.join("usr/share/applications/penumbra.desktop"), DESKTOP)?;
    let icons = stage.join("usr/share/icons/hicolor");
    let drawn = root.join("assets").join("app-icon");
    copy(&drawn.join("penumbra.png"), &icons.join("256x256/apps/penumbra.png"))?;
    copy(&drawn.join("penumbra.svg"), &icons.join("scalable/apps/penumbra.svg"))?;
    let mut copyright = String::from(
        "penumbra is licensed under the MIT license or the Apache License 2.0, at your option.\n\
         The components it is built from: /usr/lib/penumbra/THIRD-PARTY-NOTICES.html\n\n",
    );
    for licence in ["LICENSE-MIT", "LICENSE-APACHE"] {
        let file = root.join(licence);
        copyright.push_str(
            &std::fs::read_to_string(&file).map_err(|e| format!("cannot read {}: {e}", file.display()))?,
        );
        copyright.push('\n');
    }
    write(&stage.join("usr/share/doc/penumbra/copyright"), &copyright)?;

    let size = set_modes(&stage)?;
    let control = CONTROL
        .replace("{version}", version)
        .replace("{architecture}", architecture()?)
        .replace("{size}", &size.div_ceil(1024).to_string());
    write(&stage.join("DEBIAN/control"), &control)?;
    set_modes(&stage.join("DEBIAN"))?;

    let package = dist.join(format!("{name}.deb"));
    let status = Command::new("dpkg-deb")
        .args(["--root-owner-group", "-Zxz", "--build"])
        .args([&stage, &package])
        .status()
        .map_err(|e| format!("cannot run dpkg-deb: {e}"))?;
    if !status.success() {
        return Err(format!("dpkg-deb failed ({status})"));
    }
    std::fs::remove_dir_all(&stage).map_err(|e| format!("cannot remove {}: {e}", stage.display()))?;
    Ok(package)
}

/// Debian's name for the processor.
fn architecture() -> Result<&'static str, String> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("amd64"),
        "aarch64" => Ok("arm64"),
        other => Err(format!("no Debian package for {other}")),
    }
}

/// Gives everything in `dir` the rights an installed file has, whatever the checkout's are, and
/// returns the size of the files in bytes.
fn set_modes(dir: &Path) -> Result<u64, String> {
    let fail = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let set = |p: &Path, mode| {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).map_err(|e| fail(p, e))
    };
    set(dir, 0o755)?;
    let mut size = 0;
    for entry in std::fs::read_dir(dir).map_err(|e| fail(dir, e))? {
        let path = entry.map_err(|e| fail(dir, e))?.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|e| fail(&path, e))?;
        if meta.is_symlink() {
            continue;
        }
        if meta.is_dir() {
            size += set_modes(&path)?;
            continue;
        }
        let program = path.file_name().is_some_and(|n| n == "penumbra" || n == "penumbra-cli");
        set(&path, if program { 0o755 } else { 0o644 })?;
        size += meta.len();
    }
    Ok(size)
}

fn make_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))
}

fn write(file: &Path, text: &str) -> Result<(), String> {
    file.parent().map_or(Ok(()), make_dir)?;
    std::fs::write(file, text).map_err(|e| format!("cannot write {}: {e}", file.display()))
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    to.parent().map_or(Ok(()), make_dir)?;
    std::fs::copy(from, to).map(|_| ()).map_err(|e| format!("cannot copy {}: {e}", from.display()))
}
