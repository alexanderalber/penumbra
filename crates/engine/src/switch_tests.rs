//! Opening another project never loses the work in the open one: changes that cannot be written
//! keep it open, and it goes on when the other one does not start.

use std::sync::atomic::Ordering;

use penumbra_core::scratch::ScratchDir;
use penumbra_project::{Actor, CLOSED, TEMP_NAME};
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
