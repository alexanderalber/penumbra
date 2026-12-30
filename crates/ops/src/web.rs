//! `table.web`: a URL asked again and again, its answer as a table. The requests run on a thread
//! of `penumbra-net`'s [`web`](penumbra_net::web), which wakes the node when an answer is there;
//! a cook only takes over what lies ready.

use std::time::Duration;

use penumbra_core::table::Format;
use penumbra_core::{Channel, Chans, Error, Name, ParamSpec, Unit, Value};
use penumbra_graph::{
    CookContext, CookError, Cooked, Data, DataKind, FnNodeType, NodeDef, NodeDesc, NodeTypes, Operator,
};
use penumbra_net::web::{Fetcher, Kind, Request, Shape, check};

pub const WEB: &str = "table.web";

pub fn register(types: &mut NodeTypes) -> Result<(), Error> {
    let desc = NodeDesc::new(
        WEB,
        "Loads JSON, CSV or text from a URL into a table. Set `every` to refresh at intervals or to 0 for a single request. If a request fails, the last good table stays available.",
    )
    .param(ParamSpec::text("url", "").doc(
        "The address, starting with https:// or http://. A key in it is saved in the project as it is typed here",
    ))
    .param(
        ParamSpec::float("every", 60.0)
            .clamp(0.0, 86400.0)
            .range(0.0, 600.0)
            .unit(Unit::Seconds)
            .special(0.0, "once")
            .doc("Seconds from one answer to the next request, at least 1. 0 asks once. After a fault, or an answer it cannot read, it asks again within 30 seconds"),
    )
    .param(ParamSpec::float("trigger", 0.0).range(0.0, 1.0).doc(
        "Each time it rises past 0.5 the node asks at once: bind a button",
    ))
    .param(
        ParamSpec::choice("format", &["auto", "json", "csv", "tsv", "lines"])
            .doc("What the answer is")
            .choice_doc("auto", "JSON when it starts with { or [, else by the ending of the address: csv, tsv, else lines")
            .choice_doc("json", "JSON: a row per item of the list at `path`, under a row of names")
            .choice_doc("csv", "cells split at commas; \"a, b\" in quotes is one cell, \"\" a quote")
            .choice_doc("tsv", "cells split at tabs")
            .choice_doc("lines", "one cell per line"),
    )
    .param(ParamSpec::text("path", "").doc(
        "Where in the JSON the rows are: keys joined by dots, and numbers from 0 for places in a list, such as `data.departures`. Empty: the whole answer",
    ))
    .param(ParamSpec::text("columns", "").doc(
        "The columns to take from the JSON, in this order, separated by spaces, or by commas where a name holds a space: `line.name min`. A dot leads into a value. Empty: every value that is there",
    ))
    .param(
        ParamSpec::text("headers", "")
            .multiline()
            .more()
            .doc("Sent along with the request, one `Name: value` per line. A key in it is saved in the project as it is typed here. With headers the node follows no redirect to another address"),
    )
    .param(
        ParamSpec::float("timeout", 15.0)
            .clamp(1.0, 120.0)
            .range(1.0, 60.0)
            .unit(Unit::Seconds)
            .more()
            .doc("How long one request may take. The show does not wait for it"),
    )
    .output("out", DataKind::Table)
    .output("state", DataKind::Chan)
    .describe_output("out", "The last answer that could be read. It stays while the web cannot be reached")
    .describe_output("state", "ok: 1 while the last request worked, else 0. rows: how many rows `out` has");
    types.register(FnNodeType::new(desc, || Box::new(Web::default()) as Box<dyn Operator>).inactive(inactive))
}

fn inactive(node: &NodeDef, desc: &NodeDesc, name: &str) -> Option<&'static str> {
    let format = node.param(desc, "format").and_then(Value::as_str).unwrap_or("auto");
    match name {
        "path" | "columns" if !matches!(format, "auto" | "json") => Some("Only JSON has a path and names"),
        _ => None,
    }
}

fn seconds(s: f64) -> Duration {
    Duration::try_from_secs_f64(s).unwrap_or_default()
}

fn request_of(cx: &CookContext<'_>) -> Result<Request, CookError> {
    let every = cx.float("every")?;
    let request = Request {
        url: cx.text("url")?.trim().to_string(),
        headers: cx
            .text("headers")?
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
        every: if every > 0.0 { seconds(every.max(1.0)) } else { Duration::ZERO },
        timeout: seconds(cx.float("timeout")?.max(1.0)),
    };
    check(&request).map_err(CookError::failed)?;
    Ok(request)
}

fn shape_of(cx: &CookContext<'_>) -> Result<Shape, CookError> {
    let kind = match cx.text("format")? {
        "json" => Kind::Json,
        "auto" => Kind::Auto,
        name => Kind::Text(
            Format::from_name(name).ok_or_else(|| CookError::failed(format!("unknown format `{name}`")))?,
        ),
    };
    let columns = cx.text("columns")?;
    let names: Vec<&str> = if columns.contains(',') {
        columns.split(',').collect()
    } else {
        columns.split_whitespace().collect()
    };
    Ok(Shape {
        kind,
        path: cx.text("path")?.trim().to_string(),
        columns: names.iter().map(|c| c.trim()).filter(|c| !c.is_empty()).map(str::to_string).collect(),
    })
}

#[derive(Default)]
struct Web {
    fetcher: Option<Fetcher>,
    /// `trigger` was past 0.5 at the last cook.
    high: bool,
    /// The version of the answer that went out last.
    seen: Option<u64>,
}

impl Operator for Web {
    fn cook(&mut self, cx: &CookContext<'_>) -> Result<Cooked, CookError> {
        let high = cx.float("trigger")? > 0.5;
        let rose = !std::mem::replace(&mut self.high, high) && high;
        let request = match request_of(cx) {
            Ok(r) => r,
            Err(e) => {
                self.fetcher = None;
                self.seen = None;
                return Err(e);
            }
        };
        let shape = shape_of(cx)?;
        let fetcher = match &self.fetcher {
            Some(f) => {
                f.configure(&request, &shape);
                if rose {
                    f.refresh();
                }
                f
            }
            None => {
                let waker = cx.waker();
                let f = Fetcher::new(request, shape, move || waker.wake()).map_err(CookError::failed)?;
                self.fetcher.insert(f)
            }
        };
        let latest = fetcher.latest();
        let Some(table) = latest.table else {
            self.seen = None;
            return Err(latest.error.map_or(CookError::Pending, CookError::failed));
        };
        let ok = latest.error.is_none();
        let notes: Vec<String> = latest
            .error
            .map(|e| format!("{e}; holding the last answer"))
            .into_iter()
            .chain(latest.note)
            .collect();
        if !notes.is_empty() {
            cx.warn(notes.join("; "));
        }
        if self.seen.replace(latest.version) == Some(latest.version) {
            return Ok(Cooked::Unchanged);
        }
        let rows = u32::try_from(table.num_rows()).unwrap_or(u32::MAX);
        let channel = |name: &str, v: f64| Name::new(name).map(|name| Channel { name, samples: vec![v] });
        let state = Chans::new(
            cx.rate().as_f64(),
            vec![channel("ok", f64::from(u8::from(ok)))?, channel("rows", f64::from(rows))?],
        )?;
        Ok(Cooked::Outputs(vec![Data::shared(DataKind::Table, table), Data::new(DataKind::Chan, state)]))
    }
}
