//! An open project: the document, who may edit it, and keeping it in step with `project.ron`.
//!
//! - **Autosave:** about [`AUTOSAVE_DELAY`] after the document first differs from the file, the
//!   file is rewritten (in canonical form, atomically through a temporary file). A continuous
//!   drag is written once per delay, not only at its end.
//! - **External edits:** every [`Session::poll`] (a few times per second) looks at the file's
//!   modification time and length. When they changed, when the file was modified in the last
//!   [`FRESH`], or every [`FULL_READ_EVERY`] polls, the file is read in full and its text
//!   compared with the text last written or read; the text decides, so an edit that keeps the
//!   timestamp and the length is still found. A change waits for the [`Gate`], is diffed
//!   against the content it was based on and merged into the running document as one history
//!   entry with source "project file".
//! - **A node that does not load** (unknown kind, an input its kind does not have, a param value
//!   its declaration refuses) becomes a placeholder that keeps its entry as written
//!   ([`penumbra_graph::broken`]); the rest of the project opens or merges, and saving writes
//!   the entry back unchanged. The placeholders are listed in [`SessionStatus::broken`].
//! - **A file that does not merge** (syntax error, a format version this build does not read,
//!   a conflict with the user's unsaved edits) is reported in [`SessionStatus::file_error`], and
//!   autosave pauses so the broken file, which is probably someone's work in progress, is not
//!   overwritten. The next change to the file is tried again; `project.save` overwrites it on
//!   purpose, after copying it to [`BACKUP_NAME`]. A file that cannot be read pauses autosave
//!   the same way, until the next read succeeds.
//!
//! - **A binding or a connection that would make a loop** in the file a project opens with is
//!   left out of the document, so the rest of the file still opens; it is listed in
//!   [`SessionStatus::left_out`] with the reason and logged as a warning. The file keeps it until
//!   the next write, which first copies the file to [`BACKUP_NAME`] (autosave included), so what
//!   was left out stays on disk; [`SessionStatus::left_out_backup`] then names the copy. The
//!   merge base is the file without the left-out parts, so an edit of a file that still holds
//!   one tries it again. An edit of the file while the project is open that would close a loop
//!   is refused as a whole like any other file that does not merge: the file stays as typed.
//!
//! - **Renamed kinds:** a node whose kind the file names by an old name
//!   ([`NodeTypes::renamed_kind`]) loads as the new kind; the nodes are listed in
//!   [`SessionStatus::renamed`] and the document counts as unsaved, so autosave writes the new
//!   names.
//!
//! - **From an older build:** node positions and the thumbnail mode, which older builds kept in
//!   the editor's `layout.ron`, are taken from there as the project opens ([`crate::legacy`]);
//!   that makes no history entry, and the document counts as unsaved, so autosave writes them
//!   into the file.
//!
//! - **Without autosave** ([`Session::set_autosave`], a headless run without `--save`): the
//!   file is never written by itself, neither after a change nor on closing; `project.save`
//!   still writes it. Edits of the file still merge. The engine and the editor read the flag
//!   too and then write no state snapshot or layout by themselves.
//!
//! - **Locked for a show** ([`Session::set_locked`]): edits, undo and redo are refused with
//!   [`LOCKED`], the file is neither read nor written, and `project.save` is refused. The one
//!   exception: a file that did not load when the project opened ([`Session::unloaded`]) is
//!   still read, and loaded as soon as it can be, since the show has nothing to play until then. Param
//!   values from OSC ([`Session::edit_live`]) still arrive, and so do the values of the show
//!   screen's controls ([`Session::edit_locked`]); neither makes a history entry. Locking ends
//!   Claude's claim, so nothing waits for it during the show. Unlocking picks up whatever
//!   changed on disk meanwhile at the next poll, as an external edit.
//!
//! File IO and parsing happen outside the state lock, so a slow disk or a large file never
//! stalls an edit from the UI.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use penumbra_core::{Error, GroupId, NodeId, lock};
use penumbra_graph::{Agent, Document, EditOutcome, Network, NodeTypes, Op, Params, Source};
use serde::Serialize;

use crate::content::{Content, diff};
use crate::file::{BrokenNode, FILE_NAME, MAX_FILE_BYTES, RenamedNode, broken_nodes, load_renaming, print};
use crate::gate::{Gate, GateStatus};

/// The copy of the project file made before writing over a file that did not load or merge,
/// that holds nodes that did not load (`project.save` only), or that holds parts the project
/// opened without (any write). One only; the next such copy replaces it.
///
/// Invariant: only a file this session did not write is copied. A file the session wrote holds
/// the document as it was then, so copying it adds nothing, and it would replace a copy that
/// holds what the session's file no longer has (a wire left out at open, someone's broken text).
pub const BACKUP_NAME: &str = "project.ron.bak";

/// Why an edit is refused while the session is locked for a show.
pub const LOCKED: &str =
    "show mode is on: the project is locked against edits and is not written; show.unlock ends it";

/// Why an edit is refused once the session is closed ([`Session::close`]).
pub const CLOSED: &str = "another project is being opened: this one takes no more edits";

/// What [`write_atomic`] writes the project file through.
pub const TEMP_NAME: &str = "project.ron.tmp";

/// How often closing looks at the file again when another program writes it at that moment.
const CLOSE_TRIES: u32 = 3;

/// Delay between the first unsaved change and writing the file.
pub const AUTOSAVE_DELAY: Duration = Duration::from_secs(1);

/// A file modified less than this long ago is read in full on every poll: a second edit within
/// the same timestamp tick that keeps the length would leave the stamp as it was.
pub const FRESH: Duration = Duration::from_secs(2);

/// A file whose stamp stays the same is still read in full every this many polls, in case a
/// tool restored an old modification time.
pub const FULL_READ_EVERY: u32 = 20;

/// Who asks for an edit; decides which rule of the [`Gate`] applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Actor {
    /// The user, through the UI.
    User,
    /// An agent (or any other client), through the control channel (`None` inherits an active
    /// claim's agent or defaults to [`Agent::Generic`]).
    Agent(Option<Agent>),
    /// What OSC learn binds. Passes the gate like the UI (refused while an agent holds the claim,
    /// and counts as the user editing), recorded with source [`Source::Osc`]. Param values from
    /// OSC messages go through [`Session::edit_live`] instead and are not recorded.
    Osc,
}

/// `project.info`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SessionStatus {
    pub dir: String,
    pub nodes: usize,
    /// The document differs from the file (autosave is due or paused).
    pub unsaved: bool,
    /// An external edit of the file waits for the user to stop editing.
    pub merge_waiting: bool,
    pub file_error: Option<String>,
    pub write_error: Option<String>,
    /// Nodes that did not load and are kept as placeholders, with the reason.
    pub broken: Vec<BrokenNode>,
    /// Nodes the file names by an old kind, loaded as the new kind, as the project opened or
    /// the file last merged. The next save writes the new names.
    pub renamed: Vec<RenamedNode>,
    /// What the file held as the project opened that the document left out, with the reason:
    /// bindings and connections that would make a loop. The next save writes the file without
    /// them, after copying it to [`BACKUP_NAME`]. Listed until the project is opened again,
    /// until an edit of the file takes them out before that save, or until an edit of the file
    /// brings them back into the document.
    pub left_out: Vec<String>,
    /// The copy that holds the parts in `left_out` once the file was written without them;
    /// `None` while the file still holds them.
    pub left_out_backup: Option<String>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub edit: GateStatus,
    /// Locked for a show ([`Session::set_locked`]).
    pub locked: bool,
}

struct State {
    gate: Gate,
    /// Content of the file as last written or merged: the base of the next merge.
    base: Content,
    /// Text of the file as last written or read; `None` when there is no file.
    file_text: Option<String>,
    /// The snapshot the file holds.
    written: Arc<Network>,
    /// File text that changed and waits for the gate.
    waiting: Option<String>,
    /// Why the file did not load or merge. Cleared by the next merge that succeeds.
    file_error: Option<String>,
    /// Why the file could not be read. Cleared by the next read that succeeds.
    read_error: Option<String>,
    /// Modification time and length of the file as last read in full; `None` forces a full read.
    stamp: Option<FileStamp>,
    /// Polls since the last full read.
    unread_polls: u32,
    write_error: Option<String>,
    dirty_since: Option<Instant>,
    /// Nodes of the file read last that name an old kind ([`SessionStatus::renamed`]).
    renamed: Vec<RenamedNode>,
    /// [`SessionStatus::left_out`], each with the op that would make it.
    left_out: Vec<(String, Op)>,
    /// [`SessionStatus::left_out_backup`]. While `left_out` is not empty and this is `None`,
    /// the file holds what the document left out, and the next write copies it to
    /// [`BACKUP_NAME`] first.
    left_out_backup: Option<String>,
    /// `file_text` is the text this session wrote, as far as the last look at the file tells
    /// ([`BACKUP_NAME`]).
    ours: bool,
    /// The file names old kinds: it is written again even though the document is the one it
    /// holds.
    rewrite: bool,
    /// An edit of the file merged since the last write, so `written` is older than the file:
    /// an undo of the merge brings the document back to `written`, yet the file still holds
    /// the edit.
    merged: bool,
    /// [`Session::close`].
    closed: bool,
}

impl State {
    /// The file holds what the document left out, and no copy of it was made yet.
    fn backup_due(&self) -> bool {
        !self.left_out.is_empty() && self.left_out_backup.is_none()
    }
}

/// What [`Session::status`] derives from the document and the written snapshot, kept while
/// both stay the same: the UI asks every frame.
struct Derived {
    current: Arc<Network>,
    written: Arc<Network>,
    same: bool,
    broken: Vec<BrokenNode>,
}

type FileStamp = (SystemTime, u64);

pub struct Session {
    dir: PathBuf,
    file: PathBuf,
    doc: Document,
    /// Held for a whole poll or save, so file reads and writes never interleave.
    io: Mutex<()>,
    state: Mutex<State>,
    /// Show mode ([`Session::set_locked`]).
    locked: AtomicBool,
    /// [`Session::unloaded`].
    unloaded: AtomicBool,
    /// [`Session::set_autosave`].
    autosave: AtomicBool,
    derived: Mutex<Option<Derived>>,
}

/// The network with `content`, built from scratch, as a project opens: params that open at
/// their default ([`penumbra_core::ParamSpec::opens_at_default`], a recording's `record`) are
/// reset, so opening never starts what they start. The content (the merge base) keeps the
/// file's values, so an edit of the file that sets one again still counts as a change.
/// Also returns what was left out ([`SessionStatus::left_out`]) and `content` without it, the
/// base of the next merge: a file that still holds a left-out part tries it again.
type LeftOut = Vec<(String, Op)>;

fn build(content: &Content, types: &NodeTypes) -> Result<(Network, LeftOut, Content), Error> {
    let ops = diff(&Content::default(), content);
    let applied = Network::new().apply_with(types, &ops, Params::Keep)?;
    // Under `Params::Keep` each left-out part is one skipped op, in the same order.
    let skipped: Vec<Op> = applied.skipped.iter().filter_map(|i| ops.get(*i).cloned()).collect();
    let base = without(content, skipped.iter());
    let net = applied.network;
    let left_out: LeftOut = applied.left_out.into_iter().zip(skipped).collect();
    for (why, _) in &left_out {
        log::warn!(
            "{FILE_NAME} opened without this part: {why}. The file keeps it until the next save, which \
             copies the file to {BACKUP_NAME} first"
        );
    }
    let resets: Vec<Op> = net
        .nodes()
        .flat_map(|node| {
            let specs = types.desc(&node.kind).map(|d| d.params.as_slice()).unwrap_or_default();
            specs
                .iter()
                .filter(|s| {
                    s.opens_at_default && node.params.get(s.name.as_str()).is_some_and(|v| *v != s.default)
                })
                .filter_map(|s| {
                    let path = net.path_of(node.id)?;
                    let name = s.name.parse().ok()?;
                    Some(Op::Reset { param: penumbra_core::ParamPath::new(path, name).ok()? })
                })
                .collect::<Vec<_>>()
        })
        .collect();
    if resets.is_empty() {
        return Ok((net, left_out, base));
    }
    match net.apply(types, &resets) {
        Ok(applied) => Ok((applied.network, left_out, base)),
        Err(e) => {
            // Opening matters more; the operators' own guards still keep a recording from
            // starting by itself.
            log::warn!("params that open at their default stay as stored: {e}");
            Ok((net, left_out, base))
        }
    }
}

