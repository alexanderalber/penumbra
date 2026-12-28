//! Data from the web: asks a URL again and again on a thread of its own and makes a table of
//! the answer.
//!
//! The request itself is made by the system's `curl`, which Windows and macOS bring along and
//! nearly every Linux has. It uses the system's certificates and proxies, and a fault in it
//! cannot reach this process. It gets its options over stdin, so a key in a header does not show
//! in the list of processes, and it reads no `.curlrc`.
//!
//! Nothing here blocks the caller: dropping a [`Fetcher`] tells its thread to end the request.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use penumbra_core::table::{Format, MAX_CELLS};
use penumbra_core::{Table, lock};
use serde_json::Value;

use crate::parse::{MAX_COLUMNS, MAX_DEPTH, MAX_TEXT};

/// Largest answer that is read.
pub const MAX_BODY: usize = 8 * 1024 * 1024;
/// Most rows made of a JSON answer, the names not counted.
pub const MAX_WEB_ROWS: usize = 4096;
/// Longest name of a column made from the keys of a JSON answer.
const MAX_NAME: usize = 256;
/// A failed request is tried again after this long, or after the request's own interval when
/// that is shorter.
const RETRY: Duration = Duration::from_secs(30);
/// How long a changed request waits, so that a dragged slider does not ask at every step.
const SETTLE: Duration = Duration::from_millis(300);
/// How often a running request is looked at.
const POLL: Duration = Duration::from_millis(15);

/// What to ask for, and how often.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub url: String,
    /// `Name: value` each.
    pub headers: Vec<String>,
    /// From the end of one request to the next; zero asks once.
    pub every: Duration,
    pub timeout: Duration,
}

/// What an answer is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// JSON when it starts like it, else by the extension in the URL, else lines.
    #[default]
    Auto,
    Json,
    Text(Format),
}

/// How an answer becomes a table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    pub kind: Kind,
    /// Where in a JSON answer the rows are: keys and indices joined by dots.
    pub path: String,
    /// The columns to take from a JSON answer, empty for all.
    pub columns: Vec<String>,
}

/// Where a [`Fetcher`] stands.
#[derive(Clone, Debug, Default)]
pub struct Latest {
    /// Counts up whenever anything below changed.
    pub version: u64,
    /// The last answer that could be read.
    pub table: Option<Arc<Table>>,
    /// Why the last request, or reading its answer, failed.
    pub error: Option<String>,
    /// What was left out of the table.
    pub note: Option<String>,
}

struct State {
    request: Request,
    shape: Shape,
    /// Counts the wishes for a request: a changed one, or [`Fetcher::refresh`].
    asked: u64,
    /// A change waits for [`SETTLE`]; the first request and a refresh do not.
    settle: bool,
    latest: Latest,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    stop: AtomicBool,
}

/// Asks for one URL until it is dropped.
pub struct Fetcher(Arc<Shared>);

impl Fetcher {
    /// Starts asking. `wake` is called from the thread whenever [`Fetcher::latest`] changed.
    pub fn new(request: Request, shape: Shape, wake: impl Fn() + Send + 'static) -> Result<Fetcher, String> {
        let state = State { request, shape, asked: 1, settle: false, latest: Latest::default() };
        let shared = Arc::new(Shared {
            state: Mutex::new(state),
            changed: Condvar::new(),
            stop: AtomicBool::new(false),
        });
        let link = shared.clone();
        std::thread::Builder::new()
            .name("web".into())
            .spawn(move || run(&link, &wake))
            .map_err(|e| format!("cannot start a thread for the request: {e}"))?;
        Ok(Fetcher(shared))
    }

    /// Takes over what changed. Another URL or other headers let go of the old answer.
    pub fn configure(&self, request: &Request, shape: &Shape) {
        let mut s = lock(&self.0.state);
        if s.request == *request && s.shape == *shape {
            return;
        }
        if s.request.url != request.url || s.request.headers != request.headers {
            s.asked += 1;
            s.settle = true;
            s.latest = Latest { version: s.latest.version + 1, ..Latest::default() };
        }
        s.request = request.clone();
        s.shape = shape.clone();
        drop(s);
        self.0.changed.notify_all();
    }

    /// Asks now, whatever the interval says.
    pub fn refresh(&self) {
        let mut s = lock(&self.0.state);
        s.asked += 1;
        s.settle = false;
        drop(s);
        self.0.changed.notify_all();
    }

