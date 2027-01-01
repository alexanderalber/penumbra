//! The macOS package: `penumbra.app` in a disk image, with a link to /Applications to drag it
//! onto and the README.
//!
//! In the bundle the programs and `libpyhost.dylib` are in `Contents/MacOS` and everything else
//! is in `Contents/Resources`, where the app looks for it (`penumbra_core::shipped`).
//!
//! The project has no Apple certificate. The app is signed ad hoc: that seals its files, so a
//! damaged or changed copy is noticed, and Apple silicon runs no program without a signature. It
//! names no developer and nothing is notarized, so macOS blocks a downloaded copy until the
//! user allows it. The hardened runtime stays off: under it the app could not load the user's
//! Python, which another team signed.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The bundle's name in the disk image.
const APP: &str = "penumbra.app";
const INFO_PLIST: &str = include_str!("../dist/Info.plist");
/// How often making the image is tried: now and then something on the system (Spotlight, a
/// virus scanner) still holds hdiutil's temporary volume, and it gives up with "Resource busy".
const IMAGE_TRIES: u32 = 5;

/// Where the programs go in the package's folder `stage`.
pub fn programs(stage: &Path) -> PathBuf {
    stage.join(APP).join("Contents").join("MacOS")
}

/// Where the documentation, the examples and everything else the app reads goes in `stage`.
pub fn resources(stage: &Path) -> PathBuf {
    stage.join(APP).join("Contents").join("Resources")
}

/// Completes the bundle in `stage`, which holds `binaries` and the resources by now, signs it
/// and makes the disk image `image` of the folder.
pub fn pack(root: &Path, stage: &Path, image: &Path, version: &str, binaries: &[&str]) -> Result<(), String> {
    let app = stage.join(APP);
    let programs = programs(stage);
    let icon = root.join("assets").join("app-icon").join("penumbra.icns");
    std::fs::copy(&icon, resources(stage).join("penumbra.icns"))
        .map_err(|e| format!("cannot copy {}: {e}", icon.display()))?;

    // The newest system any of the files asks for.
    let mut minimum = (0, 0);
    for file in binaries {
        minimum = minimum.max(minimum_system(&programs.join(file))?);
    }
    let plist = app.join("Contents").join("Info.plist");
    std::fs::write(&plist, info_plist(version, minimum))
        .map_err(|e| format!("cannot write {}: {e}", plist.display()))?;
    run(Command::new("plutil").arg("-lint").arg(&plist))?;

    // Copies keep Finder's notes on a file (extended attributes), which codesign refuses.
    run(Command::new("xattr").arg("-cr").arg(&app))?;
    // From the inside out: the app's signature covers the files in it. Signing the app signs
    // its main program too.
    for file in binaries.iter().filter(|f| **f != "penumbra") {
        sign(&programs.join(file))?;
    }
    sign(&app)?;
    run(Command::new("codesign").args(["--verify", "--deep", "--strict", "--verbose=2"]).arg(&app))?;

    std::os::unix::fs::symlink("/Applications", stage.join("Applications"))
        .map_err(|e| format!("cannot link to /Applications: {e}"))?;
    let volume = format!("penumbra {version}");
    let mut tries = 1;
    loop {
        let made = run(Command::new("hdiutil")
            .args(["create", "-ov", "-format", "UDZO", "-volname", &volume, "-srcfolder"])
            .arg(stage)
            .arg(image));
        match made {
            Err(e) if tries < IMAGE_TRIES => eprintln!("xtask: {e}; trying again"),
            done => return done,
        }
        std::thread::sleep(std::time::Duration::from_secs(2 * u64::from(tries)));
        tries += 1;
    }
}

fn info_plist(version: &str, minimum: (u32, u32)) -> String {
    INFO_PLIST
        .replace("{version}", version)
        .replace("{minimum_system}", &format!("{}.{}", minimum.0, minimum.1))
}

/// Signs a file or a bundle ad hoc (`-` in place of a certificate).
fn sign(path: &Path) -> Result<(), String> {
    run(Command::new("codesign").args(["--force", "--sign", "-"]).arg(path))
}