/// Whether the connection or binding `op` makes is in `net`.
fn present(net: &Network, op: &Op) -> bool {
    match op {
        Op::Connect { from, output, to, input } => {
            let (Some(src), Some(dst)) = (net.resolve(from), net.resolve(to)) else { return false };
            net.node(dst).and_then(|n| n.inputs.get(*input as usize).copied().flatten())
                == Some(penumbra_graph::Port { node: src, output: *output })
        }
        Op::Bind { param, component, from, .. } => {
            let (Some(src), Some(dst)) = (net.resolve(from), net.resolve(param.node())) else { return false };
            let part = penumbra_core::ParamPart::new(param.param().clone(), *component);
            net.node(dst).and_then(|n| n.binds.get(&part)).is_some_and(|b| b.node == src)
        }
        _ => false,
    }
}

/// `content` without the connections and bindings `ops` make.
fn without<'a>(content: &Content, ops: impl Iterator<Item = &'a Op>) -> Content {
    let mut out = content.clone();
    for op in ops {
        match op {
            Op::Connect { to, input, .. } => {
                if let Some(slot) = out.nodes.get_mut(to).and_then(|n| n.inputs.get_mut(*input as usize)) {
                    *slot = None;
                }
            }
            Op::Bind { param, component, .. } => {
                if let Some(n) = out.nodes.get_mut(param.node()) {
                    n.binds.remove(&penumbra_core::ParamPart::new(param.param().clone(), *component));
                }
            }
            _ => {}
        }
    }
    out
}

/// What a project file holds, ready to be the document.
struct Loaded {
    net: Network,
    /// The network as the file holds it, where `net` has more: what an older build kept in its
    /// layout file is in the document, not yet in the file.
    written: Option<Arc<Network>>,
    /// The base of the next merge.
    base: Content,
    renamed: Vec<RenamedNode>,
    left_out: LeftOut,
}

impl Loaded {
    /// `net`, which the file holds as `base`, with nothing renamed or left out.
    fn plain(net: Network, base: Content) -> Self {
        Self { net, written: None, base, renamed: Vec::new(), left_out: Vec::new() }
    }
}

/// Loads the project file's `text`, with what an older build kept beside it in `dir`.
fn load(dir: &Path, text: &str, types: &NodeTypes) -> Result<Loaded, Error> {
    let (content, renamed) = load_renaming(text, types)?;
    let (net, left_out, base) = build(&content, types)?;
    let migrated = crate::legacy::take_over(dir, &net);
    let (net, written) = if migrated.is_empty() {
        (net, None)
    } else {
        match net.apply_with(types, &migrated, Params::Keep) {
            Ok(applied) => {
                log::info!("took {} positions and settings over from the old layout file", migrated.len());
                (applied.network, Some(Arc::new(net)))
            }
            Err(e) => {
                log::warn!("positions and settings from the old layout file not taken over: {e}");
                (net, None)
            }
        }
    };
    Ok(Loaded { net, written, base, renamed, left_out })
}

/// The file's modification time and length, `None` when either is unknown.
fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Whether a file with this stamp was modified within [`FRESH`] (or in the future, as far as
/// this clock knows).
fn fresh(stamp: FileStamp) -> bool {
    match SystemTime::now().duration_since(stamp.0) {
        Ok(age) => age < FRESH,
        Err(_) => true,
    }
}

fn refuse_if_closed(state: &State) -> Result<(), Error> {
    if state.closed { Err(Error::new(CLOSED)) } else { Ok(()) }
}

/// Refuses a project text that [`read_text`] would refuse to read back.
fn check_size(text: &str, max: u64) -> Result<(), Error> {
    if text.len() as u64 > max {
        return Err(Error::new(format!(
            "the project is {} MiB as text, more than the {} MiB a project file may have; not written",
            text.len() >> 20,
            max >> 20
        )));
    }
    Ok(())
}

/// The file's text, `None` if it does not exist.
fn read_text(path: &Path) -> Result<Option<String>, Error> {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::new(format!("cannot read {}: {e}", path.display()))),
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::new(format!("cannot read {}: {e}", path.display())))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::new(format!("{} is larger than {} MiB", path.display(), MAX_FILE_BYTES >> 20)));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| Error::new(format!("{} is not UTF-8 text", path.display())))
}

/// Writes through a temporary file and a rename, so a reader never sees half a file.
fn write_atomic(path: &Path, text: &str) -> Result<(), Error> {
    let tmp = path.with_file_name(TEMP_NAME);
    let fail = |e: std::io::Error| Error::new(format!("cannot write {}: {e}", path.display()));
    let mut f = std::fs::File::create(&tmp).map_err(fail)?;
    f.write_all(text.as_bytes()).map_err(fail)?;
    f.sync_all().map_err(fail)?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(fail)
}

/// What [`Session::copy_text`] says to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyText {
    pub text: String,
    /// The present file holds what the document does not: the copy keeps it as [`BACKUP_NAME`].
    pub keep_file: bool,
}

impl Session {
    /// Opens the project in `dir`, creating the directory and, if there is no project file yet,
    /// writing `template` as its content. A project file that cannot be read or does not load
    /// opens as an empty document with the reason in [`SessionStatus::file_error`]; the file is
    /// left alone and loaded as soon as it is fixed ([`Session::unloaded`]).
    pub fn open(dir: &Path, types: Arc<NodeTypes>, template: &Content) -> Result<Session, Error> {
        std::fs::create_dir_all(dir)
            .map_err(|e| Error::new(format!("cannot create the project directory {}: {e}", dir.display())))?;
        let file = dir.join(FILE_NAME);
        let stamp = file_stamp(&file);
        let opened = match read_text(&file) {
            Ok(None) => {
                let (net, _, _) = build(template, &types).map_err(|e| e.context("the project template"))?;
                let content = Content::from_network(&net)?;
                let text = print(&content, &types)?;
                write_atomic(&file, &text)?;
                let mut session = Self::with(dir, types, stamp, Ok((text, Loaded::plain(net, content))));
                session.state.get_mut().unwrap_or_else(PoisonError::into_inner).ours = true;
                return Ok(session);
            }
            Ok(Some(text)) => load(dir, &text, &types).map(|loaded| (text, loaded)),
            Err(e) => Err(e),
        };
        Ok(Self::with(dir, types, stamp, opened))
    }

    /// Opens a project known to exist, as show mode does when it starts the app again: where
    /// [`Session::open`] would make a new project, this one opens empty with the reason in
    /// [`SessionStatus::file_error`] and loads the file once it is there (a drive that is not
    /// ready yet, a file another program is replacing).
    pub fn open_existing(dir: &Path, types: Arc<NodeTypes>) -> Session {
        let file = dir.join(FILE_NAME);
        let stamp = file_stamp(&file);
        let opened = match read_text(&file) {
            Ok(None) => Err(Error::new(format!("{} is missing", file.display()))),
            Ok(Some(text)) => load(dir, &text, &types).map(|loaded| (text, loaded)),
            Err(e) => Err(e),
        };
        Self::with(dir, types, stamp, opened)
    }

    /// The session of what opening `dir` gave: the file's text and what it holds, or why it
    /// did not load.
    fn with(
        dir: &Path,
        types: Arc<NodeTypes>,
        stamp: Option<FileStamp>,
        opened: Result<(String, Loaded), Error>,
    ) -> Session {
        let (loaded, file_text, file_error) = match opened {
            Ok((text, loaded)) => (loaded, Some(text), None),
            Err(e) => {
                log::error!("{e}");
                // The text stays unknown, so the next poll reads the file again and keeps
                // reporting the error until the file loads.
                (Loaded::plain(Network::new(), Content::default()), None, Some(e.0))
            }
        };
        let doc = Document::new(types, loaded.net);
        let written = loaded.written.unwrap_or_else(|| doc.snapshot());
        Session {
            dir: dir.to_path_buf(),
            file: dir.join(FILE_NAME),
            doc,
            io: Mutex::new(()),
            locked: AtomicBool::new(false),
            unloaded: AtomicBool::new(file_error.is_some()),
            autosave: AtomicBool::new(true),
            derived: Mutex::new(None),
            state: Mutex::new(State {
                gate: Gate::new(),
                base: loaded.base,
                file_text,
                written,
                waiting: None,
                file_error,
                read_error: None,
                stamp,
                unread_polls: 0,
                write_error: None,
                dirty_since: None,
                rewrite: !loaded.renamed.is_empty(),
                merged: false,
                closed: false,
                renamed: loaded.renamed,
                left_out: loaded.left_out,
                left_out_backup: None,
                ours: false,
            }),
        }
    }

    /// The project file has not loaded since the project opened (another program held it, it is
    /// damaged or missing), so the document is not the project's. Ends when the file loads,
    /// which [`Session::poll`] tries also while locked, or when [`Session::save`] writes the
    /// document over it.
    pub fn unloaded(&self) -> bool {
        self.unloaded.load(Ordering::Acquire)
    }