    pub fn latest(&self) -> Latest {
        lock(&self.0.state).latest.clone()
    }
}

impl Drop for Fetcher {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Release);
        // Under the lock, so the thread cannot miss it between its look at `stop` and its wait.
        drop(lock(&self.0.state));
        self.0.changed.notify_all();
    }
}

fn run(link: &Shared, wake: &impl Fn()) {
    let mut answered = 0;
    let mut ended: Option<(Instant, bool)> = None;
    let mut body: Option<Vec<u8>> = None;
    let mut read_as: Option<Shape> = None;
    // Why the last request got no answer. Reading an older one in another way does not end it.
    let mut fault: Option<String> = None;
    loop {
        let mut s = lock(&link.state);
        let (request, shape, asked) = loop {
            if link.stop.load(Ordering::Acquire) {
                return;
            }
            if s.latest.table.is_none() && s.latest.error.is_none() && s.asked != answered {
                // Another address: its predecessor's answer is not read again.
                body = None;
            }
            if body.is_some() && read_as.as_ref() != Some(&s.shape) {
                break (s.request.clone(), s.shape.clone(), None);
            }
            let wait = if s.asked != answered {
                if !s.settle {
                    break (s.request.clone(), s.shape.clone(), Some(s.asked));
                }
                s.settle = false;
                // Another change within this time sets `settle` again.
                Some(SETTLE)
            } else {
                due(&s.request, ended).map(|at| at.saturating_duration_since(Instant::now()))
            };
            match wait {
                Some(d) if d.is_zero() => break (s.request.clone(), s.shape.clone(), Some(s.asked)),
                Some(d) => {
                    s = link.changed.wait_timeout(s, d).unwrap_or_else(|e| e.into_inner()).0;
                }
                None => s = link.changed.wait(s).unwrap_or_else(|e| e.into_inner()),
            }
        };
        drop(s);
        if let Some(asked) = asked {
            let gone = || link.stop.load(Ordering::Acquire) || lock(&link.state).asked != asked;
            let answer = fetch(&request, &gone);
            if gone() {
                // Changed or refreshed meanwhile: that request counts.
                continue;
            }
            answered = asked;
            ended = Some((Instant::now(), false));
            fault = match answer {
                Ok(b) => {
                    body = Some(b);
                    read_as = None;
                    None
                }
                Err(e) => {
                    // The answer held may have been read in another shape and dropped, for this
                    // request: read it again.
                    read_as = None;
                    Some(e)
                }
            };
        }
        let made = body.as_ref().filter(|_| read_as.as_ref() != Some(&shape)).map(|b| {
            read_as = Some(shape.clone());
            table_of(b, &request.url, &shape)
        });
        if let Some((_, ok)) = &mut ended {
            // An answer that cannot be read is asked for again as soon as a missing one.
            *ok = fault.is_none() && made.as_ref().is_none_or(Result::is_ok);
        }
        // Compared before the lock, which a cook waits for. Only this thread changes the table,
        // but for `configure`, which lets go of it.
        let old = lock(&link.state).latest.table.clone();
        let made = made.map(|m| {
            m.map(|(table, note)| (old.filter(|o| **o == table).unwrap_or_else(|| Arc::new(table)), note))
        });
        let mut s = lock(&link.state);
        if s.asked != answered {
            continue;
        }
        let latest = &mut s.latest;
        let mut error = fault.clone();
        match made {
            Some(Ok((table, note))) => {
                latest.table = Some(table);
                latest.note = note;
            }
            Some(Err(e)) => error = error.or(Some(e)),
            None => {}
        }
        latest.error = error;
        latest.version += 1;
        drop(s);
        wake();
    }
}

/// When the next request is due by itself.
fn due(request: &Request, ended: Option<(Instant, bool)>) -> Option<Instant> {
    let (at, ok) = ended?;
    let every = Some(request.every).filter(|e| !e.is_zero());
    let wait = if ok { every? } else { every.map_or(RETRY, |e| e.min(RETRY)) };
    at.checked_add(wait)
}

/// The system's own curl on Windows, by its full path; elsewhere the first one in PATH.
fn curl() -> std::path::PathBuf {
    if cfg!(windows)
        && let Some(root) = std::env::var_os("SystemRoot")
    {
        let own = std::path::Path::new(&root).join("System32").join("curl.exe");
        if own.is_file() {
            return own;
        }
    }
    "curl".into()
}

