//! Everything around the picture: the tools and the grid in the strip, what is wrong or where the
//! selected surface is in the row, and the selected surface itself in the block.

use egui::{TextEdit, Ui};
use penumbra_core::Name;
use penumbra_gpu::Tex;
use penumbra_ops::surfaces::{self, Kind, MAX_INPUTS, Surface};

use super::{Do, Handle, Scene, SurfaceEditor, SurfaceInputs, Tool};
use crate::frame::{self, Act, Block, Line, Number, Places};
use crate::icons::Icon;
use crate::params::Typed;
use crate::{Action, automation, theme};

/// Longest name the row shows in full; the numbers behind it matter more there.
const NAME_IN_ROW: usize = 16;

fn short(name: &str) -> String {
    if name.chars().count() <= NAME_IN_ROW {
        return name.to_string();
    }
    name.chars().take(NAME_IN_ROW - 1).chain(['…']).collect()
}

/// A text field of the block; the text to take over when it was left with something typed into it
/// that `check` accepts. Only then `check` decides: while typing it just colours the text.
fn text_field(
    ui: &mut Ui,
    (id, hint, tip): (&str, &str, &str),
    typed: &mut Typed,
    current: &str,
    check: impl Fn(&str) -> Result<(), String>,
    auto: &mut automation::Registry,
) -> Option<Result<String, String>> {
    let wrong = (typed.text != current).then(|| check(typed.text.trim()).err()).flatten();
    let width = ui.available_width();
    let mut edit = TextEdit::singleline(&mut typed.text).desired_width(width).hint_text(hint);
    if wrong.is_some() {
        edit = edit.text_color(theme::ERROR);
    }
    let r = ui.add(edit);
    auto.add(format!("viewer.{id}"), r.rect, id);
    let done = typed.settle(&r, current);
    r.on_hover_text(wrong.as_deref().unwrap_or(tip));
    done.map(|text| {
        let text = text.trim().to_string();
        check(&text).map(|()| text)
    })
}

impl SurfaceEditor {
    /// Everything around the picture. After [`SurfaceEditor::canvas`], so it speaks of what was
    /// selected there in this frame.
    pub fn controls(
        &mut self,
        ui: &mut Ui,
        places: &Places,
        input: &SurfaceInputs<'_>,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let scene = self.scene.clone();
        let scene = scene.as_ref();
        let editable = input.can_edit && scene.error.is_none();
        let mut chosen = self.tools(ui, places, input, scene, auto);
        let line = self.line(input, scene);
        let view = if self.part { &mut self.part_view } else { &mut self.view };
        view.row(ui, places.row, Some(&line), auto);

        let block = Block::new(ui, places.block, if self.whole { "Group" } else { "Surface" });
        let (beside, acts) = self.acts(input, scene);
        chosen = block.actions(ui, &acts, auto).or(chosen);
        // The front one first, as a list of layers reads.
        let n = scene.list.len();
        let names: Vec<String> = scene.list.iter().rev().map(listed).collect();
        let now = self.index().filter(|i| *i < n).map(|i| n - 1 - i);
        let picked = block.head(ui, |ui| {
            let tip = "All surfaces, the front one first. Also finds one that is hidden or that others \
                       cover: a drag that starts on it moves it then";
            let width = ui.available_width();
            frame::pick(ui, "pick", width, now, "none", &names, tip, auto)
        });
        if let Some(k) = picked {
            self.set_tool(Tool::Select);
            self.select(&scene.list, n.checked_sub(1 + k));
            self.from_list = true;
            self.chosen_at = ui.input(|i| i.pointer.latest_pos());
        }
        ui.scope(|ui| {
            if !editable {
                ui.disable();
            }
            chosen = self.fields(ui, &block, input, scene, &beside, auto, actions).or(chosen);
        });
        if let Some(what) = chosen {
            self.spot = None;
            self.run(what, input, scene, actions);
        }
    }

