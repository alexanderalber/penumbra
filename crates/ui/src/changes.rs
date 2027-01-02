//! The change log: the history entries with who made them (you, an agent, the project file, OSC),
//! what they touched and when. Hovering an entry outlines its nodes in the editor, clicking
//! selects them. Undo stays linear.

use std::collections::{BTreeSet, HashMap};
use std::time::{Instant, SystemTime};

use egui::{RichText, Ui};
use penumbra_core::NodeId;
use penumbra_graph::{Agent, Document, Source};

use crate::icons::{self, Icon};
use crate::{Action, automation, theme};

/// Entries shown; older ones stay undoable, just not listed.
const SHOWN: usize = 200;
/// Size of the source/agent icon at the start of each change-log row.
const ROW_ICON_SIZE: f32 = 16.0;

#[derive(Clone)]
struct Row {
    index: usize,
    source: Source,
    label: String,
    touched: BTreeSet<NodeId>,
    at: SystemTime,
    applied: bool,
}

#[derive(Default)]
pub struct Changes {
    rows: Vec<Row>,
    /// (entries, applied, time of the newest entry): the rows are rebuilt when it changes.
    signature: Option<(usize, usize, Option<SystemTime>)>,
    /// Nodes of the entry under the pointer.
    pub hovered: BTreeSet<NodeId>,
}

pub fn agent_icon(agent: Agent) -> Icon {
    match agent {
        Agent::Claude => Icon::Claude,
        Agent::Codex => Icon::Codex,
        Agent::Antigravity => Icon::Antigravity,
        Agent::OpenCode => Icon::OpenCode,
        Agent::Generic => Icon::Agent,
    }
}

pub fn source_icon(source: Source) -> Icon {
    match source {
        Source::Ui => Icon::User,
        Source::ControlChannel(agent) => agent_icon(agent),
        Source::ProjectFile => Icon::File,
        Source::Osc => Icon::Osc,
    }
}

pub fn source_name(source: Source) -> &'static str {
    match source {
        Source::Ui => "you",
        Source::ControlChannel(agent) => agent.label(),
        Source::ProjectFile => "file",
        Source::Osc => "OSC",
    }
}

fn source_color(source: Source) -> egui::Color32 {
    match source {
        Source::Ui => theme::TEXT_WEAK,
        Source::ControlChannel(_) => theme::CLAUDE,
        Source::ProjectFile => theme::FILE,
        Source::Osc => theme::TEXT,
    }
}

impl Changes {
    /// Re-reads the history if it changed.
    pub fn refresh(&mut self, doc: &Document) {
        let signature =
            doc.with_history(|h| (h.entries().len(), h.applied(), h.entries().last().map(|e| e.at)));
        if self.signature == Some(signature) {
            return;
        }
        self.signature = Some(signature);
        self.rows = doc.with_history(|h| {
            let applied = h.applied();
            h.entries()
                .iter()
                .enumerate()
                .rev()
                .take(SHOWN)
                .map(|(index, e)| Row {
                    index,
                    source: e.source,
                    label: e.label.clone(),
                    touched: e.touched.clone(),
                    at: e.at,
                    applied: index < applied,
                })
                .collect()
        });
    }

    /// Nodes touched by applied edits from Claude or the file in the last few seconds, with
    /// when, for the editor's fading outline.
    pub fn recent(&self, now: Instant) -> HashMap<NodeId, Instant> {
        let wall = SystemTime::now();
        let mut out = HashMap::new();
        for row in self.rows.iter().filter(|r| r.applied && r.source != Source::Ui) {
            let age = wall.duration_since(row.at).unwrap_or_default();
            if age.as_secs_f32() > theme::RECENT_SECONDS {
                break;
            }
            let at = now.checked_sub(age).unwrap_or(now);
            for id in &row.touched {
                out.entry(*id).or_insert(at);
            }
        }
        out
    }

    /// The entries, newest first.
    pub fn show(&mut self, ui: &mut Ui, auto: &mut automation::Registry, actions: &mut Vec<Action>) {
        self.hovered.clear();
        ui.add_space(4.0);
        let wall = SystemTime::now();
        theme::well_frame().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                if self.rows.is_empty() {
                    let room = ui.available_rect_before_wrap();
                    ui.painter().text(
                        room.center(),
                        egui::Align2::CENTER_CENTER,
                        "No changes yet",
                        egui::FontId::proportional(12.5),
                        theme::TEXT_WEAK,
                    );
                    ui.allocate_space(room.size());
                }
                for row in &self.rows {
                    let age = wall.duration_since(row.at).unwrap_or_default().as_secs();
                    let label = if row.label.is_empty() { "edit" } else { row.label.as_str() };
                    let nodes = match row.touched.len() {
                        1 => "1 node".to_string(),
                        n => format!("{n} nodes"),
                    };
                    let mut text = RichText::new(format!("{label}  \u{b7} {nodes} \u{b7} {}", ago(age)));
                    let color = source_color(row.source);
                    let icon_color = if row.applied { color } else { color.gamma_multiply(0.5) };
                    let mut who = RichText::new(source_name(row.source)).color(icon_color);
                    if row.applied {
                        who = who.strong();
                    } else {
                        text = text.color(theme::TEXT_WEAK).strikethrough();
                    }
                    let row_resp = ui.horizontal(|ui| {
                        let (icon_rect, icon_r) =
                            ui.allocate_exact_size(egui::Vec2::splat(ROW_ICON_SIZE), egui::Sense::click());
                        if ui.is_rect_visible(icon_rect) {
                            icons::paint(ui.painter(), icon_rect, source_icon(row.source), icon_color);
                        }
                        let who_r = ui.add(egui::Label::new(who).sense(egui::Sense::click()));
                        let text_r = ui.add(egui::Label::new(text).truncate().sense(egui::Sense::click()));
                        icon_r.union(who_r).union(text_r)
                    });
                    let r = row_resp.inner;
                    auto.add(format!("history.{}", row.index), r.rect, label);
                    if r.hovered() {
                        self.hovered.clone_from(&row.touched);
                    }
                    if r.clicked() {
                        actions.push(Action::SelectNodes(row.touched.clone()));
                    }
                }
            });
        });
    }
}

/// Undo and Redo, right-aligned in the Changes header (usable while the list is collapsed).
pub fn buttons(
    ui: &mut Ui,
    can_undo: bool,
    can_redo: bool,
    auto: &mut automation::Registry,
    actions: &mut Vec<Action>,
) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let r = ui.add_enabled_ui(can_redo, |ui| icons::button(ui, Icon::Redo, "Redo")).inner;
        auto.add("button.redo", r.rect, "Redo");
        if r.on_hover_text("Ctrl+Shift+Z").clicked() {
            actions.push(Action::Redo);
        }
        let r = ui.add_enabled_ui(can_undo, |ui| icons::button(ui, Icon::Undo, "Undo")).inner;
        auto.add("button.undo", r.rect, "Undo");
        if r.on_hover_text("Ctrl+Z").clicked() {
            actions.push(Action::Undo);
        }
    });
}

/// Minutes at the finest: a seconds count would tick every second.
fn ago(seconds: u64) -> String {
    match seconds {
        0..=9 => "now".into(),
        10..=59 => "<1 min ago".into(),
        60..=3599 => format!("{} min ago", seconds / 60),
        _ => format!("{} h ago", seconds / 3600),
    }
}