/// Checks a URL and headers before curl sees them.
pub fn check(request: &Request) -> Result<(), String> {
    let url = request.url.trim();
    let lower = url.to_ascii_lowercase();
    if url.is_empty() {
        return Err("`url` is empty: type the address, such as https://example.org/data.json".into());
    }
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("`url` has to start with https:// or http://".into());
    }
    if url.chars().any(|c| c.is_control() || c == ' ') {
        return Err("`url` holds a space or a line break: write a space as %20".into());
    }
    for h in &request.headers {
        let name = h.split_once(':').map(|(n, _)| n).unwrap_or_default();
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if name.is_empty() || !name.chars().all(plain) || h.chars().any(char::is_control) {
            // Without the line itself: it may hold a key.
            return Err("`headers` holds a line that is not `Name: value`".into());
        }
    }
    Ok(())
}

/// curl's options as the config file it reads from stdin.
fn config(request: &Request) -> String {
    let quoted = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let seconds = request.timeout.as_secs_f64();
    let mut c = String::from(
        "silent\nshow-error\nfail\ngloboff\nmax-redirs = 5\nproto = \"=http,https\"\n\
         proto-redir = \"=http,https\"\nwrite-out = \"%{stderr}%{http_code} %{redirect_url}\"\n",
    );
    // A header often holds a key, and curl would hand it to whatever server a redirect names.
    if request.headers.is_empty() {
        c.push_str("location\n");
    }
    c.push_str(&format!("max-time = {seconds:.1}\nuser-agent = \"penumbra\"\n"));
    for h in &request.headers {
        c.push_str(&format!("header = {}\n", quoted(h)));
    }
    c.push_str(&format!("url = {}\n", quoted(request.url.trim())));
    c
}

/// One request: the answer's body, or why there is none. Ends early when `gone` says so.
fn fetch(request: &Request, gone: &dyn Fn() -> bool) -> Result<Vec<u8>, String> {
    check(request)?;
    let mut command = Command::new(curl());
    command.args(["-q", "--config", "-"]);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flashes up over the show.
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "the program curl is missing on this machine: install it".to_string()
        } else {
            format!("cannot start curl: {e}")
        }
    })?;
    // On a thread, since a curl that hangs may not read it. The pipe closes when it is written:
    // curl starts then. A curl that ended already says why itself.
    let options = config(request);
    let told = child.stdin.take().and_then(|mut i| {
        let write = move || drop(i.write_all(options.as_bytes()));
        std::thread::Builder::new().name("web options".into()).spawn(write).ok()
    });
    let full = Arc::new(AtomicBool::new(false));
    let body = child.stdout.take().and_then(|o| reader(o, MAX_BODY, full.clone()));
    let said = child.stderr.take().and_then(|o| reader(o, 4096, Arc::default()));
    if told.is_none() || body.is_none() || said.is_none() {
        child.kill().ok();
        child.wait().ok();
        return Err("cannot start a thread for the answer".into());
    }
    let limit = request.timeout + Duration::from_secs(2);
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {}
            Err(e) => break Err(format!("curl: {e}")),
        }
        let why = if gone() {
            "stopped".to_string()
        } else if full.load(Ordering::Acquire) {
            format!("the answer is larger than {} MB", MAX_BODY / 1024 / 1024)
        } else if started.elapsed() > limit {
            format!("no answer within {:.0} s", request.timeout.as_secs_f64())
        } else {
            std::thread::sleep(POLL);
            continue;
        };
        child.kill().ok();
        child.wait().ok();
        break Err(why);
    };
    let take =
        |r: Option<std::thread::JoinHandle<Vec<u8>>>| r.and_then(|r| r.join().ok()).unwrap_or_default();
    let (body, said) = (take(body), take(said));
    let status = status?;
    if full.load(Ordering::Acquire) {
        return Err(format!("the answer is larger than {} MB", MAX_BODY / 1024 / 1024));
    }
    let said = String::from_utf8_lossy(&said);
    if status.success() {
        // `write-out`: the status, and where a redirect that was not followed leads.
        let (code, to) = said.trim().split_once(' ').unwrap_or((said.trim(), ""));
        if code.starts_with('3') {
            let to: String = to.chars().take(200).collect();
            return Err(format!(
                "the address leads on to {to}: with `headers` set the node does not follow, so that no key goes to another server. Enter that address if you trust it"
            ));
        }
        return Ok(body);
    }
    let line = said.lines().find(|l| !l.trim().is_empty()).unwrap_or("curl failed without a word").trim();
    // `curl: (6) Could not resolve host: ...` without what only curl's authors need.
    let line = line.strip_prefix("curl: ").unwrap_or(line);
    let line = line.split_once(") ").filter(|(n, _)| n.starts_with('(')).map_or(line, |(_, rest)| rest);
    Err(line.to_string())
}

