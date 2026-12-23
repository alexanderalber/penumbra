//! What tells a file from another one that took its name.
#![cfg_attr(windows, allow(unsafe_code))]

use std::fs::File;

/// The volume and the number the file system keeps `file` under: a file made later under the same
/// name has another one. `None` when the file system does not say.
#[cfg(windows)]
pub fn file_id(file: &File) -> Option<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open as long as `file` is borrowed, `info` is of the type asked for.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    let index = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    (ok != 0 && index != 0).then_some((u64::from(info.dwVolumeSerialNumber), index))
}

/// The volume and the number the file system keeps `file` under: a file made later under the same
/// name mostly has another one. `None` when the file system does not say.
#[cfg(unix)]
pub fn file_id(file: &File) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    file.metadata().ok().map(|m| (m.dev(), m.ino()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_keeps_its_id_and_another_one_has_its_own() {
        let dir = penumbra_core::scratch::ScratchDir::new("file-id").unwrap();
        let id = |name: &str| file_id(&File::open(dir.join(name)).unwrap());
        for name in ["a", "b"] {
            std::fs::write(dir.join(name), name).unwrap();
        }
        assert!(id("a").is_some());
        assert_eq!(id("a"), id("a"));
        assert_ne!(id("a"), id("b"));
        std::fs::rename(dir.join("a"), dir.join("c")).unwrap();
        let moved = id("c");
        std::fs::write(dir.join("a"), "a").unwrap();
        assert_ne!(id("a"), moved);
    }
}
