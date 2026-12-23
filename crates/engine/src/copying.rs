//! Copying a folder in a way that can be taken back ("save copy as", a fresh example).
//!
//! Other programs may put files into the target folder at any time. [`Copying`] therefore only makes
//! files and folders that are not there yet, and notes each one. When the copy fails,
//! [`Copying::undo`] deletes what it noted and nothing else: no folder is cleared, a folder goes only
//! when it is empty, no link is followed, and a file that was changed or replaced since stays.
//! What it cannot tell for sure stays too, and the caller hears about it.

use std::collections::BTreeMap;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use penumbra_core::Error;
use penumbra_system::file_id;

/// Bytes read at once.
const CHUNK: usize = 1 << 20;

/// What tells the file or folder made from one that took its name.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    dir: bool,
    link: bool,
    id: (u64, u64),
    created: Option<SystemTime>,
    /// Of a file: its length and when it was written. A folder changes with what is in it.
    content: Option<(u64, SystemTime, Changed)>,
}

/// When a file's content or attributes changed last, on systems that tell.
type Changed = Option<(i64, i64)>;

#[cfg(unix)]
fn changed(m: &Metadata) -> Changed {
    use std::os::unix::fs::MetadataExt;
    Some((m.ctime(), m.ctime_nsec()))
}

#[cfg(not(unix))]
fn changed(_: &Metadata) -> Changed {
    None
}

impl Stamp {
    /// `None` when the system does not tell enough.
    fn of(file: &File) -> Option<Stamp> {
        let m = file.metadata().ok()?;
        let content = if m.is_dir() { None } else { Some((m.len(), m.modified().ok()?, changed(&m))) };
        Some(Stamp {
            dir: m.is_dir(),
            link: m.file_type().is_symlink(),
            id: file_id(file)?,
            created: m.created().ok(),
            content,
        })
    }
}

/// Opens what lies at `path` itself, a link included, to look at it. While it is open, a folder
/// keeps its name and nobody writes to a file; one that is being written does not open.
#[cfg(windows)]
fn hold(path: &Path, dir: bool) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const SHARE_READ: u32 = 1;
    const SHARE_WRITE: u32 = 2;
    const SHARE_DELETE: u32 = 4;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ | if dir { SHARE_WRITE } else { SHARE_DELETE })
        .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
        .open(path)
}

/// Opens what lies at `path` to look at it; an error for a link.
#[cfg(not(windows))]
fn hold(path: &Path, _dir: bool) -> std::io::Result<File> {
    let kind = std::fs::symlink_metadata(path)?.file_type();
    if !kind.is_dir() && !kind.is_file() {
        return Err(std::io::Error::other("neither a file nor a folder"));
    }
    File::open(path)
}

/// Something in the target folder and what it looked like when it was finished.
#[derive(Debug)]
struct Made {
    path: PathBuf,
    /// `None`: unknown, so it is never deleted.
    stamp: Option<Stamp>,
}

/// A copy under way.
#[derive(Debug)]
pub struct Copying {
    target: PathBuf,
    /// The folders written to, each after the one it is in; `true`: made by this copy.
    dirs: Vec<(Made, bool)>,
    files: Vec<Made>,
}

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

impl Copying {
    /// A copy into `target`. Nothing is made yet.
    pub fn new(target: &Path) -> Self {
        Self { target: target.to_path_buf(), dirs: Vec::new(), files: Vec::new() }
    }

    /// Makes the target folder with those above it, or takes the empty one there is.
    pub fn begin(&mut self) -> Result<(), Error> {
        let target = self.target.clone();
        refuse_occupied(&target)?;
        let mut missing: Vec<&Path> = target.ancestors().take_while(|d| !d.is_dir()).collect();
        if missing.is_empty() {
            missing.push(&target);
        }
        for dir in missing.into_iter().rev().filter(|d| !d.as_os_str().is_empty()) {
            match std::fs::create_dir(dir) {
                Ok(()) => self.note_dir(dir, true),
                Err(_) if dir.is_dir() => self.note_dir(dir, false),
                Err(e) => return Err(fail(dir, e)),
            }
        }
        Ok(())
    }

