//! Opening another project never loses the work in the open one: changes that cannot be written
//! keep it open, and it goes on when the other one does not start.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use penumbra_core::scratch::ScratchDir;
use penumbra_project::{Actor, CLOSED, Content, Session, TEMP_NAME};
use serde_json::json;

use super::{Fixture, eventually};

/// Lets every write of the open project's file fail, as a full disk does.
fn block_writes(f: &Fixture) {
    std::fs::create_dir(f.engine.session().dir().join(TEMP_NAME)).unwrap();
}

fn has(f: &Fixture, path: &str) -> bool {
    f.engine.session().doc().snapshot().resolve(&path.parse().unwrap()).is_some()
}

#[test]
fn a_project_that_cannot_be_written_is_left_only_on_purpose() {
    let f = Fixture::new("switch-full");
    let (new, other) = (ScratchDir::unborn("switch-full-new"), ScratchDir::new("switch-full-other").unwrap());
    let ron = other.path().join("project.ron");
    std::fs::write(&ron, "(version: 2, nodes: {})").unwrap();
    let dir = f.engine.session().dir().to_path_buf();
    block_writes(&f);
    f.call("node.create", json!({"path": "/work", "kind": "chan.constant"}));

    let e = f.fail("project.open", json!({"dir": other.path()}));
    assert!(e.contains("cannot be saved") && e.contains("cannot write") && e.contains("discard"), "{e}");
    f.fail("project.new", json!({"dir": new.path()}));
    assert!(!new.path().exists(), "a refused project.new leaves no folder");
    // Nothing stopped, and the project goes on as before.
    assert_eq!(f.engine.generation(), 0);
    assert!(has(&f, "/work"));
    f.engine.on_cook(|_| ()).unwrap();
    f.call("node.create", json!({"path": "/more", "kind": "chan.constant"}));

    // On purpose it goes, and the file is as it was.
    f.call("project.open", json!({"dir": other.path(), "discard": true}));
    assert!(!has(&f, "/work"));
    let left = std::fs::read_to_string(dir.join("project.ron")).unwrap();
    assert!(!left.contains("/work"), "{left}");
}

#[test]
fn a_running_measurement_keeps_its_project_open() {
    let f = Fixture::new("switch-measuring");
    let other = ScratchDir::new("switch-measuring-other").unwrap();
    std::fs::write(other.path().join("project.ron"), "(version: 2, nodes: {})").unwrap();
    assert!(f.engine.begin_measurement());
    let e = f.fail("project.open", json!({"dir": other.path()}));
    assert!(e.contains("measurement"), "{e}");
    assert_eq!(f.engine.generation(), 0);
    f.engine.on_cook(|_| ()).unwrap();
    f.engine.end_measurement();
    f.call("project.open", json!({"dir": other.path()}));
    assert_eq!(f.engine.generation(), 1);
}

#[test]
fn a_copy_takes_the_changes_the_project_cannot_write() {
    let f = Fixture::new("copy-full");
    let target = ScratchDir::unborn("copy-full-to");
    block_writes(&f);
    f.call("node.create", json!({"path": "/work", "kind": "chan.constant"}));
    f.call("project.save_as", json!({"dir": target.path()}));
    assert!(has(&f, "/work"), "the copy opened with the changes");
    let copy = std::fs::read_to_string(target.path().join("project.ron")).unwrap();
    assert!(copy.contains("/work"), "{copy}");
}

/// Runs `call` on a thread of its own, held up just before the open project closes, and `meanwhile`
/// before it goes on.
fn held_up(f: &Fixture, call: impl FnOnce() -> String + Send, meanwhile: impl FnOnce()) -> String {
    std::thread::scope(|s| {
        let switching = f.engine.switching.lock().unwrap();
        let call = s.spawn(call);
        std::thread::sleep(Duration::from_millis(500));
        meanwhile();
        drop(switching);
        call.join().unwrap()
    })
}

#[test]
fn a_copy_that_fails_deletes_nothing_of_others() {
    let f = Fixture::new("copy-others");
    let target = ScratchDir::new("copy-others-to").unwrap();
    std::fs::write(f.engine.session().dir().join("look.wgsl"), "// a shader").unwrap();
    // Files arrive in the empty folder while the project closes; one is in the way of the copy.
    let e = held_up(
        &f,
        || f.fail("project.save_as", json!({"dir": target.path()})),
        || {
            std::fs::create_dir_all(target.join("look.wgsl")).unwrap();
            std::fs::write(target.join("look.wgsl/photo.jpg"), "mine").unwrap();
            std::fs::write(target.join("diary.txt"), "mine").unwrap();
        },
    );
    assert!(e.contains("not empty"), "{e}");
    for file in ["look.wgsl/photo.jpg", "diary.txt"] {
        assert_eq!(std::fs::read_to_string(target.join(file)).unwrap(), "mine", "{file}");
    }
    assert_eq!(std::fs::read_dir(target.path()).unwrap().count(), 2, "and nothing was added");
    f.call("node.create", json!({"path": "/goes_on", "kind": "chan.constant"}));
}