/// Reads `from` on a thread, `most` bytes at most; sets `full` when there was more.
fn reader(
    mut from: impl Read + Send + 'static,
    most: usize,
    full: Arc<AtomicBool>,
) -> Option<std::thread::JoinHandle<Vec<u8>>> {
    let read = move || {
        let mut all = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match from.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let room = most.saturating_sub(all.len());
                    all.extend_from_slice(buf.get(..n.min(room)).unwrap_or_default());
                    if n > room {
                        full.store(true, Ordering::Release);
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        all
    };
    std::thread::Builder::new().name("web answer".into()).spawn(read).ok()
}

type Made = (Table, Option<String>);

/// An answer as a table, and what was left out.
pub fn table_of(body: &[u8], url: &str, shape: &Shape) -> Result<Made, String> {
    let text = String::from_utf8_lossy(body);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let format = match shape.kind {
        Kind::Json => return json_table(text, shape),
        Kind::Text(f) => f,
        Kind::Auto if text.trim_start().starts_with(['{', '[']) => return json_table(text, shape),
        Kind::Auto => {
            let path = url.split(['?', '#']).next().unwrap_or_default();
            Format::from_extension(path.rsplit_once('.').map_or("", |(_, e)| e))
        }
    };
    // Counted first: millions of empty rows would take far more memory than the answer.
    let ends = |c: u8| match format {
        Format::Lines => c == b'\n',
        Format::Tsv => matches!(c, b'\n' | b'\t'),
        Format::Csv => matches!(c, b'\n' | b','),
    };
    if text.bytes().filter(|c| ends(*c)).count() > MAX_CELLS {
        return Err(format!("the answer has more than {MAX_CELLS} cells"));
    }
    Table::parse(text, format).map(|t| (t, None)).map_err(|e| e.to_string())
}

/// The value at `path`, or which key is missing and what is there instead.
fn at_path<'a>(root: &'a Value, path: &str) -> Result<&'a Value, String> {
    let mut v = root;
    for key in path.split('.').map(str::trim).filter(|k| !k.is_empty()) {
        let next = match v {
            Value::Object(o) => o.get(key),
            Value::Array(a) => key.parse::<usize>().ok().and_then(|i| a.get(i)),
            _ => None,
        };
        v = next.ok_or_else(|| {
            let there = match v {
                Value::Object(o) => {
                    let short = |k: &String| k.chars().take(40).collect::<String>();
                    let names: Vec<String> = o.keys().take(12).map(short).collect();
                    format!("there are: {}", names.join(", "))
                }
                Value::Array(a) => format!("there is a list of {}", a.len()),
                _ => "there is a single value".to_string(),
            };
            format!("the answer has no `{key}` (`path`); {there}")
        })?;
    }
    Ok(v)
}