    /// The project file held exactly `text` when it was last read or written, and it loaded.
    pub fn loaded(&self, text: &str) -> bool {
        lock(&self.state).file_text.as_deref() == Some(text)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    pub fn doc(&self) -> &Document {
        &self.doc
    }

    pub fn types(&self) -> &Arc<NodeTypes> {
        self.doc.types()
    }

    /// Locks the project for a show, or unlocks it: while locked, every edit, undo and redo is
    /// refused with [`LOCKED`], and the file is neither read, merged nor written (but a file that
    /// has not loaded yet still is, once, see [`Session::unloaded`]). Locking ends
    /// Claude's claim: Claude cannot edit during the show anyway, and a claim left over would
    /// otherwise hold up OSC param values until it lapses.
    pub fn set_locked(&self, locked: bool) {
        // Taken with the io lock, so a poll that is reading or writing finishes first.
        let _io = lock(&self.io);
        self.locked.store(locked, Ordering::Release);
        if locked && lock(&self.state).gate.end(Instant::now()) {
            log::info!("show mode ended Claude's editing claim");
        }
    }

    /// Locks the project for a show ([`Session::set_locked`]) with its unsaved changes written
    /// first, since nothing is written while it is locked and a crash or a close would lose them.
    /// It is locked either way: a full disk must not keep a show from starting. What could not
    /// be written is the error, and stays in [`SessionStatus::write_error`] until a write works.
    /// Does nothing when the project is locked already.
    pub fn lock_saved(&self, now: Instant) -> Result<(), Error> {
        let _io = lock(&self.io);
        if self.locked.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        if lock(&self.state).gate.end(now) {
            log::info!("show mode ended Claude's editing claim");
        }
        // After the lock, so that no edit slips in between.
        if self.unloaded() || !self.autosave_on() {
            return Ok(());
        }
        self.save_changes_now(now).inspect_err(|e| {
            lock(&self.state).write_error = Some(e.0.clone());
        })
    }

    pub fn locked(&self) -> bool {
        self.locked.load(Ordering::Acquire)
    }

    /// Off: the file is written only by [`Session::save`], neither after a change nor by
    /// [`Session::flush`]. On by default. The other files the app keeps in the project folder
    /// (the state snapshot, the editor layout) follow the same flag.
    pub fn set_autosave(&self, on: bool) {
        self.autosave.store(on, Ordering::Release);
    }

    /// Closes the session for another project: from here on it takes no edits ([`CLOSED`]), and
    /// what is unsaved is written, as [`Session::save_changes`] does. When that fails, the
    /// session stays open and says why; with `discard` it closes all the same.
    pub fn close(&self, discard: bool) -> Result<(), Error> {
        // First, so no edit slips in behind the last write.
        lock(&self.state).closed = true;
        match self.save_changes(Instant::now()) {
            Err(e) if discard => log::warn!("{} closes without its last changes: {e}", self.dir.display()),
            Err(e) => {
                self.reopen();
                return Err(e);
            }
            Ok(()) => {}
        }
        Ok(())
    }

    /// Takes edits again: the project [`Session::close`] made room for did not open.
    pub fn reopen(&self) {
        lock(&self.state).closed = false;
    }

    pub fn autosave_on(&self) -> bool {
        self.autosave.load(Ordering::Acquire)
    }

    fn refuse_if_locked(&self) -> Result<(), Error> {
        if self.locked() { Err(Error::new(LOCKED)) } else { Ok(()) }
    }

    /// Applies `ops` as one batch, if the gate lets `actor` edit now. `group` matters for the user
    /// and OSC learn only (one per parameter drag; `None` for a one-off edit); Claude's edits are
    /// grouped by its claim.
    pub fn edit(
        &self,
        actor: Actor,
        ops: &[Op],
        group: Option<GroupId>,
        label: &str,
        now: Instant,
    ) -> Result<EditOutcome, Error> {
        self.refuse_if_locked()?;
        let mut state = lock(&self.state);
        refuse_if_closed(&state)?;
        let (source, group) = match actor {
            Actor::User => {
                state.gate.user_edit(now)?;
                (Source::Ui, group)
            }
            Actor::Osc => {
                state.gate.user_edit(now)?;
                (Source::Osc, group)
            }
            Actor::Agent(agent) => {
                let (who, group) = state.gate.agent_edit(now, agent)?;
                (Source::ControlChannel(who), group)
            }
        };
        // A labelled claim names its history entry, not the first command in it.
        let label = match (actor, state.gate.claim_label()) {
            (Actor::Agent(_), Some(claim)) => claim,
            _ => label,
        };
        let group = group.unwrap_or_else(|| self.doc.new_group());
        self.doc.edit(ops, source, group, label)
    }

    /// [`Session::edit_live`] for values that arrive from OSC and HTTP: they do not hold up an
    /// edit of the project file ([`crate::Gate::remote_edit`]).
    pub fn edit_remote(&self, ops: &[Op], now: Instant) -> Result<Arc<Network>, Error> {
        if self.locked() {
            return self.doc.edit_live(ops);
        }
        let mut state = lock(&self.state);
        refuse_if_closed(&state)?;
        state.gate.remote_edit(now)?;
        self.doc.edit_live(ops)
    }

    /// Sets param values outside the history ([`Document::edit_live`]), if the gate lets the
    /// user edit now: live control as in TouchDesigner. While the session is
    /// locked the gate is not asked, since nobody else may edit then.
    pub fn edit_live(&self, ops: &[Op], now: Instant) -> Result<Arc<Network>, Error> {
        if self.locked() {
            return self.doc.edit_live(ops);
        }
        let mut state = lock(&self.state);
        refuse_if_closed(&state)?;
        state.gate.user_edit(now)?;
        self.doc.edit_live(ops)
    }

    /// Writes the entries that bindings gave choices with presets, with the entries' values
    /// ([`Document::edit_live`]): outside the history, not gated and also while locked. Nobody
    /// edits here: a binding changed, as a show screen's control or a key does, and the
    /// component must take the entry's values a frame later whoever holds the edit.
    pub fn edit_bound(&self, ops: &[Op]) -> Result<Arc<Network>, Error> {
        self.doc.edit_live(ops)
    }

    /// Sets param values outside the history while the session is locked
    /// ([`Session::set_locked`]): the one change show mode allows, for the controls on its show
    /// screen. Not gated, since nobody else may edit then. The values are written to the file
    /// by the first autosave after the session is unlocked. Refused while unlocked: an edit
    /// then belongs in the history.
    pub fn edit_locked(&self, ops: &[Op]) -> Result<Arc<Network>, Error> {
        if !self.locked() {
            return Err(Error::new("the project is not locked; edit it as usual"));
        }
        self.doc.edit_live(ops)
    }

    /// Gives nodes without a position the one the editor picked for them
    /// ([`Document::place_unplaced`]): no history entry, and not gated, since it is nobody's
    /// edit (it must neither wait for Claude's claim nor count as the user editing).
    pub fn place_unplaced(&self, at: &[(NodeId, [f32; 2])]) -> Result<Arc<Network>, Error> {
        self.doc.place_unplaced(at)
    }

    /// Undo one history entry; returns its label, `None` when there is nothing to undo.
    pub fn undo(&self, actor: Actor, now: Instant) -> Result<Option<String>, Error> {
        self.history_step(actor, now, true)
    }

    pub fn redo(&self, actor: Actor, now: Instant) -> Result<Option<String>, Error> {
        self.history_step(actor, now, false)
    }

    fn history_step(&self, actor: Actor, now: Instant, back: bool) -> Result<Option<String>, Error> {
        self.refuse_if_locked()?;
        let mut state = lock(&self.state);
        refuse_if_closed(&state)?;
        match actor {
            Actor::User | Actor::Osc => state.gate.user_edit(now)?,
            Actor::Agent(agent) => {
                state.gate.agent_edit(now, agent)?;
            }
        }
        Ok(if back { self.doc.undo() } else { self.doc.redo() })
    }

    /// `edit.begin`.
    pub fn begin(&self, agent: Option<Agent>, label: &str, now: Instant) -> Result<GroupId, Error> {
        self.refuse_if_locked()?;
        let group = self.doc.new_group();
        lock(&self.state).gate.begin(now, agent, label, group)
    }

    /// `edit.end`; whether Claude held the claim.
    pub fn end(&self, now: Instant) -> bool {
        lock(&self.state).gate.end(now)
    }

    /// The UI's "take over".
    pub fn take_over(&self) {
        lock(&self.state).gate.take_over();
    }

    pub fn status(&self, now: Instant) -> SessionStatus {
        let current = self.doc.snapshot();
        let written = lock(&self.state).written.clone();
        let (same, broken) = self.derive(&current, &written);
        let (can_undo, can_redo) = self.doc.with_history(|h| (h.can_undo(), h.can_redo()));
        let mut state = lock(&self.state);
        SessionStatus {
            dir: self.dir.display().to_string(),
            nodes: current.len(),
            unsaved: state.file_text.is_none() || state.rewrite || state.merged || !same,
            merge_waiting: state.waiting.is_some(),
            file_error: state.read_error.clone().or_else(|| state.file_error.clone()),
            write_error: state.write_error.clone(),
            broken,
            renamed: state.renamed.clone(),
            left_out: state.left_out.iter().map(|(why, _)| why.clone()).collect(),
            left_out_backup: state.left_out_backup.clone(),
            can_undo,
            can_redo,
            edit: state.gate.status(now),
            locked: self.locked(),
        }
    }

    /// Whether `current` is the same as `written`, and the placeholders in `current`; computed
    /// once per pair of snapshots, outside the state lock.
    fn derive(&self, current: &Arc<Network>, written: &Arc<Network>) -> (bool, Vec<BrokenNode>) {
        let mut cache = lock(&self.derived);
        if let Some(d) = cache.as_ref()
            && Arc::ptr_eq(&d.current, current)
            && Arc::ptr_eq(&d.written, written)
        {
            return (d.same, d.broken.clone());
        }
        let same = Network::same(current, written);
        let broken = broken_nodes(current);
        *cache = Some(Derived {
            current: current.clone(),
            written: written.clone(),
            same,
            broken: broken.clone(),
        });
        (same, broken)
    }

    /// Called a few times per second from the project thread: picks up external edits of the
    /// file, merges them when the gate allows, and autosaves.
    pub fn poll(&self, now: Instant) {
        let _io = lock(&self.io);
        if self.locked() {
            if self.unloaded() {
                self.look_at_file();
                self.merge_waiting(now, false);
            }
            return;
        }
        self.look_at_file();
        self.merge_waiting(now, false);
        self.autosave(now);
    }

    /// Like [`Session::poll`], but writes unsaved changes at once instead of after the delay.
    /// For closing the app ([`Session::save_changes`]). What cannot be written is logged.
    pub fn flush(&self, now: Instant) {
        if let Err(e) = self.save_changes(now) {
            log::error!("saving on close: {e}");
        }
    }

    /// Writes unsaved changes at once, for whoever closes the project next; an error when the
    /// document holds changes that would then be lost, with the reason: the file cannot be
    /// written, or it holds an edit that does not merge. An edit of the file that waits for the
    /// gate merges first when there are changes, so that neither side is lost, and is left
    /// alone otherwise. Without unsaved changes nothing is written, so a file that holds parts
    /// the project opened without keeps them. Locked, or with autosave off, it writes nothing.
    pub fn save_changes(&self, now: Instant) -> Result<(), Error> {
        let _io = lock(&self.io);
        if self.locked() || !self.autosave_on() {
            return Ok(());
        }
        self.save_changes_now(now)
    }

    /// [`Session::save_changes`] whatever the lock and autosave say; the caller holds the io lock.
    fn save_changes_now(&self, now: Instant) -> Result<(), Error> {
        for _ in 0..CLOSE_TRIES {
            self.look_at_file();
            let changed = self.changed(&lock(&self.state));
            self.merge_waiting(now, changed);
            {
                let state = lock(&self.state);
                if !self.unsaved(&state) {
                    return Ok(());
                }
                let changed = self.changed(&state);
                if let Some(e) = state.read_error.as_ref().or(state.file_error.as_ref()) {
                    return if changed {
                        Err(Error::new(format!("{FILE_NAME} holds an edit that does not merge: {e}")))
                    } else {
                        Ok(())
                    };
                }
                if state.waiting.is_some() && !changed {
                    return Ok(());
                }
            }
            if let Err(e) = self.write(false) {
                if self.changed(&lock(&self.state)) {
                    return Err(e);
                }
                log::warn!("{e}; the project has no changes to lose");
                return Ok(());
            }
            if !self.unsaved(&lock(&self.state)) {
                return Ok(());
            }
            // Another program wrote the file in between: look at it again.
        }
        Err(Error::new(format!("another program keeps writing {}", self.file.display())))
    }

    /// The document holds changes that are not in the file, so closing without a write would
    /// lose them.
    pub fn has_changes(&self) -> bool {
        self.changed(&lock(&self.state))
    }

    fn changed(&self, state: &State) -> bool {
        state.merged
            || (state.file_text.is_none() && !self.unloaded())
            || !Network::same(&self.doc.snapshot(), &state.written)
    }

    /// The project file for a copy of this project's folder ("save copy as"), with the changes the
    /// project itself cannot write.
    pub fn copy_text(&self) -> Result<CopyText, Error> {
        let content = Content::from_network(&self.doc.snapshot())?;
        let text = print(&content, self.doc.types())?;
        check_size(&text, MAX_FILE_BYTES)?;
        let state = lock(&self.state);
        let keep_file = state.backup_due()
            || state.waiting.is_some()
            || state.file_error.is_some()
            || state.read_error.is_some();
        Ok(CopyText { text, keep_file })
    }

    /// The document differs from the file, or the file must be written again for its old kind
    /// names.
    fn unsaved(&self, state: &State) -> bool {
        state.file_text.is_none() || state.rewrite || self.changed(state)
    }

    /// Writes the document now, also over a file that failed to merge or an edit still waiting
    /// for the gate (those are discarded). Over a file that failed, or while nodes are kept as
    /// placeholders, the file is first copied to [`BACKUP_NAME`], unless this session wrote it.
    /// Returns whether the file changed.
    pub fn save(&self) -> Result<bool, Error> {
        let _io = lock(&self.io);
        self.refuse_if_locked()?;
        let (failed, ours) = {
            let state = lock(&self.state);
            (state.file_error.is_some() || state.read_error.is_some(), state.ours)
        };
        // Looked at again: the file may have changed since the last poll.
        let ours = ours && read_text(&self.file).ok().flatten() == lock(&self.state).file_text;
        if !ours && (failed || !broken_nodes(&self.doc.snapshot()).is_empty()) && self.backup()? {
            let mut state = lock(&self.state);
            if state.left_out_backup.take().is_some() {
                // The copy that held them was just replaced; nothing holds them any more.
                log::warn!(
                    "{BACKUP_NAME} now holds the file this save replaced, no longer the parts the project                      opened without"
                );
                state.left_out.clear();
            }
        }
        {
            let mut state = lock(&self.state);
            state.waiting = None;
            state.file_error = None;
            state.read_error = None;
        }
        self.write(true)
    }

    /// Copies the project file to [`BACKUP_NAME`] beside it, if there is one; whether there was.
    fn backup(&self) -> Result<bool, Error> {
        if !self.file.is_file() {
            return Ok(false);
        }
        let to = self.dir.join(BACKUP_NAME);
        std::fs::copy(&self.file, &to).map_err(|e| {
            Error::new(format!(
                "cannot copy {} to {}: {e}. {FILE_NAME} is not written until the copy is made: move the old \
                 {BACKUP_NAME} away or make it writable",
                self.file.display(),
                to.display()
            ))
        })?;
        log::info!("copied {} to {} before writing over it", self.file.display(), to.display());
        Ok(true)
    }

    fn look_at_file(&self) {
        let stamp = file_stamp(&self.file);
        {
            let mut state = lock(&self.state);
            let unchanged = stamp.is_some_and(|s| state.stamp == Some(s) && !fresh(s));
            if unchanged && state.read_error.is_none() && state.unread_polls < FULL_READ_EVERY {
                state.unread_polls += 1;
                return;
            }
            state.unread_polls = 0;
        }
        let read = read_text(&self.file);
        let mut state = lock(&self.state);
        match read {
            Ok(text) => {
                state.stamp = stamp;
                if state.read_error.take().is_some() {
                    log::info!("{} can be read again", self.file.display());
                }
                if text == state.file_text {
                    return;
                }
                state.ours = false;
                match text {
                    None => {
                        log::warn!("{} disappeared; writing it again", self.file.display());
                        state.file_text = None;
                        state.waiting = None;
                        // With the file went what did not load in it. A project that never
                        // loaded is an empty stand-in, which must not be written.
                        if !self.unloaded() {
                            state.file_error = None;
                        }
                    }
                    Some(text) => {
                        state.file_text = Some(text.clone());
                        state.waiting = Some(text);
                    }
                }
            }
            Err(e) => {
                state.stamp = None;
                if state.read_error.as_deref() != Some(e.0.as_str()) {
                    log::warn!("{e}");
                }
                state.read_error = Some(e.0);
            }
        }
    }

    /// Merges the edit of the file that waits, once the gate allows it, or at once with `force`.
    fn merge_waiting(&self, now: Instant, force: bool) {
        let text = {
            let mut state = lock(&self.state);
            if state.waiting.is_none() || !(force || state.gate.file_merge_allowed(now)) {
                return;
            }
            let Some(text) = state.waiting.take() else { return };
            text
        };
        if self.unloaded() && self.load_late(&text) {
            return;
        }
        // Parsed outside the state lock: a large file must not hold up the UI's edits.
        let types = self.doc.types();
        let loaded = load_renaming(&text, types);
        let mut state = lock(&self.state);
        if !force && !state.gate.file_merge_allowed(now) {
            // The user started editing meanwhile; the edit waits for the next quiet period.
            state.waiting = Some(text);
            return;
        }
        let merged = loaded.and_then(|(theirs, renamed)| {
            let ops = diff(&state.base, &theirs);
            if !ops.is_empty() {
                // An edit that would close a loop is refused whole, as before the project file
                // could leave a part out: merged without it, autosave would rewrite the
                // user's file without it a second later. The file stays as typed.
                let trial = self.doc.snapshot().apply_with(types, &ops, Params::Keep)?;
                if !trial.left_out.is_empty() {
                    return Err(Error::new(trial.left_out.join("; ")));
                }
                self.doc.edit(
                    &ops,
                    Source::ProjectFile,
                    self.doc.new_group(),
                    &format!("edit of {FILE_NAME}"),
                )?;
            }
            Ok((theirs, renamed, !ops.is_empty()))
        });
        match merged {
            Ok((theirs, renamed, changed)) => {
                state.merged |= changed;
                state.rewrite = !renamed.is_empty();
                state.renamed = renamed;
                // The file merged whole, so it holds nothing the document left out. Parts
                // already written away stay listed with their copy, until the document has them
                // again.
                if state.left_out_backup.is_none() {
                    state.left_out.clear();
                }
                let net = self.doc.snapshot();
                state.left_out.retain(|(_, op)| !present(&net, op));
                if state.left_out.is_empty() {
                    state.left_out_backup = None;
                }
                if state.file_error.take().is_some() {
                    log::info!("{} loads again", self.file.display());
                }
                state.base = theirs;
                self.unloaded.store(false, Ordering::Release);
            }
            Err(e) => {
                log::warn!("{FILE_NAME} not merged: {e}");
                state.file_error = Some(e.0);
            }
        }
    }

    /// Opens the document with the file's `text`, as if the project had opened with it, while
    /// nobody has edited the empty document yet; false otherwise, and then the file merges like
    /// any other edit of it. A text that does not load is reported.
    fn load_late(&self, text: &str) -> bool {
        // Outside the state lock, as in `merge_waiting`.
        let loaded = load(&self.dir, text, self.doc.types());
        let mut state = lock(&self.state);
        match loaded {
            Ok(loaded) => {
                if !self.doc.open_with(loaded.net) {
                    return false;
                }
                state.written = loaded.written.unwrap_or_else(|| self.doc.snapshot());
                state.base = loaded.base;
                state.rewrite = !loaded.renamed.is_empty();
                state.merged = false;
                state.renamed = loaded.renamed;
                state.left_out = loaded.left_out;
                state.left_out_backup = None;
                state.file_error = None;
                self.unloaded.store(false, Ordering::Release);
                log::info!("{} loads now", self.file.display());
            }
            Err(e) => {
                log::warn!("{FILE_NAME} does not load: {e}");
                state.file_error = Some(e.0);
            }
        }
        true
    }

    fn autosave(&self, now: Instant) {
        if !self.autosave_on() {
            return;
        }
        {
            let mut state = lock(&self.state);
            if state.waiting.is_some() || state.file_error.is_some() || state.read_error.is_some() {
                return;
            }
            if !self.unsaved(&state) {
                state.dirty_since = None;
                return;
            }
            let since = *state.dirty_since.get_or_insert(now);
            if now.saturating_duration_since(since) < AUTOSAVE_DELAY {
                return;
            }
        }
        if let Err(e) = self.write(false) {
            let mut state = lock(&self.state);
            if state.write_error.as_deref() != Some(e.0.as_str()) {
                log::error!("autosave: {e}");
            }
            state.write_error = Some(e.0);
        }
    }

    /// Writes the current snapshot unless the file already holds it. Unless `force`d, the file
    /// is checked first: if it changed since it was last read, nothing is written and the next
    /// poll merges the change instead. A text larger than [`MAX_FILE_BYTES`] is refused, since
    /// it could not be read back.
    fn write(&self, force: bool) -> Result<bool, Error> {
        let current = self.doc.snapshot();
        let content = Content::from_network(&current)?;
        let text = print(&content, self.doc.types())?;
        check_size(&text, MAX_FILE_BYTES)?;
        let on_disk = if force { None } else { Some(read_text(&self.file)) };
        let mut state = lock(&self.state);
        if let Some(on_disk) = on_disk
            && on_disk.as_ref().ok() != Some(&state.file_text)
        {
            return Ok(false);
        }
        let changed = state.file_text.as_ref() != Some(&text);
        if changed {
            // Only a file this session did not write holds left-out parts ([`BACKUP_NAME`]).
            let backup = state.backup_due() && !state.ours;
            drop(state);
            let copied = backup && self.backup()?;
            write_atomic(&self.file, &text)?;
            state = lock(&self.state);
            if copied {
                let copy = self.dir.join(BACKUP_NAME);
                log::info!(
                    "{FILE_NAME} is written without the parts the project opened without; {} keeps them",
                    copy.display()
                );
                state.left_out_backup = Some(copy.display().to_string());
            } else if backup {
                // The file that held them is gone; nothing holds them any more.
                log::warn!("{FILE_NAME} disappeared with the parts the project opened without");
                state.left_out.clear();
            }
            state.ours = true;
            state.file_text = Some(text);
            // The next poll reads the file in full and takes the new stamp from there.
            state.stamp = None;
        }
        self.unloaded.store(false, Ordering::Release);
        state.written = current;
        state.base = content;
        state.dirty_since = None;
        state.write_error = None;
        state.rewrite = false;
        state.merged = false;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{content, test_types};
    use penumbra_core::scratch::ScratchDir;
    use penumbra_core::{NodePath, Value};

    const S: Duration = Duration::from_secs(1);

    fn open(dir: &ScratchDir) -> Session {
        let template = content(&[("/a", "test.const", &[], &[], false)]);
        Session::open(dir.path(), Arc::new(test_types()), &template).unwrap()
    }

    fn set(v: f64) -> Op {
        Op::Set { param: "/a.value".parse().unwrap(), value: Value::Float(v) }
    }

    fn value(s: &Session) -> Option<Value> {
        let net = s.doc().snapshot();
        let a = net.resolve(&"/a".parse::<NodePath>().unwrap())?;
        net.node(a)?.params.get("value").cloned()
    }

    fn file(s: &Session) -> String {
        std::fs::read_to_string(s.file()).unwrap()
    }

    #[test]
    fn a_new_project_is_written_from_the_template_and_reopens() {
        let dir = ScratchDir::unborn("test-template");
        let s = open(&dir);
        assert!(file(&s).contains(r#""/a": (kind: "test.const"),"#), "{}", file(&s));
        assert!(!s.status(Instant::now()).unsaved);
        drop(s);
        let again = open(&dir);
        assert_eq!(again.doc().snapshot().len(), 1);
    }

    #[test]
    fn params_that_open_at_their_default_do_so_and_the_file_keeps_them() {
        let dir = ScratchDir::unborn("test-opens_at_default");
        let template = content(&[("/r", "test.armed", &[("kept", 2.0)], &[], false)]);
        let s = Session::open(dir.path(), Arc::new(test_types()), &template).unwrap();
        let text = file(&s).replace(r#"{"kept": 2.0}"#, r#"{"armed": 1.0, "kept": 2.0}"#);
        drop(s);
        std::fs::write(dir.path().join(FILE_NAME), text).unwrap();
        let s = Session::open(dir.path(), Arc::new(test_types()), &template).unwrap();
        let net = s.doc().snapshot();
        let r = net.node(net.resolve(&"/r".parse::<NodePath>().unwrap()).unwrap()).unwrap().clone();
        assert_eq!(r.params.get("armed"), None, "reset on opening");
        assert_eq!(r.params.get("kept"), Some(&Value::Float(2.0)));
        assert!(file(&s).contains(r#""armed": 1.0"#), "the file is left alone: {}", file(&s));
        assert!(!s.status(Instant::now()).unsaved);
        // Setting it in the file while open is a change, so it arrives.
        let t0 = Instant::now();
        std::fs::write(s.file(), file(&s).replace(r#""armed": 1.0"#, r#""armed": 3.0"#)).unwrap();
        s.poll(t0);
        let net = s.doc().snapshot();
        let r = net.node(net.resolve(&"/r".parse::<NodePath>().unwrap()).unwrap()).unwrap().clone();
        assert_eq!(r.params.get("armed"), Some(&Value::Float(3.0)));
    }

    #[test]
    fn values_from_osc_do_not_hold_up_an_edit_of_the_file() {
        let dir = ScratchDir::unborn("test-remote");
        let s = open(&dir);
        let t0 = Instant::now();
        s.edit(Actor::User, &[set(1.5)], None, "", t0).unwrap();
        s.poll(t0);
        s.poll(t0 + 4 * S);
        std::fs::write(s.file(), file(&s).replace(r#""/a""#, r#""/b": (kind: "test.const"), "/a""#)).unwrap();
        // A value every second, and an edit by hand at the start, which does hold it up.
        for k in 5..15 {
            let now = t0 + k * S;
            if k == 5 {
                s.edit(Actor::User, &[set(1.75)], None, "", now).unwrap();
            }
            s.edit_remote(&[set(f64::from(k))], now).unwrap();
            s.poll(now);
            assert_eq!(s.doc().snapshot().len(), if k < 8 { 1 } else { 2 }, "second {k}");
        }
        let text = file(&s);
        assert!(text.contains(r#""/b""#) && text.contains("1"), "{text}");
        assert!(!text.contains("1.75"), "the values since are saved: {text}");
    }

    #[test]
    fn a_broken_file_that_is_deleted_is_written_again() {
        let dir = ScratchDir::unborn("test-broken-gone");
        let s = open(&dir);
        let t0 = Instant::now();
        std::fs::write(s.file(), "( nope").unwrap();
        s.poll(t0);
        assert!(s.status(t0).file_error.is_some());
        s.edit(Actor::User, &[set(2.0)], None, "", t0).unwrap();
        std::fs::remove_file(s.file()).unwrap();
        for k in 1..6 {
            s.poll(t0 + k * S);
        }
        assert_eq!(s.status(t0 + 6 * S).file_error, None);
        assert!(file(&s).contains("2.0"), "{}", file(&s));
    }

    /// The output of a component that does not load, read from outside it.
    #[test]
    fn a_component_output_that_does_not_load_keeps_only_itself_out() {
        let dir = ScratchDir::unborn("test-broken-output");
        std::fs::create_dir_all(dir.path()).unwrap();
        let text = r#"(version: 1, nodes: {
            "/c": (kind: "test.comp"),
            "/c/out": (kind: "gone.out"),
            "/s": (kind: "test.add", inputs: {"a": "c/out"}),
        })"#;
        std::fs::write(dir.path().join(FILE_NAME), text).unwrap();
        let s = open(&dir);
        let status = s.status(Instant::now());
        assert_eq!(status.file_error, None);
        assert_eq!(status.broken.len(), 1, "{:?}", status.broken);
        assert_eq!(kind_of(&s, "/s").as_deref(), Some("test.add"));
    }

    #[test]
    fn locking_for_a_show_writes_what_is_unsaved() {
        let dir = ScratchDir::unborn("test-lock-saved");
        let s = open(&dir);
        let t0 = Instant::now();
        s.edit(Actor::User, &[set(2.0)], None, "", t0).unwrap();
        s.lock_saved(t0).unwrap();
        assert!(s.locked() && file(&s).contains("2.0"), "{}", file(&s));
        assert!(!s.status(t0).unsaved);
        // A value set in the show stays out of the file, also when show mode is turned on again.
        s.edit_live(&[set(3.0)], t0).unwrap();
        s.lock_saved(t0).unwrap();
        assert!(file(&s).contains("2.0"), "{}", file(&s));
    }

    #[test]
    fn a_project_that_cannot_be_saved_is_locked_with_the_reason() {
        let dir = ScratchDir::unborn("test-lock-unsaved");
        let s = open(&dir);
        let t0 = Instant::now();
        std::fs::write(s.file(), "( nope").unwrap();
        s.poll(t0);
        assert!(s.status(t0).file_error.is_some());
        s.edit(Actor::User, &[set(2.0)], None, "", t0).unwrap();
        let e = s.lock_saved(t0).unwrap_err();
        assert!(s.locked());
        assert_eq!(s.status(t0).write_error, Some(e.0));
        assert_eq!(file(&s), "( nope", "an edit of the file is not written over");
    }

    #[test]
    fn a_locked_session_refuses_edits_and_leaves_the_file_alone() {
        let dir = ScratchDir::unborn("test-locked");
        let s = open(&dir);
        let t0 = Instant::now();
        s.edit(Actor::User, &[set(2.0)], None, "", t0).unwrap();
        s.set_locked(true);
        assert!(s.status(t0).locked);
        for actor in [Actor::User, Actor::Agent(Some(Agent::Claude)), Actor::Osc] {
            let e = s.edit(actor, &[set(3.0)], None, "", t0).unwrap_err();
            assert_eq!(e.0, LOCKED);
        }
        assert_eq!(s.undo(Actor::User, t0).unwrap_err().0, LOCKED);
        assert_eq!(s.redo(Actor::Agent(Some(Agent::Claude)), t0).unwrap_err().0, LOCKED);
        assert_eq!(s.begin(None, "x", t0).unwrap_err().0, LOCKED);
        assert_eq!(s.save().unwrap_err().0, LOCKED);
        // The unsaved edit from before is not written, and an edit of the file is not read.
        s.poll(t0 + 2 * S);
        s.flush(t0 + 2 * S);
        assert!(!file(&s).contains("2.0"), "{}", file(&s));
        let text = file(&s).replace(r#""/a""#, r#""/b": (kind: "test.const"), "/a""#);
        std::fs::write(s.file(), &text).unwrap();
        s.poll(t0 + 3 * S);
        assert_eq!(s.doc().snapshot().len(), 1);
        assert_eq!(file(&s), text);
        // Unlocked: the file edit merges, then both are written.
        s.set_locked(false);
        s.edit(Actor::User, &[set(4.0)], None, "", t0 + 4 * S).unwrap();
        s.poll(t0 + 8 * S);
        assert_eq!(s.doc().snapshot().len(), 2);
        s.poll(t0 + 10 * S);
        assert!(file(&s).contains("4.0") && file(&s).contains(r#""/b""#), "{}", file(&s));
    }

    #[test]
    fn an_undone_edit_of_the_file_is_written_out_of_it() {
        for closing in [false, true] {
            let dir = ScratchDir::unborn("test-undo-merge");
            let s = open(&dir);
            let t0 = Instant::now();
            s.edit(Actor::User, &[set(1.0)], None, "", t0).unwrap();
            s.flush(t0);
            // Another program changes the file; the edit merges and is undone before autosave.
            let t1 = t0 + 10 * S;
            std::fs::write(s.file(), file(&s).replace("1.0", "7.0")).unwrap();
            s.poll(t1);
            assert_eq!(value(&s), Some(Value::Float(7.0)));
            s.undo(Actor::User, t1).unwrap();
            assert_eq!(value(&s), Some(Value::Float(1.0)));
            assert!(s.status(t1).unsaved, "the file still holds the undone edit");
            if closing {
                s.flush(t1);
            } else {
                s.poll(t1);
                s.poll(t1 + 2 * S);
            }
            assert!(!s.status(t1 + 2 * S).unsaved);
            drop(s);
            assert_eq!(value(&open(&dir)), Some(Value::Float(1.0)), "closing: {closing}");
        }
    }

    /// Lets every write of the project file fail, as a full disk does.
    fn block_writes(dir: &ScratchDir) {
        std::fs::create_dir(dir.path().join(TEMP_NAME)).unwrap();
    }

    #[test]
    fn a_project_whose_changes_cannot_be_written_stays_open() {
        let dir = ScratchDir::unborn("test-close-full");
        let s = open(&dir);
        let t0 = Instant::now();
        block_writes(&dir);
        s.edit(Actor::User, &[set(2.0)], None, "", t0).unwrap();
        let e = s.close(false).unwrap_err();
        assert!(e.0.contains("cannot write"), "{e}");
        // It takes edits as before, and closes once the file can be written.
        s.edit(Actor::User, &[set(3.0)], None, "", t0).unwrap();
        std::fs::remove_dir(dir.path().join(TEMP_NAME)).unwrap();
        s.close(false).unwrap();
        assert!(file(&s).contains("3.0"), "{}", file(&s));
        assert_eq!(s.edit(Actor::User, &[set(4.0)], None, "", t0).unwrap_err().0, CLOSED);
        assert_eq!(s.undo(Actor::User, t0).unwrap_err().0, CLOSED);
        s.reopen();
        s.edit(Actor::User, &[set(4.0)], None, "", t0).unwrap();
        // On purpose it closes without them.
        block_writes(&dir);
        s.close(true).unwrap();
        assert!(!file(&s).contains("4.0"), "{}", file(&s));
    }

    #[test]
    fn a_project_without_changes_closes_whatever_its_file_is_like() {
        let dir = ScratchDir::unborn("test-close-clean");
        let s = open(&dir);
        block_writes(&dir);
        s.close(false).unwrap();
        s.reopen();
        // Someone's broken text, and nothing changed in the editor.
        let t0 = Instant::now();
        std::fs::write(s.file(), "(version: 1, nodes: {").unwrap();
        s.poll(t0);
        assert!(s.status(t0).file_error.is_some());
        s.close(false).unwrap();
        s.reopen();
        // With a change, closing would lose it.
        s.edit(Actor::User, &[set(2.0)], None, "", t0).unwrap();
        assert!(s.close(false).unwrap_err().0.contains("does not merge"));
        // A project that never loaded has nothing to lose either.
        drop(s);
        let s = open(&dir);
        assert!(s.unloaded());
        s.close(false).unwrap();
        assert_eq!(file(&s), "(version: 1, nodes: {");
    }

    #[test]
    fn closing_right_after_an_edit_merges_an_edit_of_the_file_first() {
        let dir = ScratchDir::unborn("test-close-merge");
        let s = open(&dir);
        let text = file(&s).replace(r#""/a""#, r#""/b": (kind: "test.const"), "/a""#);
        std::fs::write(s.file(), text).unwrap();
        s.edit(Actor::User, &[set(2.0)], None, "", Instant::now()).unwrap();
        s.close(false).unwrap();
        assert!(file(&s).contains("2.0") && file(&s).contains(r#""/b""#), "{}", file(&s));
    }

    #[test]
    fn the_text_for_a_copy_has_the_changes_and_says_when_the_file_did_not_merge() {
        let dir = ScratchDir::unborn("test-copy");
        let s = open(&dir);
        let t0 = Instant::now();
        s.edit(Actor::User, &[set(2.0)], None, "", t0).unwrap();
        assert!(!s.copy_text().unwrap().keep_file);
        std::fs::write(s.file(), "broken").unwrap();
        s.poll(t0 + 5 * S);
        assert!(s.has_changes());
        let copy = s.copy_text().unwrap();
        assert!(copy.text.contains("2.0") && copy.keep_file, "{copy:?}");
    }

    #[test]
    fn autosave_waits_a_second_then_writes() {
        let dir = ScratchDir::unborn("test-autosave");
        let s = open(&dir);
        let t0 = Instant::now();
        s.edit(Actor::User, &[set(2.0)], None, "", t0).unwrap();
        s.poll(t0);
        assert!(!file(&s).contains("2.0"));
        assert!(s.status(t0).unsaved);
        s.poll(t0 + S);
        assert!(file(&s).contains(r#"params: {"value": 2.0}"#), "{}", file(&s));
        assert!(!s.status(t0 + S).unsaved);
        // Undo back to the written state: written again, so the file follows undo.
        s.undo(Actor::User, t0 + 2 * S).unwrap();
        s.poll(t0 + 2 * S);
        s.poll(t0 + 3 * S);
        assert!(!file(&s).contains("2.0"));
    }

    #[test]
    fn an_external_edit_is_merged_as_one_entry_and_keeps_ids() {
        let dir = ScratchDir::unborn("test-merge");
        let s = open(&dir);
        let id = s.doc().snapshot().resolve(&"/a".parse().unwrap());
        let t0 = Instant::now();
        let text =
            file(&s).replace(r#"(kind: "test.const")"#, r#"(kind: "test.const", params: {"value": 5})"#);
        std::fs::write(s.file(), &text).unwrap();
        s.poll(t0);
        assert_eq!(value(&s), Some(Value::Float(5.0)));
        assert_eq!(s.doc().snapshot().resolve(&"/a".parse().unwrap()), id);
        s.doc().with_history(|h| {
            assert_eq!(h.entries().len(), 1);
            assert_eq!(h.entries()[0].source, Source::ProjectFile);
        });
        // Then rewritten in canonical form.
        s.poll(t0 + S);
        s.poll(t0 + 2 * S);
        assert!(file(&s).contains(r#"{"value": 5.0}"#), "{}", file(&s));
        s.doc().with_history(|h| assert_eq!(h.entries().len(), 1));
    }

    #[test]
    fn a_file_edit_waits_while_the_user_edits() {
        let dir = ScratchDir::unborn("test-wait");
        let s = open(&dir);
        let t0 = Instant::now();
        s.edit(Actor::User, &[set(1.0)], None, "", t0).unwrap();
        let text = file(&s).replace(r#""/a""#, r#""/b": (kind: "test.const"), "/a""#);
        std::fs::write(s.file(), &text).unwrap();
        s.poll(t0 + S);
        assert!(s.status(t0 + S).merge_waiting);
        assert_eq!(s.doc().snapshot().len(), 1);
        // Autosave must not overwrite the waiting edit.
        s.poll(t0 + 2 * S);
        assert_eq!(file(&s), text);
        s.poll(t0 + 3 * S);
        assert_eq!(s.doc().snapshot().len(), 2);
        // The user's unsaved value survived the merge.
        assert_eq!(value(&s), Some(Value::Float(1.0)));
    }

    #[test]
    fn a_broken_file_pauses_autosave_until_it_is_fixed() {
        let dir = ScratchDir::unborn("test-broken");
        let s = open(&dir);
        let t0 = Instant::now();
        let good = file(&s);
        std::fs::write(s.file(), "(version: 3, nodes: {\"/a\": (kind: \"test.const\")})").unwrap();
        s.poll(t0);
        let err = s.status(t0).file_error.unwrap();
        assert!(err.contains("version 3"), "{err}");
        s.edit(Actor::User, &[set(3.0)], None, "", t0).unwrap();
        s.poll(t0 + 5 * S);
        assert!(file(&s).contains("version: 3"), "the broken file is someone's work; keep it");

        let fixed =
            good.replace(r#"(kind: "test.const")"#, r#"(kind: "test.const", params: {"value": 4.0})"#);
        std::fs::write(s.file(), &fixed).unwrap();
        s.poll(t0 + 9 * S);
        assert_eq!(s.status(t0 + 9 * S).file_error, None);
        assert_eq!(value(&s), Some(Value::Float(4.0)));
    }

    #[test]
    fn a_project_that_does_not_load_opens_empty_and_loads_once_fixed() {
        let dir = ScratchDir::unborn("test-badopen");
        std::fs::create_dir_all(dir.path()).unwrap();
        std::fs::write(dir.path().join(FILE_NAME), "(version: 1, nodes: {\"/a\": (kind: \"test.const\",")
            .unwrap();
        let s = open(&dir);
        assert!(s.doc().snapshot().is_empty());
        assert!(s.status(Instant::now()).file_error.is_some());
        s.poll(Instant::now());
        assert!(file(&s).ends_with(','), "not overwritten");
        std::fs::write(s.file(), "(version: 1, nodes: {\"/a\": (kind: \"test.const\")})").unwrap();
        s.poll(Instant::now());
        assert_eq!(s.doc().snapshot().len(), 1);
    }

    #[test]
    fn a_locked_project_that_opened_empty_loads_once_its_file_does() {
        let dir = ScratchDir::unborn("test-locked-badopen");
        std::fs::create_dir_all(dir.path()).unwrap();
        let broken = "(version: 1, nodes: {\"/a\": (kind: \"test.const\",";
        std::fs::write(dir.path().join(FILE_NAME), broken).unwrap();
        let s = open(&dir);
        s.set_locked(true);
        let t0 = Instant::now();
        // Reported, and never written over: not by a poll, a save or the save on closing.
        s.poll(t0);
        s.poll(t0 + 5 * S);
        assert!(s.save().is_err());
        s.flush(t0 + 5 * S);
        assert!(s.unloaded() && s.status(t0).file_error.is_some());
        assert_eq!(file(&s), broken);

        let good = "(version: 1, nodes: {\"/a\": (kind: \"test.const\", params: {\"value\": 5.0})})";
        std::fs::write(s.file(), good).unwrap();
        s.poll(t0 + 6 * S);
        assert_eq!(value(&s), Some(Value::Float(5.0)));
        assert!(!s.unloaded());
        assert_eq!(s.status(t0).file_error, None);
        // As if the project had opened so: nothing to undo, nothing to write.
        s.doc().with_history(|h| assert!(h.entries().is_empty()));
        s.poll(t0 + 9 * S);
        assert_eq!(file(&s), good);
        // Loaded now, so the lock holds as usual: later edits of the file wait for its end.
        std::fs::write(s.file(), good.replace("5.0", "6.0")).unwrap();
        s.poll(t0 + 10 * S);
        assert_eq!(value(&s), Some(Value::Float(5.0)));
    }

    #[cfg(windows)]
    #[test]
    fn a_file_held_by_another_program_at_open_loads_once_it_is_let_go() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = ScratchDir::unborn("test-held-open");
        std::fs::create_dir_all(dir.path()).unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, "(version: 1, nodes: {\"/a\": (kind: \"test.const\")})").unwrap();
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        let s = open(&dir);
        s.set_locked(true);
        s.poll(Instant::now());
        assert!(s.doc().snapshot().is_empty());
        let e = s.status(Instant::now()).file_error.unwrap();
        assert!(e.contains("cannot read"), "{e}");
        drop(held);
        s.poll(Instant::now());
        assert_eq!(s.doc().snapshot().len(), 1);
        assert_eq!(s.status(Instant::now()).file_error, None);
    }

    #[test]
    fn an_existing_project_that_is_missing_is_waited_for_not_made_anew() {
        let dir = ScratchDir::unborn("test-missing");
        let s = Session::open_existing(dir.path(), Arc::new(test_types()));
        s.set_locked(true);
        let t0 = Instant::now();
        s.poll(t0);
        s.poll(t0 + 5 * S);
        assert!(!dir.path().exists(), "nothing is made in its place");
        assert!(s.status(t0).file_error.unwrap().contains("is missing"));
        std::fs::create_dir_all(dir.path()).unwrap();
        std::fs::write(s.file(), "(version: 1, nodes: {\"/a\": (kind: \"test.const\")})").unwrap();
        s.poll(t0 + 6 * S);
        assert_eq!(s.doc().snapshot().len(), 1);
        assert_eq!(s.status(t0).file_error, None);
    }

    #[test]
    fn a_missing_project_is_not_written_over_when_unlocked() {
        let dir = ScratchDir::unborn("test-missing-unlocked");
        let s = Session::open_existing(dir.path(), Arc::new(test_types()));
        let t0 = Instant::now();
        s.poll(t0);
        s.poll(t0 + 5 * S);
        s.flush(t0 + 5 * S);
        assert!(!dir.path().exists());
        assert!(s.status(t0).file_error.is_some());
    }

    #[test]
    fn a_param_a_node_type_lost_does_not_block_the_project() {
        // A built-in that dropped a param (tex.composite's opacity) must not keep the project
        // from opening or merging; the value stays until it is removed.
        let dir = ScratchDir::unborn("test-stray");
        std::fs::create_dir_all(dir.path()).unwrap();
        let text = "(version: 1, nodes: {\"/a\": (kind: \"test.const\", params: {\"opacity\": 0.7})})";
        std::fs::write(dir.path().join(FILE_NAME), text).unwrap();
        let s = open(&dir);
        assert_eq!(s.status(Instant::now()).file_error, None);
        let net = s.doc().snapshot();
        let a = net.resolve(&"/a".parse::<NodePath>().unwrap()).unwrap();
        assert_eq!(net.node(a).unwrap().params.get("opacity"), Some(&Value::Float(0.7)));
        // Merged edits keep it too; edits from the UI may remove it.
        std::fs::write(s.file(), text.replace("0.7", "0.5")).unwrap();
        s.poll(Instant::now());
        assert_eq!(s.status(Instant::now()).file_error, None);
        let reset = Op::Reset { param: "/a.opacity".parse().unwrap() };
        s.edit(Actor::User, &[reset], None, "", Instant::now()).unwrap();
        let net = s.doc().snapshot();
        assert!(net.node(a).unwrap().params.is_empty());
    }

    #[test]
    fn without_autosave_only_save_writes() {
        let dir = ScratchDir::unborn("test-no-autosave");
        let s = open(&dir);
        let before = file(&s);
        s.set_autosave(false);
        let t0 = Instant::now();
        s.edit(Actor::User, &[set(5.0)], None, "", t0).unwrap();
        s.poll(t0 + 5 * S);
        s.flush(t0 + 6 * S);
        assert_eq!(file(&s), before, "neither autosave nor closing writes");
        assert!(s.status(t0 + 6 * S).unsaved);
        // Edits of the file still arrive.
        std::fs::write(
            s.file(),
            before.replace(r#"(kind: "test.const")"#, r#"(kind: "test.const", params: {"value": 7.0})"#),
        )
        .unwrap();
        s.poll(t0 + 9 * S);
        assert_eq!(value(&s), Some(Value::Float(7.0)));
        s.edit(Actor::User, &[set(8.0)], None, "", t0 + 9 * S).unwrap();
        assert!(s.save().unwrap());
        assert!(file(&s).contains("8.0"), "{}", file(&s));
    }

    #[test]
    fn a_binding_that_would_make_a_loop_costs_only_itself() {
        let dir = ScratchDir::unborn("test-bind-loop");
        std::fs::create_dir_all(dir.path()).unwrap();
        // /sum reads /a, so /a.value bound to /sum would be a loop.
        let text = r#"(version: 2, nodes: {
            "/a": (kind: "test.const", binds: {"value": "sum"}),
            "/sum": (kind: "test.add", inputs: {"a": "a"}),
            "/c": (kind: "test.const", params: {"value": 3.0}),
        })"#;
        std::fs::write(dir.path().join(FILE_NAME), text).unwrap();
        let s = open(&dir);
        let status = s.status(Instant::now());
        assert_eq!(status.file_error, None);
        assert_eq!(status.left_out.len(), 1, "{:?}", status.left_out);
        assert!(
            status.left_out[0].contains("binding /a.value to /sum would make a loop"),
            "{:?}",
            status.left_out
        );
        let net = s.doc().snapshot();
        assert_eq!(net.len(), 3);
        let id = |p: &str| net.resolve(&p.parse::<NodePath>().unwrap()).unwrap();
        assert!(net.node(id("/a")).unwrap().binds.is_empty());
        assert!(net.node(id("/sum")).unwrap().inputs.first().is_some_and(Option::is_some));

        // An edit of the file while it still holds the loop does not merge: the loop is tried
        // again and refused, and the file stays as typed.
        let t0 = Instant::now();
        let value_of_c = |s: &Session| {
            let net = s.doc().snapshot();
            net.node(net.resolve(&"/c".parse::<NodePath>().unwrap()).unwrap())
                .unwrap()
                .params
                .get("value")
                .cloned()
        };
        std::fs::write(s.file(), text.replace("3.0", "4.0")).unwrap();
        s.poll(t0);
        let err = s.status(t0).file_error.unwrap_or_default();
        assert!(err.contains("binding /a.value to /sum would make a loop"), "{err}");
        assert_eq!(value_of_c(&s), Some(Value::Float(3.0)));
        // Without the loop it merges.
        let fixed = text.replace(r#", binds: {"value": "sum"}"#, "").replace("3.0", "4.0");
        std::fs::write(s.file(), &fixed).unwrap();
        s.poll(t0 + S);
        let status = s.status(t0 + S);
        assert_eq!(status.file_error, None);
        assert!(status.left_out.is_empty(), "{:?}", status.left_out);
        assert_eq!(value_of_c(&s), Some(Value::Float(4.0)));
        // A binding added by the edit that would close a loop is refused the same way.
        let looped = fixed.replace(r#"inputs: {"a": "a"}"#, r#"inputs: {"a": "a", "b": "c"}"#).replace(
            r#""/c": (kind: "test.const", params: {"value": 4.0})"#,
            r#""/c": (kind: "test.const", params: {"value": 5.0}, binds: {"value": "sum"})"#,
        );
        std::fs::write(s.file(), &looped).unwrap();
        s.poll(t0 + 3 * S);
        let status = s.status(t0 + 3 * S);
        let err = status.file_error.unwrap_or_default();
        assert!(err.contains("binding /c.value to /sum would make a loop"), "{err}");
        assert!(status.left_out.is_empty(), "{:?}", status.left_out);
        assert_eq!(value_of_c(&s), Some(Value::Float(4.0)));
        s.poll(t0 + 6 * S);
        assert_eq!(file(&s), looped);
    }

    /// Every connection of `net` as `(reader, input, source)` paths, sorted.
    fn wires(net: &Network) -> Vec<(String, usize, String)> {
        let mut out: Vec<_> = net
            .nodes()
            .flat_map(|n| {
                n.inputs.iter().enumerate().filter_map(|(i, p)| {
                    let p = (*p)?;
                    Some((net.path_of(n.id)?.to_string(), i, net.path_of(p.node)?.to_string()))
                })
            })
            .collect();
        out.sort();
        out
    }

    /// Opens `text` as a project file; checks that every node and every connection but the
    /// one from `from` into `to` loaded, and that the reason names `words`.
    fn opens_without_one_wire(name: &str, text: &str, nodes: usize, from: &str, to: &str, words: &[&str]) {
        let dir = ScratchDir::unborn(name);
        std::fs::create_dir_all(dir.path()).unwrap();
        std::fs::write(dir.path().join(FILE_NAME), text).unwrap();
        let s = open(&dir);
        let status = s.status(Instant::now());
        assert_eq!(status.file_error, None);
        assert_eq!(status.nodes, nodes);
        assert_eq!(status.left_out.len(), 1, "{:?}", status.left_out);
        let why = &status.left_out[0];
        assert!(why.contains(&format!("the connection from {from} to {to}")), "{why}");
        for w in words {
            assert!(why.contains(w), "{w:?} not in {why}");
        }
        // What the file holds, minus that one wire.
        let types = test_types();
        let full = crate::content::diff(&Content::default(), &crate::file::load(text, &types).unwrap());
        let connects = full.iter().filter(|op| matches!(op, Op::Connect { .. })).count();
        let got = wires(&s.doc().snapshot());
        assert_eq!(got.len(), connects - 1, "{got:?}");
        assert!(!got.iter().any(|(r, _, f)| r == to && f == from), "{got:?}");

        // The file keeps the wire until a save, which copies it aside first.
        let before = file(&s);
        assert_eq!(before, text);
        assert!(s.save().unwrap());
        assert_eq!(std::fs::read_to_string(dir.path().join(BACKUP_NAME)).unwrap(), text);
        let reopened = open(&dir);
        assert_eq!(wires(&reopened.doc().snapshot()), got);
        assert!(reopened.status(Instant::now()).left_out.is_empty());
    }

    #[test]
    fn a_connection_that_would_make_a_loop_costs_only_itself() {
        // /seed feeds the feedback's `initial` and reads /tail, which reads the feedback: a loop,
        // since `initial` is read in the same frame. Connections load in the order of the
        // reading node's path, so the one into /tail comes last and is the one left out.
        let text = r#"(version: 2, nodes: {
            "/k": (kind: "test.const", params: {"value": 1.0}),
            "/fb": (kind: "test.feedback", inputs: {"initial": "seed", "previous": "tail"}),
            "/tail": (kind: "test.add", inputs: {"a": "fb", "b": "k"}),
            "/seed": (kind: "test.add", inputs: {"a": "tail", "b": "k"}),
            "/other": (kind: "test.add", inputs: {"a": "k"}),
        })"#;
        opens_without_one_wire(
            "test-wire-loop",
            text,
            5,
            "/fb",
            "/tail",
            &[
                "(input `a`) would close a loop: /tail -> /seed (`a`) -> /fb (`initial`) -> /tail (`a`)",
                "/fb reads `initial` in the same frame, only `previous` a frame later",
            ],
        );
    }

    #[test]
    fn a_loop_inside_a_component_costs_only_its_connection() {
        let text = r#"(version: 2, nodes: {
            "/k": (kind: "test.const", params: {"value": 1.0}),
            "/c": (kind: "test.comp"),
            "/c/src": (kind: "test.in", inputs: {"in": "/k"}),
            "/c/fb": (kind: "test.feedback", inputs: {"initial": "seed", "previous": "tail"}),
            "/c/tail": (kind: "test.add", inputs: {"a": "fb", "b": "src"}),
            "/c/seed": (kind: "test.add", inputs: {"a": "tail", "b": "src"}),
            "/c/out": (kind: "test.out", inputs: {"in": "tail"}),
            "/sink": (kind: "test.add", inputs: {"a": "c/out"}),
        })"#;
        opens_without_one_wire("test-wire-loop-comp", text, 8, "/c/fb", "/c/tail", &["/c/fb (`initial`)"]);
    }

    /// A project whose wire from /fb into /tail closes a loop through /seed; the wire is left
    /// out at open ([`a_connection_that_would_make_a_loop_costs_only_itself`]).
    const LOOPED: &str = r#"(version: 2, nodes: {
            "/k": (kind: "test.const", params: {"value": 1.0}),
            "/fb": (kind: "test.feedback", inputs: {"initial": "seed", "previous": "tail"}),
            "/tail": (kind: "test.add", inputs: {"a": "fb", "b": "k"}),
            "/seed": (kind: "test.add", inputs: {"a": "tail", "b": "k"}),
        })"#;

    /// The wire left out of [`LOOPED`] and the one a hand edit can remove instead to break
    /// the loop.
    const LEFT_OUT: (&str, usize, &str) = ("/tail", 0, "/fb");
    const OTHER: (&str, usize, &str) = ("/seed", 0, "/tail");

    fn has_wire(s: &Session, (to, input, from): (&str, usize, &str)) -> bool {
        wires(&s.doc().snapshot()).contains(&(to.to_string(), input, from.to_string()))
    }

    fn open_looped(name: &str, text: &str) -> (ScratchDir, Session) {
        let dir = ScratchDir::unborn(name);
        std::fs::create_dir_all(dir.path()).unwrap();
        std::fs::write(dir.path().join(FILE_NAME), text).unwrap();
        let s = open(&dir);
        assert_eq!(s.status(Instant::now()).left_out.len(), 1);
        assert!(!has_wire(&s, LEFT_OUT));
        (dir, s)
    }

    #[test]
    fn a_left_out_wire_comes_back_when_a_file_edit_breaks_the_loop_elsewhere() {
        let (dir, s) = open_looped("test-loop-retry", LOOPED);
        let bak = dir.path().join(BACKUP_NAME);
        let t0 = Instant::now();
        // Without an edit nothing merges and nothing is written, however long it waits.
        for i in 0..5 {
            s.poll(t0 + i * S);
        }
        assert_eq!(file(&s), LOOPED);
        assert!(!s.status(t0).can_undo, "no history entry");
        assert!(!bak.exists());
        // The user breaks the loop in the file by taking out another wire.
        let edited = LOOPED.replace(r#"inputs: {"a": "tail", "b": "k"}"#, r#"inputs: {"b": "k"}"#);
        assert_ne!(edited, LOOPED);
        std::fs::write(s.file(), &edited).unwrap();
        s.poll(t0 + 6 * S);
        let status = s.status(t0 + 6 * S);
        assert_eq!(status.file_error, None);
        assert!(status.left_out.is_empty(), "{:?}", status.left_out);
        assert!(has_wire(&s, LEFT_OUT), "the wire the file still holds arrives now");
        assert!(!has_wire(&s, OTHER));
        // Written again in canonical form, with the wire, and no copy is needed.
        s.poll(t0 + 7 * S);
        s.poll(t0 + 8 * S);
        assert!(
            file(&s).contains(r#""/tail": (kind: "test.add", inputs: {"a": "fb", "b": "k"})"#),
            "{}",
            file(&s)
        );
        assert!(!bak.exists(), "the file held nothing that was left out");
    }

    #[test]
    fn a_file_the_session_wrote_never_replaces_the_backup() {
        // A loop and a node this build does not know: every save would copy the file.
        let text = LOOPED.replace(
            r#""/k": (kind: "test.const", params: {"value": 1.0}),"#,
            r#""/k": (kind: "test.const", params: {"value": 1.0}), "/x": (kind: "gone.kind"),"#,
        );
        let (dir, s) = open_looped("test-loop-bak", &text);
        let bak = dir.path().join(BACKUP_NAME);
        assert_eq!(s.status(Instant::now()).broken.len(), 1);
        assert!(s.save().unwrap());
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), text, "the original, with the wire");
        // Still listed, now with the copy that holds it.
        let status = s.status(Instant::now());
        assert_eq!(status.left_out.len(), 1);
        assert_eq!(status.left_out_backup, Some(bak.display().to_string()));
        let t0 = Instant::now();
        s.edit(
            Actor::User,
            &[Op::Set { param: "/k.value".parse().unwrap(), value: Value::Float(2.0) }],
            None,
            "",
            t0,
        )
        .unwrap();
        assert!(s.save().unwrap());
        s.edit(
            Actor::User,
            &[Op::Set { param: "/k.value".parse().unwrap(), value: Value::Float(3.0) }],
            None,
            "",
            t0,
        )
        .unwrap();
        s.poll(t0 + 2 * S);
        s.poll(t0 + 3 * S);
        assert!(file(&s).contains("3.0"), "{}", file(&s));
        assert_eq!(s.save(), Ok(false));
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), text, "still the original");
        // A file someone else wrote is copied again on a save that needs a copy.
        let foreign = file(&s).replace("3.0", "4.0");
        std::fs::write(s.file(), &foreign).unwrap();
        s.poll(t0 + 5 * S);
        std::fs::write(s.file(), "garbage").unwrap();
        s.poll(t0 + 6 * S);
        assert!(s.status(t0 + 6 * S).file_error.is_some());
        assert!(s.save().unwrap());
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "garbage");
    }

    #[test]
    fn a_file_edit_that_closes_a_loop_is_refused_and_the_file_kept() {
        let dir = ScratchDir::unborn("test-loop-merge");
        std::fs::create_dir_all(dir.path()).unwrap();
        let open_text = LOOPED.replace(r#"inputs: {"a": "fb", "b": "k"}"#, r#"inputs: {"b": "k"}"#);
        std::fs::write(dir.path().join(FILE_NAME), &open_text).unwrap();
        let s = open(&dir);
        let t0 = Instant::now();
        assert!(s.status(t0).left_out.is_empty());
        // The user adds the wire that closes the loop, and changes a value beside it.
        let typed = LOOPED.replace("1.0", "2.0");
        std::fs::write(s.file(), &typed).unwrap();
        s.poll(t0);
        let status = s.status(t0);
        let err = status.file_error.clone().unwrap_or_default();
        assert!(
            err.contains(
                "the connection from /fb to /tail (input `a`) would close a loop: /tail -> /seed (`a`)"
            ),
            "{err}"
        );
        assert!(status.left_out.is_empty(), "{:?}", status.left_out);
        assert!(!has_wire(&s, LEFT_OUT));
        let k = |s: &Session| {
            let net = s.doc().snapshot();
            net.node(net.resolve(&"/k".parse::<NodePath>().unwrap()).unwrap())
                .unwrap()
                .params
                .get("value")
                .cloned()
        };
        assert_eq!(k(&s), Some(Value::Float(1.0)), "nothing of the edit merged");
        // Autosave pauses: the file stays as typed, also after an edit in the editor.
        s.edit(Actor::User, &[set_k(5.0)], None, "", t0).unwrap();
        s.poll(t0 + 5 * S);
        s.flush(t0 + 6 * S);
        assert_eq!(file(&s), typed);
        assert!(!dir.path().join(BACKUP_NAME).exists());
        // Fixed in the file, it merges.
        let fixed = typed.replace(r#"inputs: {"a": "tail", "b": "k"}"#, r#"inputs: {"b": "k"}"#);
        std::fs::write(s.file(), &fixed).unwrap();
        s.poll(t0 + 9 * S);
        assert_eq!(s.status(t0 + 9 * S).file_error, None);
        assert!(has_wire(&s, LEFT_OUT));
    }

    fn set_k(v: f64) -> Op {
        Op::Set { param: "/k.value".parse().unwrap(), value: Value::Float(v) }
    }

    #[test]
    fn closing_without_an_edit_leaves_a_file_with_a_loop_alone() {
        let (dir, s) = open_looped("test-loop-flush", LOOPED);
        s.flush(Instant::now());
        assert_eq!(file(&s), LOOPED);
        assert!(!dir.path().join(BACKUP_NAME).exists());
        assert_eq!(s.status(Instant::now()).left_out_backup, None, "the file still holds it");
        // After an edit, closing writes, with the copy first.
        s.edit(Actor::User, &[set_k(2.0)], None, "", Instant::now()).unwrap();
        s.flush(Instant::now());
        assert!(file(&s).contains("2.0"), "{}", file(&s));
        assert_eq!(std::fs::read_to_string(dir.path().join(BACKUP_NAME)).unwrap(), LOOPED);
        let status = s.status(Instant::now());
        assert_eq!((status.left_out.len(), status.left_out_backup.is_some()), (1, true));
    }

    #[test]
    fn a_wire_written_away_and_brought_back_by_a_file_edit_is_no_longer_listed() {
        let (dir, s) = open_looped("test-loop-back", LOOPED);
        let t0 = Instant::now();
        s.edit(Actor::User, &[set_k(2.0)], None, "", t0).unwrap();
        s.poll(t0 + 2 * S);
        s.poll(t0 + 3 * S);
        assert!(dir.path().join(BACKUP_NAME).exists());
        assert!(s.status(t0 + 3 * S).left_out_backup.is_some());
        // The user puts the wire back by hand and breaks the loop elsewhere.
        let back = file(&s)
            .replace(
                r#""/seed": (kind: "test.add", inputs: {"a": "tail", "b": "k"})"#,
                r#""/seed": (kind: "test.add", inputs: {"b": "k"})"#,
            )
            .replace(
                r#""/tail": (kind: "test.add", inputs: {"b": "k"})"#,
                r#""/tail": (kind: "test.add", inputs: {"a": "fb", "b": "k"})"#,
            );
        std::fs::write(s.file(), &back).unwrap();
        s.poll(t0 + 5 * S);
        assert!(has_wire(&s, LEFT_OUT));
        let status = s.status(t0 + 5 * S);
        assert_eq!(status.file_error, None);
        assert!(status.left_out.is_empty(), "{:?}", status.left_out);
        assert_eq!(status.left_out_backup, None);
    }

    #[test]
    fn a_loop_taken_out_of_the_file_needs_no_copy() {
        let (dir, s) = open_looped("test-loop-removed", LOOPED);
        let t0 = Instant::now();
        let edited = LOOPED.replace(r#"inputs: {"a": "fb", "b": "k"}"#, r#"inputs: {"b": "k"}"#);
        std::fs::write(s.file(), &edited).unwrap();
        s.poll(t0);
        assert!(s.status(t0).left_out.is_empty());
        s.edit(Actor::User, &[set_k(2.0)], None, "", t0).unwrap();
        s.poll(t0 + 2 * S);
        s.poll(t0 + 3 * S);
        assert!(file(&s).contains("2.0"), "{}", file(&s));
        assert!(!dir.path().join(BACKUP_NAME).exists(), "the file held nothing left out any more");
    }

    #[test]
    fn a_save_that_replaces_the_copy_of_a_left_out_wire_stops_naming_the_copy() {
        let (dir, s) = open_looped("test-loop-copy-replaced", LOOPED);
        let bak = dir.path().join(BACKUP_NAME);
        let t0 = Instant::now();
        s.edit(Actor::User, &[set_k(2.0)], None, "", t0).unwrap();
        s.poll(t0 + 2 * S);
        s.poll(t0 + 3 * S);
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), LOOPED);
        assert!(s.status(t0 + 3 * S).left_out_backup.is_some());
        // Someone breaks the file, and a save writes over it: the copy is of the broken file now.
        std::fs::write(s.file(), "garbage").unwrap();
        s.poll(t0 + 5 * S);
        assert!(s.status(t0 + 5 * S).file_error.is_some());
        assert_eq!(s.save(), Ok(true));
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "garbage");
        let status = s.status(t0 + 6 * S);
        assert_eq!(status.left_out_backup, None, "the copy no longer holds the wire");
        assert!(status.left_out.is_empty(), "{:?}", status.left_out);
    }

    #[test]
    fn save_overwrites_a_broken_file_on_request_and_keeps_a_copy() {
        let dir = ScratchDir::unborn("test-save");
        let s = open(&dir);
        let bak = dir.path().join(BACKUP_NAME);
        // A save over a file that loads makes no copy.
        assert_eq!(s.save(), Ok(false));
        assert!(!bak.exists());
        std::fs::write(s.file(), "garbage").unwrap();
        s.poll(Instant::now());
        assert!(s.status(Instant::now()).file_error.is_some());
        assert_eq!(s.save(), Ok(true));
        assert!(file(&s).contains("test.const"));
        assert_eq!(s.status(Instant::now()).file_error, None);
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "garbage");
        // The next one replaces it.
        std::fs::write(s.file(), "more garbage").unwrap();
        s.poll(Instant::now());
        assert_eq!(s.save(), Ok(true));
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "more garbage");
    }

    #[test]
    fn positions_from_an_old_layout_file_are_taken_over_once() {
        let dir = ScratchDir::unborn("test-legacy");
        std::fs::create_dir_all(dir.path()).unwrap();
        std::fs::write(dir.path().join(FILE_NAME), WITH_BROKEN).unwrap();
        let layout = r#"// penumbra editor layout: node positions, pan and zoom. Not part of the project content.
(
    version: 1,
    view: Some((
        pan: (-39.6, -283.2),
        zoom: 1.0,
    )),
    nodes: {
        "/a": (10.0, 20.0),
        "/gone": (5.0, 5.0),
        "/x": (400.0, 0.0),
    },
    sections: Some((params: true, viewer: true, changes: true)),
    options: Some((chan_bars: true, thumbnails: when_free)),
    column: Some(0.3),
)
"#;
        std::fs::write(dir.path().join(crate::legacy::LAYOUT_FILE), layout).unwrap();
        let s = open(&dir);
        let t0 = Instant::now();
        let pos = |s: &Session, p: &str| {
            let net = s.doc().snapshot();
            net.node(net.resolve(&p.parse::<NodePath>().unwrap()).unwrap()).unwrap().pos
        };
        assert_eq!(pos(&s, "/a"), Some([10.0, 20.0]));
        assert_eq!(pos(&s, "/x"), Some([400.0, 0.0]), "a placeholder too");
        assert_eq!(pos(&s, "/s"), None, "the layout had none for it");
        assert_eq!(s.doc().snapshot().thumbnails().0, penumbra_graph::ThumbnailMode::WhenFree);
        assert!(!s.status(t0).can_undo, "no history entry");
        assert!(s.status(t0).unsaved);
        s.poll(t0);
        s.poll(t0 + S);
        let text = file(&s);
        assert!(text.contains(r#""/a": (kind: "test.const", pos: [10.0, 20.0]),"#), "{text}");
        assert!(
            text.contains(
                r#""/x": (kind: "gone.kind", params: {"rate": 2}, inputs: {"in": "a"}, pos: [400.0, 0.0]),"#
            ),
            "{text}"
        );
        assert!(text.contains(r#""thumbnails": "when_free","#), "{text}");
        assert!(!s.status(t0 + S).unsaved);
        drop(s);
        // Once the file has positions, the layout file's are not looked at again.
        std::fs::write(
            dir.path().join(crate::legacy::LAYOUT_FILE),
            layout.replace("10.0, 20.0", "99.0, 99.0"),
        )
        .unwrap();
        let again = open(&dir);
        assert_eq!(pos(&again, "/a"), Some([10.0, 20.0]));
        assert!(!again.status(t0).unsaved);
    }

    const WITH_BROKEN: &str = r#"(version: 1, nodes: {
        "/a": (kind: "test.const"),
        "/s": (kind: "test.add", inputs: {"a": "x:left", "b": "a"}),
        "/x": (kind: "gone.kind", params: {"rate": 2}, inputs: {"in": "a"}),
    })"#;

    fn kind_of(s: &Session, path: &str) -> Option<String> {
        let net = s.doc().snapshot();
        Some(net.node(net.resolve(&path.parse::<NodePath>().ok()?)?)?.kind.clone())
    }

    #[test]
    fn a_node_that_does_not_load_keeps_its_entry_and_the_rest_opens() {
        let dir = ScratchDir::unborn("test-placeholder");
        std::fs::create_dir_all(dir.path()).unwrap();
        std::fs::write(dir.path().join(FILE_NAME), WITH_BROKEN).unwrap();
        let s = open(&dir);
        let t0 = Instant::now();
        let status = s.status(t0);
        assert_eq!(status.file_error, None);
        assert_eq!(status.broken.len(), 1);
        assert_eq!((status.broken[0].path.as_str(), status.broken[0].kind.as_str()), ("/x", "gone.kind"));
        assert!(status.broken[0].error.contains("unknown node kind"), "{:?}", status.broken);
        assert_eq!(kind_of(&s, "/s").as_deref(), Some("test.add"));
        // Autosave goes on and writes the entry back as it was.
        s.edit(Actor::User, &[set(2.0)], None, "", t0).unwrap();
        s.poll(t0);
        s.poll(t0 + S);
        let text = file(&s);
        assert!(
            text.contains(r#""/x": (kind: "gone.kind", params: {"rate": 2}, inputs: {"in": "a"}),"#),
            "{text}"
        );
        assert!(text.contains(r#""/s": (kind: "test.add", inputs: {"a": "x:left", "b": "a"}),"#), "{text}");
        assert!(text.contains(r#""/a": (kind: "test.const", params: {"value": 2.0}),"#), "{text}");
        assert!(!dir.path().join(BACKUP_NAME).exists(), "autosave makes no copy");

        // From the UI or the control channel it can be renamed and deleted, nothing else.
        let e = s
            .edit(
                Actor::User,
                &[Op::Set { param: "/x.entry".parse().unwrap(), value: Value::Text("".into()) }],
                None,
                "",
                t0,
            )
            .unwrap_err();
        assert!(e.0.contains("did not load"), "{e}");
        s.edit(
            Actor::User,
            &[Op::Rename { path: "/x".parse().unwrap(), name: "y".parse().unwrap() }],
            None,
            "",
            t0,
        )
        .unwrap();
        s.poll(t0 + 3 * S);
        s.poll(t0 + 4 * S);
        assert!(
            file(&s).contains(r#""/s": (kind: "test.add", inputs: {"a": "y:left", "b": "a"}),"#),
            "{}",
            file(&s)
        );
        assert!(file(&s).contains(r#""/y": (kind: "gone.kind""#), "{}", file(&s));
        // A save on request keeps a copy while a node did not load, but not of a file this
        // session wrote: that holds the document as it was.
        assert_eq!(s.save(), Ok(false));
        assert!(!dir.path().join(BACKUP_NAME).exists());
        let foreign =
            file(&s).replace(r#"(kind: "test.const", params: {"value": 2.0})"#, r#"(kind: "test.const")"#);
        std::fs::write(s.file(), &foreign).unwrap();
        s.save().unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join(BACKUP_NAME)).unwrap(), foreign);
        s.edit(Actor::User, &[Op::Delete { path: "/y".parse().unwrap() }], None, "", t0).unwrap();
        assert!(s.status(t0).broken.is_empty());
        s.poll(t0 + 5 * S);
        s.poll(t0 + 6 * S);
        assert!(file(&s).contains(r#""/s": (kind: "test.add", inputs: {"b": "a"}),"#), "{}", file(&s));
    }

    #[test]
    fn a_file_edit_that_breaks_one_node_merges_the_rest() {
        let dir = ScratchDir::unborn("test-merge_broken");
        let s = open(&dir);
        let t0 = Instant::now();
        let good = file(&s);
        let text = good.replace(
            r#""/a": (kind: "test.const"),"#,
            r#""/a": (kind: "test.const", params: {"value": 5}), "/b": (kind: "test.const", params: {"value": "five"}),"#,
        );
        assert_ne!(text, good);
        std::fs::write(s.file(), &text).unwrap();
        s.poll(t0);
        let status = s.status(t0);
        assert_eq!(status.file_error, None);
        assert_eq!(value(&s), Some(Value::Float(5.0)));
        assert_eq!(kind_of(&s, "/b").as_deref(), Some(penumbra_graph::broken::BROKEN_KIND));
        assert!(status.broken[0].error.contains("`value`"), "{:?}", status.broken);
        // Fixed in the file, it loads.
        std::fs::write(s.file(), text.replace(r#""five""#, "6")).unwrap();
        s.poll(t0 + S);
        assert_eq!(kind_of(&s, "/b").as_deref(), Some("test.const"));
        assert!(s.status(t0 + S).broken.is_empty());
    }

    #[test]
    fn a_deleted_file_is_written_again() {
        let dir = ScratchDir::unborn("test-deleted");
        let s = open(&dir);
        let t0 = Instant::now();
        std::fs::remove_file(s.file()).unwrap();
        s.poll(t0);
        s.poll(t0 + S);
        assert!(file(&s).contains("test.const"));
    }

    #[test]
    fn claude_edits_need_quiet_and_join_the_claim() {
        let dir = ScratchDir::unborn("test-claim");
        let s = open(&dir);
        let t0 = Instant::now();
        s.edit(Actor::User, &[set(1.0)], None, "", t0).unwrap();
        assert!(s.edit(Actor::Agent(Some(Agent::Claude)), &[set(2.0)], None, "", t0 + S).is_err());
        assert!(s.begin(Some(Agent::Claude), "tuning", t0 + S).is_err());
        s.begin(Some(Agent::Claude), "tuning", t0 + 4 * S).unwrap();
        assert!(s.edit(Actor::User, &[set(9.0)], None, "", t0 + 4 * S).is_err());
        s.edit(Actor::Agent(None), &[set(2.0)], None, "", t0 + 5 * S).unwrap();
        s.edit(Actor::Agent(None), &[set(3.0)], None, "", t0 + 6 * S).unwrap();
        s.doc().with_history(|h| {
            assert_eq!(h.entries().len(), 2, "the user's edit and Claude's claim");
            assert_eq!(h.entries().last().map(|e| e.source), Some(Source::ControlChannel(Agent::Claude)));
            assert_eq!(h.entries().last().map(|e| e.label.as_str()), Some("tuning"), "named by the claim");
        });
        assert!(s.end(t0 + 7 * S));
        s.edit(Actor::User, &[set(4.0)], None, "", t0 + 7 * S).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_read_pauses_autosave_until_it_reads_again() {
        let dir = ScratchDir::unborn("test-read_error");
        let s = open(&dir);
        let t0 = Instant::now();
        let good = file(&s);
        let unreadable = [0xff_u8, 0xfe, 0x00];
        std::fs::write(s.file(), unreadable).unwrap();
        s.poll(t0);
        let err = s.status(t0).file_error.unwrap();
        assert!(err.contains("not UTF-8"), "{err}");
        s.edit(Actor::User, &[set(3.0)], None, "", t0).unwrap();
        s.poll(t0 + 2 * S);
        assert_eq!(std::fs::read(s.file()).unwrap(), unreadable, "not written over");
        // The text it had before comes back: nothing to merge, and autosave goes on.
        std::fs::write(s.file(), &good).unwrap();
        s.poll(t0 + 3 * S);
        assert_eq!(s.status(t0 + 3 * S).file_error, None);
        s.poll(t0 + 5 * S);
        assert!(file(&s).contains(r#"{"value": 3.0}"#), "{}", file(&s));
    }

    #[test]
    fn an_edit_that_keeps_the_stamp_is_found_by_a_later_full_read() {
        let dir = ScratchDir::unborn("test-stamp");
        let s = open(&dir);
        let t0 = Instant::now();
        let age = |s: &Session| {
            let old = SystemTime::now() - Duration::from_secs(3600);
            let f = std::fs::File::options().write(true).open(s.file()).unwrap();
            f.set_modified(old).unwrap();
            old
        };
        s.edit(Actor::User, &[set(5.0)], None, "", t0).unwrap();
        s.poll(t0);
        s.poll(t0 + S);
        assert!(file(&s).contains(r#"{"value": 5.0}"#), "{}", file(&s));
        let old = age(&s);
        s.poll(t0 + 2 * S);
        // Same length, same modification time: the next polls look at the stamp only.
        std::fs::write(s.file(), file(&s).replace("5.0", "6.0")).unwrap();
        std::fs::File::options().write(true).open(s.file()).unwrap().set_modified(old).unwrap();
        s.poll(t0 + 4 * S);
        assert_eq!(value(&s), Some(Value::Float(5.0)));
        for i in 0..FULL_READ_EVERY {
            s.poll(t0 + 5 * S + i * S);
        }
        assert_eq!(value(&s), Some(Value::Float(6.0)));
    }

    #[test]
    fn locking_ends_claudes_claim_so_osc_values_arrive() {
        let dir = ScratchDir::unborn("test-lock_claim");
        let s = open(&dir);
        let t0 = Instant::now();
        s.begin(None, "tuning", t0).unwrap();
        assert!(s.edit_live(&[set(2.0)], t0).is_err(), "the claim holds up OSC while unlocked");
        s.set_locked(true);
        s.edit_live(&[set(3.0)], t0 + S).unwrap();
        assert_eq!(value(&s), Some(Value::Float(3.0)));
        s.set_locked(false);
        assert_eq!(s.status(t0 + S).edit.mode, "user");
    }

    #[test]
    fn a_text_too_large_to_read_back_is_not_written() {
        assert!(check_size("ab", 2).is_ok());
        let e = check_size("abc", 2).unwrap_err();
        assert!(e.0.contains("not written"), "{e}");
    }
}
