//! Copying a folder without touching what others have in the target ("save copy as", a fresh
//! example).
//!
//! Other programs may put files into the target folder at any time. So only files and folders that
//! are not there yet are made, and a copy that fails deletes nothing: no look at a file can tell
//! for sure that it is still the one the copy made.

use std::fs::{File, OpenOptions};
use std::io::{BufReader, ErrorKind, Read};
use std::path::Path;

use penumbra_core::Error;
use penumbra_project::{FILE_NAME, TEMP_NAME};

/// Bytes read at once.
const CHUNK: usize = 1 << 20;

fn fail(path: &Path, e: std::io::Error) -> Error {
    if e.kind() == ErrorKind::AlreadyExists {
        return Error::new(format!("{} was put there by something else meanwhile", path.display()));
    }
    Error::new(format!("{}: {e}", path.display()))
}

/// An error when `dir` holds something. A missing folder is empty.
pub fn refuse_occupied(dir: &Path) -> Result<(), Error> {
    match std::fs::read_dir(dir).map(|mut entries| entries.next().is_some()) {
        Ok(false) => Ok(()),
        Ok(true) => Err(Error::new(format!("{} is not empty; pick a new or empty folder", dir.display()))),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(fail(dir, e)),
    }
}

/// Makes the folder `target` with those above it, or takes the empty one there is.
pub fn begin(target: &Path) -> Result<(), Error> {
    refuse_occupied(target)?;
    std::fs::create_dir_all(target).map_err(|e| fail(target, e))
}

/// Makes the folder `dir`.
pub fn dir(dir: &Path) -> Result<(), Error> {
    std::fs::create_dir(dir).map_err(|e| fail(dir, e))
}

/// Copies what is in the folder `from` into the folder `to`, except the entries of `from` itself
/// named in `skip`. Links are left out.
pub fn tree(from: &Path, to: &Path, skip: &[&str]) -> Result<(), Error> {
    for entry in std::fs::read_dir(from).map_err(|e| fail(from, e))? {
        let entry = entry.map_err(|e| fail(from, e))?;
        if entry.file_name().to_str().is_some_and(|n| skip.contains(&n)) {
            continue;
        }
        let (path, to) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type().map_err(|e| fail(&path, e))?;
        if kind.is_dir() {
            dir(&to)?;
            tree(&path, &to, &[])?;
        } else if kind.is_file() {
            file(&path, &to)?;
        }
    }
    Ok(())
}

/// Opens the new file `to`; an error when there is one.
fn create(to: &Path) -> Result<File, Error> {
    OpenOptions::new().write(true).create_new(true).open(to).map_err(|e| fail(to, e))
}

fn fill(out: &mut File, from: impl Read) -> std::io::Result<()> {
    std::io::copy(&mut BufReader::with_capacity(CHUNK, from), out).map(|_| ())
}

/// Copies the file `from` to `to`, with its time and permissions.
pub fn file(from: &Path, to: &Path) -> Result<(), Error> {
    let source = File::open(from).map_err(|e| fail(from, e))?;
    let meta = source.metadata().map_err(|e| fail(from, e))?;
    let mut out = create(to)?;
    fill(&mut out, source)
        .map_err(|e| Error::new(format!("cannot copy {} to {}: {e}", from.display(), to.display())))?;
    if let Ok(time) = meta.modified() {
        out.set_modified(time).ok();
    }
    out.set_permissions(meta.permissions()).ok();
    Ok(())
}

/// Writes what `from` gives as the project file of `dir`. When that fails halfway, what is there is
/// called [`TEMP_NAME`], so that the folder is no project.
pub fn project_file(dir: &Path, from: impl Read) -> Result<(), Error> {
    let to = dir.join(FILE_NAME);
    let mut out = create(&to)?;
    let done = fill(&mut out, from).and_then(|()| out.sync_all());
    drop(out);
    done.map_err(|e| {
        std::fs::rename(&to, dir.join(TEMP_NAME)).ok();
        fail(&to, e)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use penumbra_core::scratch::ScratchDir;

    fn read(path: impl AsRef<Path>) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn a_folder_is_copied_whole_and_over_nothing() {
        let root = ScratchDir::new("copying-tree").unwrap();
        let (from, to) = (root.join("from"), root.join("made/to"));
        std::fs::create_dir_all(from.join("sub/deep")).unwrap();
        for file in ["a.wgsl", "sub/b.png", "sub/deep/c.txt", "skipped"] {
            std::fs::write(from.join(file), file).unwrap();
        }
        begin(&to).unwrap();
        tree(&from, &to, &["skipped"]).unwrap();
        assert_eq!(read(to.join("sub/deep/c.txt")), "sub/deep/c.txt");
        assert!(!to.join("skipped").exists());
        let time = |p: &Path| std::fs::metadata(p.join("sub/b.png")).unwrap().modified().unwrap();
        assert_eq!(time(&to), time(&from));

        assert!(begin(&to).unwrap_err().0.contains("not empty"));
        std::fs::write(to.join("a.wgsl"), "mine").unwrap();
        let e = file(&from.join("a.wgsl"), &to.join("a.wgsl")).unwrap_err().0;
        assert!(e.contains("a.wgsl was put there by something else"), "{e}");
        assert_eq!(read(to.join("a.wgsl")), "mine");
        std::fs::write(to.join(FILE_NAME), "mine").unwrap();
        assert!(project_file(&to, &b"(version: 2)"[..]).is_err());
        assert_eq!(read(to.join(FILE_NAME)), "mine");
        assert!(!to.join(TEMP_NAME).exists());
    }

    #[test]
    fn half_a_project_file_makes_no_project() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("the disk is full"))
            }
        }
        let root = ScratchDir::new("copying-half").unwrap();
        let e = project_file(root.path(), (&b"(version"[..]).chain(Broken)).unwrap_err().0;
        assert!(e.contains("the disk is full"), "{e}");
        assert!(!root.join(FILE_NAME).exists());
        assert_eq!(read(root.join(TEMP_NAME)), "(version");
    }
}