/// The oldest macOS the program or library `file` was built for.
fn minimum_system(file: &Path) -> Result<(u32, u32), String> {
    let out = Command::new("vtool")
        .arg("-show-build")
        .arg(file)
        .output()
        .map_err(|e| format!("cannot run vtool: {e}"))?;
    parse_minimum(&String::from_utf8_lossy(&out.stdout))
        .ok_or_else(|| format!("vtool names no minimum system for {}", file.display()))
}

/// The version in vtool's line `minos 11.0`.
fn parse_minimum(text: &str) -> Option<(u32, u32)> {
    let version = text.lines().find_map(|l| l.trim().strip_prefix("minos "))?;
    let mut parts = version.trim().split('.').map(str::parse);
    let major = parts.next()?.ok()?;
    Some((major, parts.next().unwrap_or(Ok(0)).ok()?))
}

fn run(command: &mut Command) -> Result<(), String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let status = command.status().map_err(|e| format!("cannot run {program}: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("{program} failed ({status})")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAMS: [&str; 3] = ["penumbra", "penumbra-cli", "libpyhost.dylib"];

    #[test]
    fn the_minimum_system_is_read_from_vtool() {
        let text = "x:\nLoad command 9\n      cmd LC_BUILD_VERSION\n platform MACOS\n    minos 11.0\n      sdk 15.2\n";
        assert_eq!(parse_minimum(text), Some((11, 0)));
        assert_eq!(parse_minimum("    minos 13"), Some((13, 0)));
        assert_eq!(parse_minimum("no such line"), None);
    }

    /// The whole package with stand-ins for the programs: laid out as the app expects, signed,
    /// and complete again when it is copied out of the mounted image.
    #[test]
    fn the_image_holds_a_signed_app() {
        let dir = std::env::temp_dir().join(format!("penumbra-xtask-dmg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let stage = dir.join("stage");
        std::fs::create_dir_all(programs(&stage)).unwrap();
        std::fs::create_dir_all(resources(&stage).join("docs")).unwrap();
        for file in PROGRAMS {
            // Any program will do; this one is built for this machine.
            std::fs::copy(std::env::current_exe().unwrap(), programs(&stage).join(file)).unwrap();
        }
        std::fs::write(resources(&stage).join("docs/penumbra.html"), "docs").unwrap();
        std::fs::write(stage.join("README.txt"), "readme").unwrap();
        let image = dir.join("test.dmg");
        pack(crate::root().unwrap(), &stage, &image, "1.2.3", &PROGRAMS).unwrap();

        let volume = dir.join("volume");
        run(Command::new("hdiutil")
            .args(["attach", "-quiet", "-nobrowse", "-readonly", "-mountpoint"])
            .arg(&volume)
            .arg(&image))
        .unwrap();
        // Looked at after the image is detached again, so a failure leaves nothing mounted.
        let copied = run(Command::new("ditto").arg(volume.join(APP)).arg(dir.join(APP)));
        let link = std::fs::read_link(volume.join("Applications"));
        let readme = std::fs::read_to_string(volume.join("README.txt"));
        run(Command::new("hdiutil").args(["detach", "-quiet", "-force"]).arg(&volume)).unwrap();

        copied.unwrap();
        assert_eq!(link.unwrap(), Path::new("/Applications"));
        assert_eq!(readme.unwrap(), "readme");
        let app = dir.join(APP);
        run(Command::new("codesign").args(["--verify", "--deep", "--strict"]).arg(&app)).unwrap();
        assert!(app.join("Contents/Resources/docs/penumbra.html").is_file());
        assert!(app.join("Contents/Resources/penumbra.icns").is_file());
        let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
        assert!(plist.contains("<string>1.2.3</string>") && !plist.contains('{'), "{plist}");
        // One more file in the bundle is noticed.
        std::fs::write(app.join("Contents/Resources/new"), "").unwrap();
        assert!(run(Command::new("codesign").args(["--verify", "--strict"]).arg(&app)).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