fn json_table(text: &str, shape: &Shape) -> Result<Made, String> {
    let root: Value = serde_json::from_str(text).map_err(|e| format!("the answer is no JSON: {e}"))?;
    let found = at_path(&root, &shape.path)?;
    let single = std::slice::from_ref(found);
    let items = found.as_array().map_or(single, Vec::as_slice);
    let mut notes = Vec::new();
    if items.len() > MAX_WEB_ROWS {
        notes.push(format!("{} rows: the first {MAX_WEB_ROWS} are kept", items.len()));
    }
    let items = items.get(..MAX_WEB_ROWS).unwrap_or(items);
    let mut rows;
    if shape.columns.is_empty() {
        let mut names: Vec<String> = Vec::new();
        let mut places = std::collections::HashMap::new();
        let mut left_out = false;
        rows = vec![Vec::new()];
        for item in items {
            let mut row = Vec::new();
            flatten(item, &mut String::new(), 0, &mut |name, cell| {
                if name.len() > MAX_NAME {
                    left_out = true;
                    return;
                }
                let place = match places.get(name) {
                    Some(p) => *p,
                    None if names.len() < MAX_COLUMNS => {
                        names.push(name.to_string());
                        places.insert(name.to_string(), names.len() - 1);
                        names.len() - 1
                    }
                    None => {
                        left_out = true;
                        return;
                    }
                };
                if row.len() <= place {
                    row.resize(place + 1, String::new());
                }
                if let Some(c) = row.get_mut(place) {
                    *c = cell;
                }
            });
            rows.push(row);
        }
        if left_out {
            notes.push(format!(
                "more than {MAX_COLUMNS} columns, or a name of more than {MAX_NAME} letters: name the ones you need in `columns`"
            ));
        }
        let wide = names.len();
        fit(&mut rows, wide, &mut notes);
        rows.iter_mut().for_each(|r| r.resize(wide, String::new()));
        if let Some(first) = rows.first_mut() {
            *first = names;
        }
    } else {
        let columns = shape.columns.get(..MAX_COLUMNS).unwrap_or(&shape.columns);
        rows = Vec::with_capacity(items.len() + 1);
        rows.push(columns.to_vec());
        let mut found = vec![false; columns.len()];
        for item in items {
            let cells = columns.iter().zip(&mut found).map(|(c, found)| {
                let v = at_path(item, c).ok();
                *found |= v.is_some();
                v.map(cell).unwrap_or_default()
            });
            rows.push(cells.collect());
        }
        let missing: Vec<&str> =
            columns.iter().zip(&found).filter(|(_, f)| !**f).map(|(c, _)| c.as_str()).collect();
        if !missing.is_empty() && !items.is_empty() {
            notes.push(format!("no row has `{}` (`columns`)", missing.join("`, `")));
        }
        fit(&mut rows, columns.len(), &mut notes);
    }
    let table = Table::new(rows).map_err(|e| e.to_string())?;
    Ok((table, (!notes.is_empty()).then(|| notes.join("; "))))
}

/// Leaves out the last rows when all of them, `wide` cells each, are more than a table holds.
fn fit(rows: &mut Vec<Vec<String>>, wide: usize, notes: &mut Vec<String>) {
    let room = MAX_CELLS / wide.max(1);
    if rows.len() > room {
        notes.push(format!("{} rows of {wide} cells: the first {} are kept", rows.len() - 1, room - 1));
        rows.truncate(room);
    }
}

/// Hands every value inside `v` to `take`, with the keys that lead to it joined by dots. A
/// value on its own is called `value`.
fn flatten(v: &Value, name: &mut String, depth: usize, take: &mut dyn FnMut(&str, String)) {
    let mut inner = |key: &str, v: &Value| {
        let len = name.len();
        if len > 0 {
            name.push('.');
        }
        // A name too long to keep grows no further: it would be copied for every value below it.
        if name.len() <= MAX_NAME {
            name.push_str(key);
        }
        if name.len() > MAX_NAME {
            take(name, String::new());
        } else {
            flatten(v, name, depth + 1, take);
        }
        name.truncate(len);
    };
    match v {
        Value::Object(o) if depth < MAX_DEPTH => o.iter().for_each(|(k, v)| inner(k, v)),
        Value::Array(a) if depth < MAX_DEPTH => {
            a.iter().take(MAX_COLUMNS + 1).enumerate().for_each(|(i, v)| inner(&i.to_string(), v));
        }
        _ => take(if name.is_empty() { "value" } else { name }, cell(v)),
    }
}