    fn note_dir(&mut self, dir: &Path, ours: bool) {
        let stamp = hold(dir, true).ok().and_then(|f| Stamp::of(&f));
        self.dirs.push((Made { path: dir.to_path_buf(), stamp }, ours));
    }

    /// Makes the folder `name` (a relative path) in the target.
    pub fn dir(&mut self, name: &Path) -> Result<(), Error> {
        let dir = self.target.join(name);
        std::fs::create_dir(&dir).map_err(|e| fail(&dir, e))?;
        self.note_dir(&dir, true);
        Ok(())
    }

    /// Copies what is in the folder `from` into the folder `name` of the target (empty: the target
    /// itself), except the entries of `from` itself named in `skip`. Links are left out.
    pub fn tree(&mut self, from: &Path, name: &Path, skip: &[&str]) -> Result<(), Error> {
        for entry in std::fs::read_dir(from).map_err(|e| fail(from, e))? {
            let entry = entry.map_err(|e| fail(from, e))?;
            if entry.file_name().to_str().is_some_and(|n| skip.contains(&n)) {
                continue;
            }
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| fail(&path, e))?;
            let to = name.join(entry.file_name());
            if kind.is_dir() {
                self.dir(&to)?;
                self.tree(&path, &to, &[])?;
            } else if kind.is_file() {
                self.file(&path, &to)?;
            }
        }
        Ok(())
    }

    /// Copies the file `from` to `name` in the target, with its time and permissions.
    pub fn file(&mut self, from: &Path, name: &Path) -> Result<(), Error> {
        let mut source = File::open(from).map_err(|e| fail(from, e))?;
        let meta = source.metadata().map_err(|e| fail(from, e))?;
        self.write(name, Some(&meta), |out| {
            let mut chunk = vec![0; CHUNK];
            loop {
                let n = match source.read(&mut chunk) {
                    Ok(0) => return Ok(()),
                    Ok(n) => n,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => return Err(fail(from, e)),
                };
                out(chunk.get(..n).unwrap_or(&[]))?;
            }
        })
    }

    /// Writes `text` as the file `name` in the target.
    pub fn text(&mut self, name: &Path, text: &str) -> Result<(), Error> {
        self.write(name, None, |out| out(text.as_bytes()))
    }

    /// Makes the file `name` with what `fill` hands over. It is noted also when that fails halfway.
    fn write(
        &mut self,
        name: &Path,
        like: Option<&Metadata>,
        fill: impl FnOnce(&mut dyn FnMut(&[u8]) -> Result<(), Error>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let path = self.target.join(name);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| fail(&path, e))?;
        let mut done = fill(&mut |bytes| file.write_all(bytes).map_err(|e| fail(&path, e)));
        if done.is_ok() && like.is_none() {
            done = file.sync_all().map_err(|e| fail(&path, e));
        }
        // The time is set in any case: the system may otherwise put it off until the file closes,
        // and it would no longer be the one noted here.
        let time = like.and_then(|m| m.modified().ok()).unwrap_or_else(SystemTime::now);
        file.set_modified(time).ok();
        if let Some(m) = like {
            file.set_permissions(m.permissions()).ok();
        }
        self.files.push(Made { path, stamp: Stamp::of(&file) });
        done
    }

    /// Deletes what this copy made, as far as it is still that. The error names what stays.
    pub fn undo(self) -> Result<(), Error> {
        let mut left: Vec<String> = Vec::new();
        let mut stays = |path: &Path, why: &str| left.push(format!("{} ({why})", path.display()));
        // Every folder is held while its files go, so none becomes a link to somewhere else.
        let mut held: BTreeMap<&Path, File> = BTreeMap::new();
        let known: Vec<&Path> = self.dirs.iter().map(|(d, _)| d.path.as_path()).collect();
        let reachable = |path: &Path, held: &BTreeMap<&Path, File>| {
            path.parent().is_none_or(|p| !known.contains(&p) || held.contains_key(p))
        };
        for (dir, ours) in &self.dirs {
            if !reachable(&dir.path, &held) {
                continue;
            }
            match hold(&dir.path, true) {
                Ok(f) if dir.stamp.is_some() && Stamp::of(&f) == dir.stamp => {
                    held.insert(&dir.path, f);
                }
                Ok(_) => stays(&dir.path, "it is no longer the same folder"),
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) if *ours => stays(&dir.path, &e.to_string()),
                Err(_) => {}
            }
        }
        for file in self.files.iter().rev() {
            if !reachable(&file.path, &held) {
                stays(&file.path, "its folder changed");
                continue;
            }
            match hold(&file.path, false) {
                // Deleted while it is held: nobody can have changed it since the look.
                Ok(f) if file.stamp.is_some() && Stamp::of(&f) == file.stamp => {
                    if let Err(e) = std::fs::remove_file(&file.path) {
                        stays(&file.path, &e.to_string());
                    }
                }
                Ok(_) => stays(&file.path, "changed meanwhile"),
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => stays(&file.path, &e.to_string()),
            }
        }
        for (dir, _) in self.dirs.iter().rev().filter(|(_, ours)| *ours) {
            // Its own hold would keep it.
            if held.remove(dir.path.as_path()).is_none() {
                continue;
            }
            match std::fs::remove_dir(&dir.path) {
                // Not empty: it holds what is named already, or what others put there.
                Err(e) if !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::DirectoryNotEmpty) => {
                    stays(&dir.path, &e.to_string());
                }
                _ => {}
            }
        }
        match left.first() {
            None => Ok(()),
            Some(first) if left.len() == 1 => Err(Error::new(first.clone())),
            Some(first) => Err(Error::new(format!("{first} and {} more", left.len() - 1))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use penumbra_core::scratch::ScratchDir;

    /// A folder to copy, and a scratch folder with a place for the copy in it.
    fn scratch(name: &str) -> (ScratchDir, PathBuf, PathBuf) {
        let root = ScratchDir::new(&format!("copying-{name}")).unwrap();
        let (from, to) = (root.join("from"), root.join("made/to"));
        std::fs::create_dir_all(from.join("sub/deep")).unwrap();
        for file in ["a.wgsl", "sub/b.png", "sub/deep/c.txt"] {
            std::fs::write(from.join(file), file).unwrap();
        }
        (root, from, to)
    }

    fn copied(from: &Path, to: &Path) -> Copying {
        let mut copy = Copying::new(to);
        copy.begin().unwrap();
        copy.tree(from, Path::new(""), &[]).unwrap();
        copy
    }

    fn read(path: PathBuf) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn a_copy_taken_back_leaves_nothing() {
        let (root, from, to) = scratch("back");
        let copy = copied(&from, &to);
        assert_eq!(read(to.join("sub/deep/c.txt")), "sub/deep/c.txt");
        let time = |p: PathBuf| std::fs::metadata(p).unwrap().modified().unwrap();
        assert_eq!(time(to.join("sub/b.png")), time(from.join("sub/b.png")));
        copy.undo().unwrap();
        assert!(!root.join("made").exists(), "the folders made for it go too");
        assert_eq!(read(from.join("sub/b.png")), "sub/b.png");

        // A folder that was there stays.
        std::fs::create_dir_all(&to).unwrap();
        copied(&from, &to).undo().unwrap();
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 0);
    }

    #[test]
    fn what_others_put_there_stays() {
        let (_root, from, to) = scratch("others");
        let copy = copied(&from, &to);
        std::fs::write(to.join("mine.txt"), "mine").unwrap();
        std::fs::create_dir(to.join("sub/mine")).unwrap();
        std::fs::write(to.join("sub/mine/x.txt"), "mine").unwrap();
        copy.undo().unwrap();
        assert_eq!(read(to.join("mine.txt")), "mine");
        assert_eq!(read(to.join("sub/mine/x.txt")), "mine");
        assert!(!to.join("a.wgsl").exists() && !to.join("sub/deep").exists());
    }

    #[test]
    fn a_file_changed_or_replaced_meanwhile_stays() {
        let (_root, from, to) = scratch("replaced");
        let copy = copied(&from, &to);
        // The same length, written into the file and put in its place.
        std::fs::write(to.join("a.wgsl"), "A.WGSL").unwrap();
        std::fs::remove_file(to.join("sub/b.png")).unwrap();
        std::fs::write(to.join("sub/b.png"), "SUB/B.PNG").unwrap();
        let e = copy.undo().unwrap_err().0;
        assert!(e.contains("changed meanwhile") && e.contains("and 1 more"), "{e}");
        assert_eq!(read(to.join("a.wgsl")), "A.WGSL");
        assert_eq!(read(to.join("sub/b.png")), "SUB/B.PNG");
        assert!(!to.join("sub/deep").exists());
    }

    #[test]
    fn a_copy_writes_over_nothing() {
        let (root, from, to) = scratch("over");
        std::fs::create_dir_all(&to).unwrap();
        let mut copy = Copying::new(&to);
        copy.begin().unwrap();
        std::fs::write(to.join("a.wgsl"), "mine").unwrap();
        let e = copy.file(&from.join("a.wgsl"), Path::new("a.wgsl")).unwrap_err().0;
        assert!(e.contains("a.wgsl was put there by something else"), "{e}");
        copy.undo().unwrap();
        assert_eq!(read(to.join("a.wgsl")), "mine");

        let mut copy = Copying::new(&to);
        assert!(copy.begin().unwrap_err().0.contains("not empty"));
        copy.undo().unwrap();
        assert_eq!(read(root.join("made/to/a.wgsl")), "mine");
    }

    #[test]
    fn a_file_that_could_not_be_finished_goes() {
        let (root, _from, to) = scratch("partial");
        let mut copy = Copying::new(&to);
        copy.begin().unwrap();
        let e = copy.write(Path::new("big.mp4"), None, |out| {
            out(b"half")?;
            Err(Error::new("the disk is full"))
        });
        assert_eq!(e.unwrap_err().0, "the disk is full");
        assert_eq!(read(to.join("big.mp4")), "half");
        copy.undo().unwrap();
        assert!(!root.join("made").exists());
    }

    /// A folder replaced by a link: what the link leads to stays, files of the same name included.
    #[test]
    fn a_link_in_place_of_a_folder_is_not_followed() {
        let (root, from, to) = scratch("link");
        let copy = copied(&from, &to);
        let elsewhere = root.join("elsewhere");
        std::fs::rename(to.join("sub"), &elsewhere).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&elsewhere, to.join("sub")).unwrap();
        // A junction, which needs no rights; a symbolic link does on Windows.
        #[cfg(windows)]
        {
            let made = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .args([to.join("sub"), elsewhere.clone()].map(|p| p.display().to_string().replace('/', "\\")))
                .output()
                .unwrap();
            assert!(made.status.success(), "{made:?}");
        }
        assert_eq!(read(to.join("sub/b.png")), "sub/b.png", "the link leads there");
        let e = copy.undo().unwrap_err().0;
        assert!(e.contains("sub"), "{e}");
        assert_eq!(read(elsewhere.join("b.png")), "sub/b.png");
        assert_eq!(read(elsewhere.join("deep/c.txt")), "sub/deep/c.txt");
        assert!(to.join("sub").exists(), "the link stays as well");
        assert!(!to.join("a.wgsl").exists());
        // Before the scratch folder goes.
        std::fs::remove_dir(to.join("sub")).or_else(|_| std::fs::remove_file(to.join("sub"))).unwrap();
    }

    /// A file another program is writing stays.
    #[cfg(windows)]
    #[test]
    fn a_file_somebody_writes_to_stays() {
        let (_root, from, to) = scratch("writing");
        let copy = copied(&from, &to);
        let writer = OpenOptions::new().append(true).open(to.join("a.wgsl")).unwrap();
        assert!(copy.undo().unwrap_err().0.contains("a.wgsl"));
        assert_eq!(read(to.join("a.wgsl")), "a.wgsl");
        drop(writer);
    }
}
