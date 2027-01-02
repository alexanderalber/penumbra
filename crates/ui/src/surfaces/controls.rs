//! Everything around the picture: the tools and the grid in the strip, what is wrong or where the
//! selected surface is in the row, and the selected surface itself in the block.

use egui::{Sense, TextEdit, Ui, vec2};
use penumbra_core::Name;
use penumbra_gpu::Tex;
use penumbra_ops::surfaces::{self, Kind, MAX_INPUTS, Surface, Turn};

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

        let (beside, acts) = self.acts(input, scene);
        let block = Block::new(ui, places.block, "Surface", acts.len());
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
        self.typing.end(ui);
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
        if self.now_path.as_ref().is_some_and(|(text, handle)| *text == scene.text && *handle == self.handle)
        {
            return Line::Hint("A path now: the picture fills the box around it".into());
        }
        let (across, down) = (f64::from(scene.size.0), f64::from(scene.size.1));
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

    /// Name, picture, soft edge and turn of the selected surface, or what to do without one. Returns the
    /// button clicked beside a field.
    #[allow(clippy::too_many_arguments)]
    fn fields(
        &mut self,
        ui: &mut Ui,
        block: &Block,
        input: &SurfaceInputs<'_>,
        scene: &Scene,
        [part, turns @ ..]: &[Act<'static, Do>; 4],
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) -> Option<Do> {
        let list = &scene.list;
        let place = |name: &String| list.iter().position(|s| s.name == *name);
        let selected = self.index().and_then(|i| Some(list.get(i)?.name.clone()));
        let target = self.typing.target(selected, |name| place(name).is_some());
        let Some(s) = target.and_then(|name| list.get(place(&name)?)) else {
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
        self.name_field(ui, block, input, list, s, auto, actions);
        let mut chosen = None;
        block.field(ui, (0, 1), "picture", |ui| {
            let room = ui.available_width() - frame::FIELD_GAP;
            // Narrower as the icons beside `turn`, for the sake of the name.
            let button = (room / 3.0).clamp(frame::BUTTON_MIN, frame::BUTTON.x);
            self.picture_field(ui, room - button, input, s, auto, actions);
            if frame::icon_button(ui, vec2(button, frame::BUTTON.y), part, auto) {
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
                edit_named(t, &s.name, |s| s.soft = px / high)
            });
        }
        block.field(ui, (1, 1), "turn", |ui| {
            // In a narrow viewer the icons get narrower, and then the letter goes.
            let (room, n) = (ui.available_width(), turns.len() as f32);
            let button = (room - STATE_MIN) / n - frame::BUTTON_GAP;
            let size = vec2(button.clamp(frame::BUTTON_MIN, frame::BUTTON.x), frame::BUTTON.y);
            ui.spacing_mut().item_spacing.x = 0.0;
            // As wide for 0 as for 270 degrees, so the icons stand beside it and stay there.
            let state = (room - n * (size.x + frame::BUTTON_GAP)).min(STATE);
            turn_state(ui, state, s.turn, auto);
            ui.spacing_mut().item_spacing.x = frame::BUTTON_GAP;
            for act in turns {
                if frame::icon_button(ui, size, act, auto) {
                    chosen = Some(act.what);
                }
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
        auto: &mut automation::Registry,
        actions: &mut Vec<Action>,
    ) {
        self.name.take_if(|(of, _)| *of != s.name);
        let (_, typed) = self.name.get_or_insert_with(|| (s.name.clone(), Typed::new(&s.name)));
        let done = block.field(ui, (0, 0), "name", |ui| {
            let tip = "The name of the surface. The grid shows it too";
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
        if let Some(k) = frame::pick(ui, "picture", width, now, "", &names, tip, auto)
            && let Some(shown) = offered.get(k).copied()
        {
            self.chosen_at = ui.input(|i| i.pointer.latest_pos());
            self.change(input, actions, "picture", None, |t| edit_named(t, &s.name, |s| s.input = shown));
        }
    }

    /// Gives the surface called `of` the name `name`.
    fn rename(&mut self, of: &str, name: &str, input: &SurfaceInputs<'_>, actions: &mut Vec<Action>) {
        let done = self.change(input, actions, "rename surface", None, |t| {
            edit_named(t, of, |s| s.name = name.to_string())
        });
        if done && let Some(s) = self.selected.as_mut().filter(|s| s.name == of) {
            s.name = name.to_string();
        }
        self.name = None;
    }
}

/// Changes the surface called `name` in `text`. By its name, since the keys and the mouse may have moved
/// the lines earlier in the same frame; one that is gone is left alone.
fn edit_named(text: &str, name: &str, change: impl FnOnce(&mut Surface)) -> Result<String, String> {
    match surfaces::parse(text)?.iter().position(|s| s.name == name) {
        Some(i) => surfaces::edit(text, i, change),
        None => Ok(text.to_string()),
    }
}

/// The letter that shows how a picture lies, in a box from 0 to 1: one that looks different in each of
/// the eight ways.
const LETTER: [[[f64; 2]; 2]; 3] =
    [[[0.25, 0.05], [0.25, 0.95]], [[0.25, 0.05], [0.8, 0.05]], [[0.25, 0.48], [0.65, 0.48]]];
/// Its height.
const LETTER_SIZE: f32 = 13.0;
/// The room the letter takes, and the room it takes with the degrees beside it.
const STATE_MIN: f32 = 21.0;
const STATE: f32 = 54.0;

/// How the picture lies: an F turned and mirrored like it, and the degrees, as far as `width` has room.
fn turn_state(ui: &mut Ui, width: f32, turn: Turn, auto: &mut automation::Registry) {
    if width < STATE_MIN {
        return;
    }
    let size = vec2(width, ui.available_height());
    let (rect, r) = ui.allocate_exact_size(size, Sense::hover());
    let color = ui.visuals().text_color();
    let corner = rect.left_center() + vec2(4.0, -LETTER_SIZE / 2.0);
    let at = |p: [f64; 2]| {
        let [x, y] = turn.place(p);
        corner + vec2(x as f32, y as f32) * LETTER_SIZE
    };
    let painter = ui.painter().with_clip_rect(rect.expand(1.0));
    for [a, b] in LETTER {
        painter.line_segment([at(a), at(b)], egui::Stroke::new(2.0, color));
    }
    let degrees = format!("{}\u{b0}", turn.degrees());
    let font = egui::TextStyle::Body.resolve(ui.style());
    let text = rect.left_center() + vec2(LETTER_SIZE + 10.0, 0.0);
    if width >= STATE {
        painter.text(text, egui::Align2::LEFT_CENTER, &degrees, font, color);
    }
    let says = match (turn.is_mirrored(), turn.degrees()) {
        (false, 0) => "as it is".to_string(),
        (false, _) => format!("turned clockwise by {degrees}"),
        (true, 0) => "mirrored left to right".to_string(),
        (true, _) => format!("mirrored left to right, then turned clockwise by {degrees}"),
    };
    auto.add("viewer.turn.state", rect, says.as_str());
    r.on_hover_text(format!("The picture lies on the surface {says}. The F lies like it"));
}

/// A surface in the dropdown.
fn listed(s: &Surface) -> String {
    if s.off { format!("{} (hidden)", s.name) } else { s.name.clone() }
}