    fn tools(
        &self,
        ui: &mut Ui,
        places: &Places,
        input: &SurfaceInputs<'_>,
        scene: &Scene,
        auto: &mut automation::Registry,
    ) -> Option<Do> {
        let editable = input.can_edit && scene.error.is_none();
        let now = self.tool();
        let tool = |tool: Tool, id, icon, word, tip| {
            Act::new(Do::Tool(tool), id, icon, word, tip).on(now == tool && !self.part).enabled(editable)
        };
        let tools = [
            tool(
                Tool::Select,
                "tool.select",
                Icon::Select,
                "Select",
                "Select, move and reshape. The small square in the middle of an edge bends it, a \
                 double click on it straightens it again",
            )
            .enabled(editable && !scene.list.is_empty()),
            tool(
                Tool::Quad,
                "tool.quad",
                Icon::Quad,
                "Quad",
                "Quad: drag a box, then put its four corners on the object",
            ),
            tool(
                Tool::Path,
                "tool.path",
                Icon::Path,
                "Path",
                "Path: click the points of an outline. A double click, Enter or a click on the first \
                 point closes it, Backspace takes the last one back, Escape drops it",
            ),
        ];
        let tip = "Grid with its name on every surface, on the projector too";
        let grid = Act::new(Do::Grid, "grid", Icon::Grid, "Alignment grid", tip);
        frame::strip(ui, places.strip, &[&tools, &[grid.on(input.pattern()).enabled(input.can_edit)]], auto)
    }

    /// The row under the picture: what is wrong, where the selected thing is, or what to do. Its name
    /// stands in the block below; here a long one would push the numbers out of a narrow column.
    fn line(&self, input: &SurfaceInputs<'_>, scene: &Scene) -> Line {
        if let Some(e) = &scene.error {
            return Line::Error(e.clone());
        }
        let list = &scene.list;
        if self.tool() == Tool::Path {
            return Line::Hint(match self.drawing.len() {
                0 => "Click the points of the outline".into(),
                1 | 2 => "Click the next point; Escape drops the path".into(),
                _ => "Enter or the first point closes the path".into(),
            });
        }
        if list.is_empty() {
            let wired = (0..MAX_INPUTS).any(|i| input.source(i).is_some());
            return Line::Hint(
                if wired { "No surface yet" } else { "No surface yet, and no picture wired to in0" }.into(),
            );
        }
        if self.tool() == Tool::Quad {
            return Line::Hint("Drag a box".into());
        }
        let selected = self.index().and_then(|i| Some((list.get(i)?, scene.shown.get(i)?)));
        let Some((s, shown)) = selected else { return self.all_line(input, scene) };
        let name = short(&s.name);
        if self.part {
            let Some(source) = input.source_name(s.input) else {
                return Line::Warning(format!("Nothing is wired to in{}", s.input));
            };
            let size = self.input_picture(input, scene).map(Tex::size);
            let [x, y, w, h] = s.part;
            let Some((across, down)) = size.map(|(w, h)| (f64::from(w), f64::from(h))) else {
                return Line::Hint(format!("{source} has no picture yet"));
            };
            let (x, y, w, h) = (x * across, y * down, w * across, h * down);
            return Line::Coords(format!("x {x:.0} y {y:.0} w {w:.0} h {h:.0} px of {}", short(source)));
        }
        if shown.crossed {
            return Line::Error(format!("The corners of {name} cross: move one back"));
        }
        if !s.off && !input.pattern() && input.source(s.input).is_none() {
            return Line::Warning(format!("{name} stays dark: nothing is wired to in{}", s.input));
        }
        let (across, down) = (f64::from(scene.size.0), f64::from(scene.size.1));
        if self.whole {
            let n = self.which(list).len();
            return Line::Hint(format!("{n} surfaces move and change together"));
        }
        let point = self.handle.and_then(|h| {
            Some(match h {
                Handle::Point(k) => {
                    let corner = ["top left", "top right", "bottom right", "bottom left"].get(k);
                    let what = match corner.filter(|_| s.kind == Kind::Quad) {
                        Some(corner) => corner.to_string(),
                        None => format!("point {}", k + 1),
                    };
                    (what, s.points.get(k)?.at)
                }
                Handle::Middle(k) => ("edge".to_string(), s.edge_point(k, 0.5)?),
                Handle::Bend(k, j) => ("bend".to_string(), *s.controls(k)?.get(j + 1)?),
            })
        });
        if let Some((what, [x, y])) = point {
            return Line::Coords(format!("{what} x {:.0} y {:.0} px", x * across, y * down));
        }
        let [x, y, w, h] = shown.bounds;
        Line::Coords(format!(
            "{} x {:.0} y {:.0} w {:.0} h {:.0} px",
            s.kind.name(),
            x * across,
            y * down,
            w * across,
            h * down
        ))
    }