/// A value as a cell: text as it is, true and false as 1 and 0, so that channels can be made of
/// them, and what holds more values as JSON.
fn cell(v: &Value) -> String {
    let mut text = match v {
        Value::Null => String::new(),
        Value::Bool(b) => u8::from(*b).to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    if text.len() > MAX_TEXT {
        let end = (0..=MAX_TEXT).rev().find(|i| text.is_char_boundary(*i)).unwrap_or(0);
        text.truncate(end);
    }
    text
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;

    use penumbra_core::scratch::eventually;

    use super::*;

    fn rows(text: &str, path: &str, columns: &[&str]) -> Result<Vec<Vec<String>>, String> {
        let columns = columns.iter().map(ToString::to_string).collect();
        let shape = Shape { kind: Kind::Auto, path: path.into(), columns };
        table_of(text.as_bytes(), "http://x/", &shape).map(|(t, _)| t.rows().to_vec())
    }

    const TRAINS: &str = r#"{"stop": "Hbf", "departures": [
        {"min": 3, "late": true, "line": {"name": "U1"}},
        {"min": 7.5, "line": {"name": "S2", "to": "Süd"}, "via": ["a", null]}]}"#;

    #[test]
    fn json_becomes_a_row_per_item_under_the_names() {
        let all = rows(TRAINS, "departures", &[]).unwrap();
        assert_eq!(all[0], ["late", "line.name", "min", "line.to", "via.0", "via.1"]);
        assert_eq!(all[1], ["1", "U1", "3", "", "", ""]);
        assert_eq!(all[2], ["", "S2", "7.5", "Süd", "a", ""]);
        let some = rows(TRAINS, "departures", &["line.name", "min"]).unwrap();
        assert_eq!(some, [["line.name", "min"], ["U1", "3"], ["S2", "7.5"]]);
        // One item, a plain list, an empty one.
        assert_eq!(rows(TRAINS, "departures.1.line", &[]).unwrap(), [["name", "to"], ["S2", "Süd"]]);
        assert_eq!(rows("[1, \"b\"]", "", &[]).unwrap(), [["value"], ["1"], ["b"]]);
        assert_eq!(rows("[]", "", &["a"]).unwrap(), [["a"]]);
    }

    #[test]
    fn a_wrong_path_or_answer_says_what_is_there() {
        let e = rows(TRAINS, "departure", &[]).unwrap_err();
        assert!(e.contains("no `departure`") && e.contains("departures, stop"), "{e}");
        assert!(rows("{\"a\": ", "", &[]).unwrap_err().contains("no JSON"));
        let shape = Shape {
            columns: vec!["min".into(), "minn".into()],
            path: "departures".into(),
            ..Default::default()
        };
        let (_, note) = table_of(TRAINS.as_bytes(), "", &shape).unwrap();
        assert!(note.unwrap().contains("`minn`"));
    }

    #[test]
    fn hostile_json_stays_within_the_limits() {
        assert!(rows(&"[".repeat(100_000), "", &[]).is_err(), "nested too deep");
        let wide: Vec<String> = (0..1000).map(|i| format!("\"k{i}\": {i}")).collect();
        let t = rows(&format!("{{{}}}", wide.join(",")), "", &[]).unwrap();
        assert_eq!(t[0].len(), MAX_COLUMNS);
        let long = format!("[{}0]", "0,".repeat(MAX_WEB_ROWS * 2));
        assert_eq!(rows(&long, "", &[]).unwrap().len(), MAX_WEB_ROWS + 1);
        // A long key above many values is not copied for each of them.
        let key = "k".repeat(1 << 20);
        let t = rows(&format!("{{\"a\": 1, \"{key}\": [{}0]}}", "0,".repeat(200)), "", &[]).unwrap();
        assert_eq!(t, [["a"], ["1"]]);
        // Every row and every column there may be is one row too many for a table.
        let row = format!("[{}0]", "0,".repeat(MAX_COLUMNS - 1));
        let t = rows(&format!("[{}{row}]", format!("{row},").repeat(MAX_WEB_ROWS)), "", &[]).unwrap();
        assert_eq!(t.len(), MAX_CELLS / MAX_COLUMNS);
        assert!(rows(&"\n".repeat(MAX_BODY), "", &[]).unwrap_err().contains("cells"));
        let text = format!("[\"{}\"]", "ü".repeat(MAX_TEXT));
        assert!(rows(&text, "", &[]).unwrap()[1][0].len() <= MAX_TEXT);
    }

    #[test]
    fn text_is_split_by_the_url_or_as_asked() {
        let t = |url, kind| {
            let shape = Shape { kind, ..Default::default() };
            table_of(b"\xef\xbb\xbfa,b\nc", url, &shape).unwrap().0.rows().to_vec()
        };
        assert_eq!(t("https://x.org/t.csv?key=1", Kind::Auto), [vec!["a", "b"], vec!["c"]]);
        assert_eq!(t("https://x.org/t", Kind::Auto), [["a,b"], ["c"]]);
        assert_eq!(t("https://x.org/t", Kind::Text(Format::Csv)), [vec!["a", "b"], vec!["c"]]);
    }

    #[test]
    fn only_web_addresses_and_whole_headers_reach_curl() {
        let ask = |url: &str, header: &str| {
            let headers = if header.is_empty() { Vec::new() } else { vec![header.to_string()] };
            check(&Request {
                url: url.into(),
                headers,
                every: Duration::ZERO,
                timeout: Duration::from_secs(1),
            })
        };
        assert!(ask("https://x.org/a?b=[1]\"", "X-Key: a \"b\"").is_ok());
        for url in ["", "file:///etc/passwd", "x.org", "http://x.org/\nurl = y", "-o"] {
            assert!(ask(url, "").is_err(), "{url}");
        }
        for header in ["@secret.txt", "no colon", "A: b\noutput = c", ": x"] {
            let e = ask("http://x.org", header).unwrap_err();
            assert!(!e.contains("secret"), "{e}");
        }
        let c = config(&Request {
            url: "http://x.org/\"\\".into(),
            headers: Vec::new(),
            every: Duration::ZERO,
            timeout: Duration::from_secs(1),
        });
        assert!(c.contains(r#"url = "http://x.org/\"\\""#), "{c}");
    }

    /// A web server for tests: `answer` gives the whole reply to the request's text, and what it
    /// counts is how many came.
    fn serve(answer: impl Fn(usize, &str) -> String + Send + 'static) -> (String, Arc<AtomicUsize>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", server.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let n = count.clone();
        std::thread::spawn(move || {
            for conn in server.incoming() {
                let Ok(mut conn) = conn else { return };
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && conn.read(&mut b).is_ok_and(|n| n > 0) {
                    head.push(b[0]);
                }
                let i = n.fetch_add(1, Ordering::SeqCst) + 1;
                conn.write_all(answer(i, &String::from_utf8_lossy(&head)).as_bytes()).ok();
            }
        });
        (url, count)
    }

    fn ok(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    fn request(url: &str, every: f64) -> Request {
        Request {
            url: url.into(),
            headers: vec!["X-Key: a \"b\" \\c".into()],
            every: Duration::from_secs_f64(every),
            timeout: Duration::from_secs(20),
        }
    }

    fn cell_of(f: &Fetcher) -> String {
        f.latest().table.map(|t| t.cell(1, 0).to_string()).unwrap_or_default()
    }

    #[test]
    fn asks_again_and_holds_the_last_answer_over_a_fault() {
        let (url, _) = serve(|i, head| {
            assert!(head.contains("X-Key: a \"b\" \\c\r\n"), "{head}");
            if i == 3 {
                "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
            } else {
                ok(&format!("[{i}]"))
            }
        });
        let woken = Arc::new(AtomicUsize::new(0));
        let w = woken.clone();
        let wake = move || {
            w.fetch_add(1, Ordering::SeqCst);
        };
        let f = Fetcher::new(request(&url, 0.3), Shape::default(), wake).unwrap();
        eventually("the first answer", || cell_of(&f) == "1");
        eventually("the fault", || f.latest().error.is_some_and(|e| e.contains("503")));
        assert_eq!(cell_of(&f), "2", "held");
        eventually("the next answer", || cell_of(&f) == "4" && f.latest().error.is_none());
        assert!(woken.load(Ordering::SeqCst) >= 4);
    }

    #[test]
    fn once_is_once_until_refreshed_and_another_shape_asks_nobody() {
        let (url, count) = serve(|i, _| ok(&format!("{{\"a\": [{i}], \"b\": [\"x\"]}}")));
        let shape = |path: &str| Shape { path: path.into(), ..Default::default() };
        let f = Fetcher::new(request(&url, 0.0), shape("a"), || {}).unwrap();
        eventually("the answer", || cell_of(&f) == "1");
        f.configure(&request(&url, 0.0), &shape("b"));
        eventually("the other column", || cell_of(&f) == "x");
        assert_eq!(count.load(Ordering::SeqCst), 1);
        f.configure(&request(&url, 0.0), &shape("nothing"));
        eventually("the error", || f.latest().error.is_some_and(|e| e.contains("nothing")));
        f.configure(&request(&url, 0.0), &shape("a"));
        f.refresh();
        eventually("a new answer", || cell_of(&f) == "2");
        // Another address lets go of the old answer.
        let (other, _) = serve(|_, _| ok("[\"other\"]"));
        f.configure(&request(&other, 0.0), &shape(""));
        assert!(f.latest().table.is_none());
        eventually("the other server", || cell_of(&f) == "other");
    }

    /// Another shape and a refresh at once, and nobody answers: the answer held is read in the
    /// new shape all the same.
    #[test]
    fn another_shape_holds_when_the_refresh_beside_it_fails() {
        let (url, _) = serve(|i, _| {
            if i == 1 {
                ok("{\"a\": [1], \"b\": [\"x\"]}")
            } else {
                "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
            }
        });
        let shape = |path: &str| Shape { path: path.into(), ..Default::default() };
        let f = Fetcher::new(request(&url, 0.0), shape("a"), || {}).unwrap();
        eventually("the answer", || cell_of(&f) == "1");
        f.configure(&request(&url, 0.0), &shape("b"));
        f.refresh();
        eventually("the fault", || f.latest().error.is_some_and(|e| e.contains("503")));
        eventually("the other column", || cell_of(&f) == "x");
    }

    #[test]
    fn another_shape_does_not_end_a_fault_and_an_unreadable_answer_is_asked_for_again() {
        let (url, count) = serve(|i, _| match i {
            1 => ok("{\"a\": [1], \"b\": [\"x\"]}"),
            2 => "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            3 => ok("{\"a\": "),
            _ => ok("{\"b\": [\"back\"]}"),
        });
        let shape = |path: &str| Shape { path: path.into(), ..Default::default() };
        let fault = |f: &Fetcher, what: &str| f.latest().error.is_some_and(|e| e.contains(what));
        let f = Fetcher::new(request(&url, 0.0), shape("a"), || {}).unwrap();
        eventually("the answer", || cell_of(&f) == "1");
        f.refresh();
        eventually("the fault", || fault(&f, "503"));
        f.configure(&request(&url, 0.0), &shape("b"));
        eventually("the other column", || cell_of(&f) == "x");
        assert!(fault(&f, "503"), "{:?}", f.latest());
        f.refresh();
        eventually("the broken answer", || fault(&f, "no JSON"));
        assert_eq!((cell_of(&f).as_str(), count.load(Ordering::SeqCst)), ("x", 3));
        // Asked once, and still due again by itself.
        let every = Duration::from_millis(300);
        f.configure(&Request { every, ..request(&url, 0.0) }, &shape("b"));
        eventually("the next answer", || cell_of(&f) == "back" && f.latest().error.is_none());
        let once = request(&url, 0.0);
        let now = Instant::now();
        assert_eq!(due(&once, Some((now, false))), Some(now + RETRY));
        assert_eq!(due(&once, Some((now, true))), None);
    }

    #[test]
    fn a_key_follows_no_redirect() {
        let (other, asked) = serve(|_, _| ok("[1]"));
        let to = other.clone();
        let (url, _) = serve(move |_, _| {
            format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        });
        let e = fetch(&request(&url, 0.0), &|| false).unwrap_err();
        assert!(e.contains(&other) && !e.contains("X-Key"), "{e}");
        assert_eq!(asked.load(Ordering::SeqCst), 0);
        let open = Request { headers: Vec::new(), ..request(&url, 0.0) };
        assert_eq!(fetch(&open, &|| false).unwrap(), b"[1]");
    }

    #[test]
    fn an_answer_without_end_and_a_server_that_is_silent_are_errors() {
        let (url, _) = serve(|_, _| format!("HTTP/1.1 200 OK\r\n\r\n{}", "x".repeat(MAX_BODY + 100_000)));
        let e = fetch(&request(&url, 0.0), &|| false).unwrap_err();
        assert!(e.contains("larger than 8 MB"), "{e}");
        // Takes the connection and never answers.
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", silent.local_addr().unwrap());
        let short = Request { timeout: Duration::from_millis(500), ..request(&url, 0.0) };
        let e = fetch(&short, &|| false).unwrap_err();
        assert!(e.contains("timed out") || e.contains("no answer"), "{e}");
        // One that is dropped meanwhile does not wait for it.
        let started = Instant::now();
        assert!(fetch(&request(&url, 0.0), &|| started.elapsed() > Duration::from_millis(200)).is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_redirect_leads_to_no_file() {
        let (url, _) = serve(|_, _| {
            "HTTP/1.1 302 Found\r\nLocation: file:///C:/Windows/win.ini\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
        });
        let open = Request { headers: Vec::new(), ..request(&url, 0.0) };
        assert!(fetch(&open, &|| false).is_err());
    }
}