/// Windows refuses to read a file another program holds for itself: the copy fails halfway.
#[cfg(windows)]
#[test]
fn a_copy_that_fails_halfway_stays_and_is_no_project() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new("copy-half");
    let root = ScratchDir::new("copy-half-to").unwrap();
    let dir = f.engine.session().dir().to_path_buf();
    std::fs::create_dir(dir.join("media")).unwrap();
    std::fs::write(dir.join("a.wgsl"), "// a shader").unwrap();
    std::fs::write(dir.join("media/held.mp4"), "film").unwrap();
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(dir.join("media/held.mp4")).unwrap();
    let new = root.join("new");
    let e = f.fail("project.save_as", json!({"dir": new}));
    assert!(
        e.contains("held.mp4") && e.contains(&format!("unfinished copy stays in {}", new.display())),
        "{e}"
    );
    assert_eq!(std::fs::read_to_string(new.join("a.wgsl")).unwrap(), "// a shader", "nothing is deleted");
    assert!(!new.join("project.ron").exists());
    drop(held);
    f.call("project.save_as", json!({"dir": root.join("again")}));
    assert_eq!(std::fs::read_to_string(root.join("again/media/held.mp4")).unwrap(), "film");
}

#[test]
fn only_the_project_the_caller_means_closes_without_its_changes() {
    let f = Fixture::new("switch-mixed");
    let (b, target) = (ScratchDir::unborn("switch-mixed-b"), ScratchDir::unborn("switch-mixed-to"));
    let empty = ScratchDir::new("switch-mixed-c").unwrap();
    std::fs::write(empty.join("project.ron"), "(version: 2, nodes: {})").unwrap();
    let a = f.engine.session();
    let other = Arc::new(Session::open(b.path(), f.engine.types().clone(), &Content::default()).unwrap());
    // Another project opens while the call waits, and its changes cannot be written.
    let opens = || {
        std::fs::create_dir_all(b.join(TEMP_NAME)).unwrap();
        f.engine.show_session(&other);
        if !has(&f, "/work") {
            f.call("node.create", json!({"path": "/work", "kind": "chan.constant"}));
        }
    };
    let (dir_a, dir_c) = (a.dir().to_path_buf(), empty.path().to_path_buf());
    type Call<'a> = Box<dyn FnOnce() -> String + Send + 'a>;
    let calls: [(&str, Call<'_>); 3] = [
        ("save_as", Box::new(|| f.fail("project.save_as", json!({"dir": target.path()})))),
        ("open", Box::new(|| f.fail("project.open", json!({"dir": dir_c, "discard": true})))),
        // Reopened afresh, a project's own changes go without a word.
        (
            "fresh",
            Box::new(|| {
                let fill = |_: &std::path::Path| Ok(Content::default());
                crate::projects::open_fresh(&f.engine, &dir_a, crate::engine::Unsaved::Refuse, fill)
                    .unwrap_err()
                    .0
            }),
        ),
    ];
    for (name, call) in calls {
        f.engine.show_session(&a);
        let e = held_up(&f, call, opens);
        assert!(e.contains("opened meanwhile"), "{name}: {e}");
        assert!(Arc::ptr_eq(&f.engine.session(), &other), "{name}: it stays open");
        f.call("node.set", json!({"path": "/work", "params": {"value0": 0.5}}));
    }
    assert!(!target.path().exists(), "nothing is copied");
    std::fs::remove_dir(b.join(TEMP_NAME)).unwrap();
}

#[test]
fn a_thread_that_does_not_start_leaves_the_old_project_running() {
    let f = Fixture::new("switch-threads");
    f.call("node.create", json!({"path": "/n", "kind": "chan.noise"}));
    // The cook, pacer, project and osc threads of the new project, each failing once; the first
    // thread of the old one then fails too and is tried again.
    for n in 0..4 {
        let other = ScratchDir::unborn(&format!("switch-threads-{n}"));
        f.engine.spawns_left.store(n, Ordering::Release);
        let e = f.fail("project.new", json!({"dir": other.path()}));
        assert!(e.contains("cannot start a thread") && !e.contains("nothing plays"), "{n}: {e}");
        assert!(f.engine.spawns_left.load(Ordering::Acquire) < -4, "every thread of the old one started");
        // It cooks by itself, takes edits and saves them.
        f.call("node.watch", json!({"path": "/n"}));
        let cooks = || f.call("node.info", json!({"path": "/n"}))["status"]["cooks"].as_u64().unwrap_or(0);
        let before = cooks();
        eventually("/n to cook again", || cooks() > before + 2);
        let path = format!("/after{n}");
        f.call("node.create", json!({"path": path, "kind": "chan.constant"}));
        eventually("the autosave", || f.file().contains(&path));
    }
    let other = ScratchDir::unborn("switch-threads-after");
    f.call("project.new", json!({"dir": other.path()}));
    assert!(!has(&f, "/n"), "with threads to spare the switch works again");
}

#[test]
fn a_cut_still_running_leaves_the_project_opened_meanwhile_alone() {
    let f = Fixture::new("switch-cut");
    let other = ScratchDir::unborn("switch-cut-b");
    f.call("node.create", json!({"path": "/a", "kind": "chan.constant"}));
    // The cut took up the project it began in; before it deletes, another one is open.
    let (session, generation) = f.engine.current();
    f.call("project.new", json!({"dir": other.path()}));
    f.call("node.create", json!({"path": "/a", "kind": "chan.constant"}));
    let paths = ["/a".parse().unwrap()];
    let cut = crate::clipboard::cut_in(&f.engine, &session, generation, Actor::User, &paths);
    let e = cut.map(|_| ()).unwrap_err();
    assert_eq!(e.0, CLOSED);
    assert!(has(&f, "/a"), "the open project keeps its node");
    let old = std::fs::read_to_string(session.file()).unwrap();
    assert!(old.contains("/a"), "so does the closed one: {old}");
}