    /// The row with nothing selected: surfaces the projector does not show as drawn, else a hint.
    fn all_line(&self, input: &SurfaceInputs<'_>, scene: &Scene) -> Line {
        let visible = || scene.list.iter().zip(&scene.shown).filter(|(s, _)| !s.off);
        if let Some((s, _)) = visible().find(|(_, shown)| shown.crossed) {
            return Line::Error(format!("The corners of {} cross: move one back", short(&s.name)));
        }
        if !input.pattern() {
            let dark: Vec<&Surface> =
                visible().map(|(s, _)| s).filter(|s| input.source(s.input).is_none()).collect();
            match dark.as_slice() {
                [] => {}
                [s] => {
                    let name = short(&s.name);
                    return Line::Warning(format!("{name} stays dark: nothing is wired to in{}", s.input));
                }
                [first, ..] => {
                    let n = dark.len();
                    let input = first.input;
                    return Line::Warning(if dark.iter().all(|s| s.input == input) {
                        format!("{n} surfaces stay dark: nothing is wired to in{input}")
                    } else {
                        format!("{n} surfaces stay dark: their inputs are not wired")
                    });
                }
            }
        }
        Line::Hint("Click a surface, or draw one with a tool".into())
    }

    /// Name, picture, soft edge and group of the selected surface, or what to do without one.
    /// Returns the button clicked beside a field.
    #[allow(clippy::too_many_arguments)]
    fn fields(
        &mut self,
        ui: &mut Ui,
        block: &Block,
        input: &SurfaceInputs<'_>,
        scene: &Scene,
        beside: &[Act<'static, Do>; 2],
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) -> Option<Do> {
        let list = &scene.list;
        // A name or group typed for the surface selected before, left by selecting another.
        let selected = self.index().and_then(|i| list.get(i));
        let key = selected.map(|s| s.name.clone());
        for (held, is_name) in [(self.name.take(), true), (self.group.take(), false)] {
            let Some((of, typed)) = held else { continue };
            if Some(&of) == key.as_ref() {
                let slot = if is_name { &mut self.name } else { &mut self.group };
                *slot = Some((of, typed));
            } else if typed.text != typed.start {
                let text = typed.text.trim();
                if is_name {
                    self.rename(&of, text, input, actions);
                } else {
                    self.regroup(&of, text, false, input, actions);
                }
            }
        }
        let Some(s) = selected else {
            let [first, second] = if scene.error.is_some() {
                ["The text in `surfaces` above has an error.", "Put the line right, or undo."]
            } else if list.is_empty() {
                ["Drag a box in the picture to draw a surface,", "then put its corners on the object."]
            } else {
                ["Click a surface in the picture,", "or draw one with a tool at the left."]
            };
            block.hint(ui, (0, 0), first);
            block.hint(ui, (1, 0), second);
            return None;
        };
        let which = self.which(list);
        self.name_field(ui, block, input, list, s, which.len(), auto, actions);
        let mut chosen = None;
        let [part, whole] = beside;
        block.field(ui, (0, 1), "picture", |ui| {
            let width = ui.available_width() - frame::BUTTON.x - frame::FIELD_GAP;
            self.picture_field(ui, width, input, s, &which, auto, actions);
            if frame::icon_button(ui, frame::BUTTON, part, auto) {
                chosen = Some(part.what);
            }
        });
        let high = f64::from(scene.size.1.max(1));
        let soft = block.field(ui, (1, 0), "soft", |ui| {
            let number = Number {
                id: "soft",
                value: Some(s.soft * high),
                suffix: " px",
                decimals: 0,
                speed: 0.5,
                range: (0.0, high),
                tip: "Width of the soft edge, inwards from the outline. Drag, or click to type",
            };
            number.show(ui, &mut self.field_group, input.new_group, auto)
        });
        if let Some((px, group)) = soft {
            self.change(input, actions, "soft edge", group, |t| {
                surfaces::edit(t, &which, |s| s.soft = px / high)
            });
        }
        block.field(ui, (1, 1), "group", |ui| {
            let current = s.group.as_deref().unwrap_or_default();
            let (_, typed) = self.group.get_or_insert_with(|| (s.name.clone(), Typed::new(current)));
            let done = ui
                .scope(|ui| {
                    ui.set_max_width(ui.available_width() - frame::BUTTON.x - frame::FIELD_GAP);
                    let tip = "Surfaces with the same group name belong together. They share a colour, and \
                               the input `level` can fade them by that name";
                    let check = |g: &str| match g {
                        "" => Ok(()),
                        g => Name::new(g).map(|_| ()).map_err(|e| e.to_string()),
                    };
                    text_field(ui, ("group", "none", tip), typed, current, check, auto)
                })
                .inner;
            match done {
                Some(Ok(text)) => self.regroup(&s.name, &text, self.whole, input, actions),
                Some(Err(e)) => actions.push(Action::Message(e)),
                None => {}
            }
            if frame::icon_button(ui, frame::BUTTON, whole, auto) {
                chosen = Some(whole.what);
            }
        });
        chosen
    }

    #[allow(clippy::too_many_arguments)]
    fn name_field(
        &mut self,
        ui: &mut Ui,
        block: &Block,
        input: &SurfaceInputs<'_>,
        list: &[Surface],
        s: &Surface,
        members: usize,
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let whole = self.whole;
        let (_, typed) = self.name.get_or_insert_with(|| (s.name.clone(), Typed::new(&s.name)));
        let done = block.field(ui, (0, 0), "name", |ui| {
            if whole {
                let text = egui::RichText::new(format!("{members} surfaces")).color(theme::TEXT_WEAK);
                ui.add(egui::Label::new(text).truncate());
                return None;
            }
            let tip = "The name of the surface: on the grid, and for the input `level` to fade it by";
            let check = |name: &str| {
                Name::new(name).map_err(|e| e.to_string())?;
                let taken = list.iter().any(|o| o.name == name && o.name != s.name);
                if taken { Err(format!("the name `{name}` is taken")) } else { Ok(()) }
            };
            text_field(ui, ("name", "", tip), typed, &s.name, check, auto)
        });
        match done {
            Some(Ok(name)) => self.rename(&s.name, &name, input, actions),
            Some(Err(e)) => actions.push(Action::Message(e)),
            None => {}
        }
    }

    /// The pictures a surface can show: the wired inputs by their nodes' names, and the next free
    /// one.
    #[allow(clippy::too_many_arguments)]
    fn picture_field(
        &mut self,
        ui: &mut Ui,
        width: f32,
        input: &SurfaceInputs<'_>,
        s: &Surface,
        which: &[usize],
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        let free = (0..MAX_INPUTS).rev().find(|i| input.source(*i).is_some()).map_or(0, |i| i + 1);
        let offered: Vec<usize> =
            (0..MAX_INPUTS).filter(|i| input.source(*i).is_some() || *i == free || *i == s.input).collect();
        let names: Vec<String> = offered
            .iter()
            .map(|i| match input.source_name(*i) {
                Some(name) => format!("in{i} {name}"),
                None => format!("in{i} (free)"),
            })
            .collect();
        let now = offered.iter().position(|i| *i == s.input);
        let tip = "The picture on this surface. Wire another one to the free input to choose it here";
        if let Some(i) = frame::pick(ui, "picture", width, now, "", &names, tip, auto)
            && let Some(shown) = offered.get(i).copied()
        {
            self.chosen_at = ui.input(|i| i.pointer.latest_pos());
            self.change(input, actions, "picture", None, |t| surfaces::edit(t, which, |s| s.input = shown));
        }
    }

    /// Gives the surface called `of` the name `name`.
    fn rename(&mut self, of: &str, name: &str, input: &SurfaceInputs<'_>, actions: &mut Vec<Action>) {
        let done = self.change(input, actions, "rename surface", None, |t| {
            let i = surfaces::parse(t)?.iter().position(|s| s.name == of);
            surfaces::edit(t, i.as_slice(), |s| s.name = name.to_string())
        });
        if done && let Some(s) = self.selected.as_mut().filter(|s| s.name == of) {
            s.name = name.to_string();
        }
        self.name = None;
    }

    /// Puts the surface called `of` into `group`, or with `whole` renames its group; an empty name
    /// takes it, or all of them, out of the group.
    fn regroup(
        &mut self,
        of: &str,
        group: &str,
        whole: bool,
        input: &SurfaceInputs<'_>,
        actions: &mut Vec<Action>,
    ) {
        self.change(input, actions, "group", None, |t| {
            let list = surfaces::parse(t)?;
            let i = list.iter().position(|s| s.name == of);
            match i.and_then(|i| list.get(i)).and_then(|s| s.group.as_deref()).filter(|_| whole) {
                Some(old) if !group.is_empty() => surfaces::rename_group(t, old, group),
                Some(old) => surfaces::edit(t, &surfaces::members(&list, old), |s| s.group = None),
                None => surfaces::edit(t, i.as_slice(), |s| {
                    s.group = (!group.is_empty()).then(|| group.to_string());
                }),
            }
        });
        self.group = None;
    }
}

/// A surface in the dropdown.
fn listed(s: &Surface) -> String {
    if s.off { format!("{} (hidden)", s.name) } else { s.name.clone() }
}
