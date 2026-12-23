//! `table.web` end to end against a web server of the test's own on 127.0.0.1.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use serde_json::json;

use super::{Fixture, eventually};

#[test]
fn a_web_answer_fills_a_table_and_stays_while_the_server_is_away() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/trains", server.local_addr().unwrap());
    let (count, down) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
    let (n, away) = (count.clone(), down.clone());
    std::thread::spawn(move || {
        for conn in server.incoming() {
            let Ok(mut conn) = conn else { return };
            let mut head = Vec::new();
            let mut b = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && conn.read(&mut b).is_ok_and(|n| n > 0) {
                head.push(b[0]);
            }
            let i = n.fetch_add(1, Ordering::SeqCst) + 1;
            let body =
                format!(r#"{{"departures": [{{"to": "Süd", "min": {i}}}, {{"to": "Nord", "min": 9}}]}}"#);
            let status = if away.load(Ordering::SeqCst) { "503 Busy" } else { "200 OK" };
            let len = body.len();
            write!(conn, "HTTP/1.1 {status}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{body}")
                .ok();
        }
    });
    let f = Fixture::new("web");
    let state = |name: &str| {
        let read = f.registry.dispatch("chan.read", &json!({"path": "/ok"}));
        let channels = read["result"]["channels"].as_array().cloned().unwrap_or_default();
        channels.iter().find(|c| c["name"] == name).and_then(|c| c["value"].as_f64())
    };
    let params = json!({"url": url, "every": 0, "path": "departures", "columns": "to min"});
    f.call("node.create", json!({"path": "/web", "kind": "table.web", "params": params}));
    f.call("node.create", json!({"path": "/ok", "kind": "chan.null"}));
    f.call("node.connect", json!({"from": "/web", "output": "state", "to": "/ok"}));
    f.call("node.watch", json!({"path": "/ok"}));
    eventually("the answer", || state("ok") == Some(1.0));
    assert_eq!(state("rows"), Some(3.0));
    let table = f.call("table.read", json!({"path": "/web"}));
    assert_eq!(table["rows"], json!([["to", "min"], ["Süd", "1"], ["Nord", "9"]]), "{table}");

    // Every rise of `trigger` asks once more.
    let press = |v: f64| f.call("node.set", json!({"path": "/web", "params": {"trigger": v}}));
    press(1.0);
    eventually("the second answer", || f.call("table.read", json!({"path": "/web"}))["rows"][1][1] == "2");
    assert_eq!(count.load(Ordering::SeqCst), 2);

    down.store(true, Ordering::SeqCst);
    press(0.0);
    // The node has to see the fall before the next rise.
    f.engine.on_cook(|_| ()).unwrap();
    let pass = f.engine.view().pass;
    eventually("a pass", || f.engine.view().pass > pass + 1);
    press(1.0);
    eventually("the fault", || state("ok") == Some(0.0));
    let info = f.call("node.info", json!({"path": "/web"}));
    let warning = info["status"]["warning"].as_str().unwrap_or_default().to_string();
    assert!(warning.contains("503") && warning.contains("holding the last answer"), "{info}");
    assert_eq!(f.call("table.read", json!({"path": "/web"}))["rows"][1][1], "2");

    f.call("node.set", json!({"path": "/web", "params": {"url": "ftp://x"}}));
    eventually("the refusal", || {
        f.registry.dispatch("chan.read", &json!({"path": "/ok"}));
        f.call("node.info", json!({"path": "/web"}))["status"]["error"]
            .as_str()
            .is_some_and(|e| e.contains("https://"))
    });
}
