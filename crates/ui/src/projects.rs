//! The project menu behind the folder button at the left end of the status bar: a new project,
//! open one, save a copy, the recent ones, the demo, the shipped examples, the project's
//! folder in the file manager and the About window. The demo and the examples open afresh every
//! time, also the one that is open (it starts over).
//!
//! Opening runs on a thread of its own, since the old project's state is saved first, which can
//! take seconds; the folder dialog too. The window keeps drawing meanwhile, and the button is
//! disabled until it is done.
//!
//! A new project gets a dialog of penumbra's own, with a name and the folder to put it in, and says
//! what will happen: the system's folder dialog refuses a folder that does not exist yet.
//!
//! A project whose last changes cannot be saved (a full disk) is not left without asking, neither
//! for another project nor by closing the window: a dialog names the reason and offers a copy
//! elsewhere, going on without the changes, or staying.
//!
//! Automation ids: `button.project`, then in the menu `project.new`, `project.open`,
//! `project.save_as`, `project.recent.<i>` (newest first), `project.demo`, `project.examples` (a
//! submenu with `project.example.<name>`), `project.folder`, `project.about`; in the
//! dialog for a new project `new.name`, `new.browse`, `new.create` and `new.cancel`; in the one about
//! unsaved changes `unsaved.copy`, `unsaved.discard` and `unsaved.cancel`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use egui::{RichText, Ui};
use penumbra_core::Error;
use penumbra_engine::projects::{self, Opened};
use penumbra_engine::{Engine, NOT_SAVED, Unsaved};
use penumbra_project::FILE_NAME;

use crate::automation;
use crate::icons::{self, Icon};
use crate::theme;

/// What a folder from the dialog is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    Open,
    /// The folder a new project's folder goes into.
    Place,
    SaveAs,
}

/// Which project to open.
#[derive(Clone)]
enum Target {
    Open(PathBuf),
    New(PathBuf),
    SaveAs(PathBuf),
    Demo,
    Example(String),
}

/// What the user wanted when the changes could not be saved.
enum Leaving {
    /// Open another project, called this.
    Open(Target, String),
    /// Close the window.
    Close,
}

/// What an opening thread was asked for and how it ended.
/// With the [`Engine::generation`] that was open before.
type OpenResult = (Target, Result<Opened, Error>, u64);

/// The dialog for a new project.
struct NewProject {
    name: String,
    /// The folder the project's folder goes into.
    place: PathBuf,
    /// The name field takes the keyboard in the next frame.
    focus: bool,
    /// The folder last looked at and what was found, so the disk is not asked in every frame.
    seen: Option<(PathBuf, Found)>,
}

/// What is where a new project shall go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Found {
    Nothing,
    Folder,
    Project,
    File,
}

impl Found {
    fn at(dir: &Path) -> Self {
        if dir.join(FILE_NAME).is_file() {
            Self::Project
        } else if dir.is_dir() {
            Self::Folder
        } else if dir.exists() {
            Self::File
        } else {
            Self::Nothing
        }
    }
}

/// The folder called `name` in `place`; `None` without a name, `Err` for one no folder can have.
fn new_dir(place: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    // Windows drops dots and spaces at the end by itself.
    let name = name.trim().trim_end_matches(['.', ' ']);
    if let Some(c) = name.chars().find(|c| c.is_control() || "/\\:*?\"<>|".contains(*c)) {
        return Err(format!("A folder name cannot contain {c}"));
    }
    Ok((!name.is_empty()).then(|| place.join(name)))
}

/// Where a new project is offered to go: beside the open one. The demo and the examples lie in
/// penumbra's own data folder, where nobody looks for a project: then beside the last project
/// opened, else in the user's folder.
fn place_for_new(current: &Path, recent: &[PathBuf]) -> PathBuf {
    std::iter::once(current)
        .chain(recent.iter().map(PathBuf::as_path))
        .filter(|d| !projects::starts_fresh(d))
        .filter_map(Path::parent)
        .find(|p| p.is_dir())
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from))
        .unwrap_or_default()
}

#[derive(Default)]
pub struct ProjectMenu {
    /// The dialog for a new project, while it is open.
    new: Option<NewProject>,
    /// A folder dialog that is open.
    dialog: Option<(Pick, Receiver<Option<PathBuf>>)>,
    /// A project being opened, by name.
    opening: Option<(String, Receiver<OpenResult>)>,
    /// The changes cannot be saved: what was wanted, the reason, and the [`Engine::generation`] of
    /// the project that has them.
    asking: Option<(Leaving, String, u64)>,
    /// The user closes the window without the changes of the project with this
    /// [`Engine::generation`].
    close_anyway: Option<u64>,
    /// The recent projects, listed when the menu opens.
    recent: Option<Vec<PathBuf>>,
    /// The shipped examples, listed when the menu opens.
    examples: Option<Vec<String>>,
}

/// The last part of `dir`, else all of it.
fn name_of(dir: &Path) -> String {
    dir.file_name().map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into_owned())
}

impl ProjectMenu {
    /// A dialog is open or a project is being opened.
    pub fn busy(&self) -> bool {
        self.dialog.is_some() || self.opening.is_some()
    }

    /// Draws the button and its menu. Returns a message for the status bar when something
    /// starts, finishes or fails. `save_layout` writes the editor layout now, so a copy of the
    /// project takes the latest one. `about` turns true when "About penumbra" was picked.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        engine: &Arc<Engine>,
        auto: &mut automation::Registry,
        save_layout: impl FnOnce(),
        about: &mut bool,
    ) -> Option<String> {
        let mut message = self.poll(engine, save_layout);
        let current = engine.session().dir().to_path_buf();
        let busy = self.busy();
        let r = ui.add_enabled_ui(!busy, |ui| icons::button(ui, Icon::Folder, "")).inner;
        let r = r.on_hover_text(format!("Project: {}", current.display())).on_disabled_hover_text(
            match &self.opening {
                Some((name, _)) => format!("opening {name}\u{2026}"),
                None => "a folder dialog is open".to_string(),
            },
        );
        auto.add("button.project", r.rect, "Project");
        if r.clicked() {
            self.recent = None;
            self.examples = None;
        }
        let mut chosen = None;
        egui::Popup::menu(&r).id(ui.make_persistent_id("project_menu")).show(|ui| {
            let b = ui
                .button("New project\u{2026}")
                .on_hover_text("Makes a folder for the new project and opens it");
            auto.add("project.new", b.rect, "New project");
            if b.clicked() {
                self.new = Some(NewProject {
                    name: String::new(),
                    place: place_for_new(&current, &engine.recent()),
                    focus: true,
                    seen: None,
                });
                ui.close();
            }
            let b = ui.button("Open project\u{2026}").on_hover_text(format!("A folder with a {FILE_NAME}"));
            auto.add("project.open", b.rect, "Open project");
            if b.clicked() {
                self.pick(Pick::Open, current.parent());
                ui.close();
            }
            let b = ui
                .button("Save copy as\u{2026}")
                .on_hover_text("Copies this project into a new or empty folder and opens the copy");
            auto.add("project.save_as", b.rect, "Save copy as");
            if b.clicked() {
                self.pick(Pick::SaveAs, current.parent());
                ui.close();
            }
            ui.separator();
            let recent = self.recent.get_or_insert_with(|| engine.recent());
            if recent.is_empty() {
                ui.label(RichText::new("no recent projects").color(theme::TEXT_WEAK));
            }
            for (i, dir) in recent.iter().enumerate() {
                let open = projects::same_dir(dir, &current);
                let parent = dir.parent().map(|p| p.display().to_string()).unwrap_or_default();
                let b = ui
                    .add(
                        egui::Button::new(name_of(dir))
                            .shortcut_text(RichText::new(parent).color(theme::TEXT_WEAK))
                            .selected(open),
                    )
                    .on_hover_text(dir.display().to_string());
                auto.add(format!("project.recent.{i}"), b.rect, name_of(dir));
                if b.clicked() {
                    if !open {
                        chosen = Some(Target::Open(dir.clone()));
                    }
                    ui.close();
                }
            }
            let demo = projects::is_demo(&current);
            let b = ui.add(egui::Button::new("Demo project").selected(demo)).on_hover_text(if demo {
                "Reopens the demo from scratch: your changes are lost"
            } else {
                "Opens fresh every time. \"Save copy as\" keeps your changes"
            });
            auto.add("project.demo", b.rect, "Demo project");
            if b.clicked() {
                chosen = Some(Target::Demo);
                ui.close();
            }
            let examples = self.examples.get_or_insert_with(|| {
                projects::examples_source().map(|d| projects::list_examples(&d)).unwrap_or_default()
            });
            let copies = projects::examples_copy_dir().ok();
            ui.add_enabled_ui(!examples.is_empty(), |ui| {
                let r = ui.menu_button("Examples", |ui| {
                    for name in examples.iter() {
                        let copy = copies.as_ref().map(|c| c.join(name));
                        let open = copy.as_ref().is_some_and(|c| projects::same_dir(c, &current));
                        let tip = match &copy {
                            Some(_) if open => {
                                "Reopens this example from scratch: your changes are lost".to_string()
                            }
                            Some(c) => format!(
                                "Opens as a fresh copy in {} every time. \"Save copy as\" keeps your changes",
                                c.display()
                            ),
                            None => "The user's data folder is unknown".to_string(),
                        };
                        let b = ui.add(egui::Button::new(name.as_str()).selected(open)).on_hover_text(tip);
                        auto.add(format!("project.example.{name}"), b.rect, name.as_str());
                        if b.clicked() {
                            chosen = Some(Target::Example(name.clone()));
                            ui.close();
                        }
                    }
                });
                auto.add("project.examples", r.response.rect, "Examples");
            })
            .response
            .on_disabled_hover_text("No examples folder beside penumbra");
            ui.separator();
            let b = ui.button("Show project folder").on_hover_text(current.display().to_string());
            auto.add("project.folder", b.rect, "Show project folder");
            if b.clicked() {
                if let Err(e) = reveal(&current) {
                    message = Some(e);
                }
                ui.close();
            }
            ui.separator();
            let b = ui.button("About penumbra").on_hover_text(
                "The version, the licences of penumbra and of what it is built from, trademarks",
            );
            auto.add("project.about", b.rect, "About penumbra");
            if b.clicked() {
                *about = true;
                ui.close();
            }
        });
        if let Some(target) = chosen {
            message = Some(self.open(engine, target, Unsaved::Refuse));
        }
        message
    }

    /// Takes up what the dialog and the opening thread finished.
    fn poll(&mut self, engine: &Arc<Engine>, save_layout: impl FnOnce()) -> Option<String> {
        let mut message = None;
        if let Some((pick, rx)) = &self.dialog {
            let pick = *pick;
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.dialog = None;
                    message = Some("the folder dialog failed".to_string());
                }
                Ok(None) => self.dialog = None,
                Ok(Some(dir)) if pick == Pick::Place => {
                    self.dialog = None;
                    if let Some(new) = &mut self.new {
                        new.place = dir;
                        new.focus = true;
                    }
                }
                Ok(Some(dir)) => {
                    self.dialog = None;
                    let is_project = dir.join(FILE_NAME).is_file();
                    message = Some(match (pick, is_project) {
                        (Pick::SaveAs, _) => {
                            save_layout();
                            self.open(engine, Target::SaveAs(dir), Unsaved::Refuse)
                        }
                        (Pick::Open, false) => {
                            format!("{} holds no {FILE_NAME}; New project makes one there", dir.display())
                        }
                        (Pick::Open | Pick::Place, _) => {
                            self.open(engine, Target::Open(dir), Unsaved::Refuse)
                        }
                    });
                }
            }
        }
        if let Some((name, rx)) = &self.opening {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    message = Some(format!("opening {name} failed"));
                    self.opening = None;
                }
                Ok((_, Ok(opened), _)) => {
                    message = Some(format!("opened {}", opened.dir));
                    self.opening = None;
                }
                Ok((target, Err(e), generation)) if e.0.starts_with(NOT_SAVED) => {
                    self.asking = Some((Leaving::Open(target, name.clone()), reason(&e), generation));
                    self.opening = None;
                }
                Ok((_, Err(e), _)) => {
                    message = Some(format!("cannot open {name}: {e}"));
                    self.opening = None;
                }
            }
        }
        message
    }

    /// Whether the window may close now. When the last changes cannot be saved it may not, and
    /// the dialog asks.
    pub fn may_close(&mut self, engine: &Engine) -> bool {
        let (session, generation) = engine.current();
        if self.close_anyway == Some(generation) {
            return true;
        }
        match session.save_changes(std::time::Instant::now()) {
            Ok(()) => true,
            Err(e) => {
                self.asking = Some((Leaving::Close, reason(&e), generation));
                false
            }
        }
    }

    /// Draws the question what to do about changes that cannot be saved, while it is open.
    /// Returns a message for the status bar.
    pub fn ask(
        &mut self,
        ctx: &egui::Context,
        engine: &Arc<Engine>,
        auto: &mut automation::Registry,
    ) -> Option<String> {
        if self.asking.as_ref().is_some_and(|(_, _, generation)| *generation != engine.generation()) {
            // Another project opened over the control channel: the question was about the one before.
            self.asking = None;
        }
        let (leaving, why, _) = self.asking.as_ref()?;
        let project = engine.session().dir().to_path_buf();
        let without = match leaving {
            Leaving::Open(..) => "Open without saving",
            Leaving::Close => "Close without saving",
        };
        let then = match leaving {
            Leaving::Open(_, name) => format!("The project stays open, {name} was not opened."),
            Leaving::Close => "The project stays open.".to_string(),
        };
        let (mut copy, mut discard, mut cancel) = (false, false, false);
        let modal = egui::Modal::new(egui::Id::unique("unsaved_changes")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(RichText::new("Changes not saved").heading());
            ui.label(format!("The last changes in {} cannot be saved. {then}", name_of(&project)));
            ui.label(RichText::new(why.as_str()).color(theme::ERROR));
            ui.label("To keep them, save a copy on another disk, or cancel, clear the cause and try again.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let mut button = |id: &str, text: &str, tip: &str| {
                    let r = ui.button(text).on_hover_text(tip);
                    auto.add(id, r.rect, text);
                    r.clicked()
                };
                copy = button(
                    "unsaved.copy",
                    "Save copy as\u{2026}",
                    "Copies the project with the changes into a new or empty folder and opens the copy",
                );
                discard = button("unsaved.discard", without, "The changes since the last save are lost");
                cancel = button("unsaved.cancel", "Cancel", "Back to the project");
            });
        });
        if copy {
            self.asking = None;
            if self.dialog.is_none() {
                self.pick(Pick::SaveAs, project.parent());
            }
        } else if discard {
            match self.asking.take() {
                Some((Leaving::Open(target, _), _, generation)) if !self.busy() => {
                    return Some(self.open(engine, target, Unsaved::Discard(generation)));
                }
                Some((Leaving::Close, _, generation)) => {
                    self.close_anyway = Some(generation);
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
                }
                _ => {}
            }
        } else if cancel || modal.should_close() {
            self.asking = None;
        }
        None
    }

    /// Draws the dialog for a new project, while it is open. Returns a message for the status bar.
    pub fn ask_new(
        &mut self,
        ctx: &egui::Context,
        engine: &Arc<Engine>,
        auto: &mut automation::Registry,
    ) -> Option<String> {
        let busy = self.busy();
        let new = self.new.as_mut()?;
        let (mut make, mut browse, mut cancel) = (false, false, false);
        let mut target = None;
        let modal = egui::Modal::new(egui::Id::unique("new_project")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(RichText::new("New project").heading());
            ui.add_space(4.0);
            let edit = ui.add_enabled(
                !busy,
                egui::TextEdit::singleline(&mut new.name).hint_text("name").desired_width(f32::INFINITY),
            );
            auto.add("new.name", edit.rect, "name");
            if new.focus && !busy {
                edit.request_focus();
                new.focus = false;
            }
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.horizontal(|ui| {
                let b = ui
                    .add_enabled(!busy, egui::Button::new("Browse\u{2026}"))
                    .on_hover_text("Another folder to put the project's folder in");
                auto.add("new.browse", b.rect, "Browse");
                browse = b.clicked();
                let place = new.place.display().to_string();
                ui.add(egui::Label::new(format!("in {place}")).truncate()).on_hover_text(place);
            });
            let dir = new_dir(&new.place, &new.name);
            if let Ok(Some(dir)) = &dir
                && new.seen.as_ref().is_none_or(|(d, _)| d != dir)
            {
                new.seen = Some((dir.clone(), Found::at(dir)));
            }
            let found = new.seen.as_ref().map_or(Found::Nothing, |(_, f)| *f);
            let (text, color) = match (&dir, found) {
                (Err(e), _) => (e.clone(), theme::ERROR),
                (Ok(None), _) => ("The project gets a folder with this name.".to_string(), theme::TEXT_WEAK),
                (Ok(Some(_)), Found::File) => {
                    ("There is a file with this name already.".to_string(), theme::ERROR)
                }
                (Ok(Some(d)), Found::Project) => {
                    (format!("{} is a project already.", d.display()), theme::TEXT)
                }
                (Ok(Some(d)), Found::Folder) => {
                    (format!("{} exists. The files in it stay.", d.display()), theme::TEXT)
                }
                (Ok(Some(d)), Found::Nothing) => (format!("Makes {}", d.display()), theme::TEXT_WEAK),
            };
            // Room for two lines, so the dialog keeps its height while a name is typed.
            let lines = 2.0 * ui.text_style_height(&egui::TextStyle::Body);
            let layout = egui::Layout::top_down(egui::Align::LEFT);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), lines), layout, |ui| {
                ui.set_min_height(lines);
                let r = ui.label(RichText::new(text.as_str()).color(color));
                auto.add("new.says", r.rect, text.as_str());
            });
            target = match (dir, found) {
                (Ok(Some(d)), Found::Project) => Some(Target::Open(d)),
                (Ok(Some(d)), Found::Nothing | Found::Folder) => Some(Target::New(d)),
                _ => None,
            };
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let text = if matches!(target, Some(Target::Open(_))) { "Open it" } else { "Create" };
                let b = ui.add_enabled(target.is_some() && !busy, egui::Button::new(text));
                auto.add("new.create", b.rect, text);
                make = b.clicked() || (enter && b.enabled());
                let b = ui.button("Cancel");
                auto.add("new.cancel", b.rect, "Cancel");
                cancel = b.clicked();
            });
            // Enter without a usable name: the field keeps the keyboard.
            new.focus |= enter && !make;
        });
        let place = new.place.clone();
        if make && let Some(target) = target {
            self.new = None;
            return Some(self.open(engine, target, Unsaved::Refuse));
        }
        if browse {
            self.pick(Pick::Place, Some(&place));
        } else if cancel || (modal.should_close() && !busy) {
            self.new = None;
        }
        None
    }

    /// Opens the folder dialog, starting in `start`.
    fn pick(&mut self, pick: Pick, start: Option<&Path>) {
        let (tx, rx) = mpsc::channel();
        let start = start.map(Path::to_path_buf);
        let title = match pick {
            Pick::Open => "Open a penumbra project",
            Pick::Place => "Where the new project's folder goes",
            Pick::SaveAs => "A new or empty folder for the copy",
        };
        let spawned = std::thread::Builder::new().name("folder-dialog".into()).spawn(move || {
            let mut dialog = rfd::FileDialog::new().set_title(title);
            if let Some(dir) = start {
                dialog = dialog.set_directory(dir);
            }
            tx.send(dialog.pick_folder()).ok();
        });
        match spawned {
            Ok(_) => self.dialog = Some((pick, rx)),
            Err(e) => log::error!("cannot open the folder dialog: {e}"),
        }
    }

    /// Starts opening `target` on a thread of its own; returns the message for the status bar.
    fn open(&mut self, engine: &Arc<Engine>, target: Target, unsaved: Unsaved) -> String {
        let name = match &target {
            Target::Open(dir) | Target::New(dir) | Target::SaveAs(dir) => name_of(dir),
            Target::Demo => "the demo project".to_string(),
            Target::Example(name) => format!("the example {name}"),
        };
        let (tx, rx) = mpsc::channel();
        let engine = engine.clone();
        let spawned = std::thread::Builder::new().name("project-open".into()).spawn(move || {
            let generation = engine.generation();
            // The answer was about that project. Another one open by now is asked about anew.
            let unsaved = match unsaved {
                Unsaved::Discard(asked) if asked != generation => Unsaved::Refuse,
                unsaved => unsaved,
            };
            let result = match &target {
                Target::Open(dir) => projects::open(&engine, dir, unsaved),
                Target::New(dir) => projects::create(&engine, dir, unsaved),
                Target::SaveAs(dir) => projects::save_copy(&engine, dir),
                Target::Demo => projects::open_demo(&engine, unsaved),
                Target::Example(name) => projects::open_example(&engine, name, unsaved),
            };
            tx.send((target, result, generation)).ok();
        });
        match spawned {
            Ok(_) => {
                let text = format!("opening {name}\u{2026}");
                self.opening = Some((name, rx));
                text
            }
            Err(e) => format!("cannot open {name}: {e}"),
        }
    }
}

/// Why the changes could not be saved, without what the dialog says itself.
fn reason(e: &Error) -> String {
    e.0.strip_prefix(NOT_SAVED).map_or(e.0.as_str(), |rest| rest.trim_start_matches(": ")).to_string()
}

/// Shows `dir` in the system's file manager (waited for on a thread, so it leaves no zombie).
fn reveal(dir: &Path) -> Result<(), String> {
    let program = if cfg!(windows) { "explorer" } else { "xdg-open" };
    let mut child = std::process::Command::new(program)
        .arg(dir)
        .spawn()
        .map_err(|e| format!("cannot start {program}: {e}"))?;
    std::thread::Builder::new()
        .name("file-manager".into())
        .spawn(move || {
            child.wait().ok();
        })
        .map(|_| ())
        .map_err(|e| format!("cannot wait for {program}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use penumbra_core::scratch::ScratchDir;
    use penumbra_project::{Actor, Content, Session, TEMP_NAME};

    /// Gives the open project of `engine` a change that cannot be written.
    fn unsaved_change(engine: &Engine) {
        let session = engine.session();
        std::fs::create_dir_all(session.dir().join(TEMP_NAME)).unwrap();
        let path = "/work".parse().unwrap();
        let op =
            penumbra_graph::Op::Create { path, kind: "chan.constant".into(), params: Default::default() };
        session.edit(Actor::User, &[op], None, "", std::time::Instant::now()).unwrap();
    }

    #[test]
    fn a_new_project_goes_into_a_folder_with_its_name() {
        let place = Path::new("shows");
        assert_eq!(new_dir(place, "  relief . "), Ok(Some(place.join("relief"))));
        assert_eq!(new_dir(place, " "), Ok(None));
        assert_eq!(new_dir(place, ".."), Ok(None), "not the folder above");
        assert!(new_dir(place, "a/b").is_err());
        assert!(new_dir(place, "C:").is_err());

        let dir = ScratchDir::new("ui-new-place").unwrap();
        let (open, other) = (dir.path().join("a/open"), dir.path().join("b/other"));
        for d in [&open, &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        assert_eq!(place_for_new(&open, std::slice::from_ref(&other)), dir.path().join("a"));
        let demo = projects::demo_dir().unwrap();
        assert_eq!(place_for_new(&demo, &[other]), dir.path().join("b"), "not among penumbra's data");

        assert_eq!(Found::at(&open), Found::Folder);
        assert_eq!(Found::at(&open.join("new")), Found::Nothing);
        std::fs::write(open.join(FILE_NAME), "").unwrap();
        assert_eq!(Found::at(&open), Found::Project);
        assert_eq!(Found::at(&open.join(FILE_NAME)), Found::File);
    }

    #[test]
    fn an_answer_counts_only_for_the_project_it_was_given_for() {
        let [a, b, c] = ["a", "b", "c"].map(|n| ScratchDir::unborn(&format!("ui-answer-{n}")));
        let types = Arc::new(penumbra_ops::builtin_types().unwrap());
        let open = |dir: &ScratchDir| {
            Arc::new(Session::open(dir.path(), types.clone(), &Content::default()).unwrap())
        };
        open(&c);
        let engine = Engine::start(open(&a)).unwrap();
        let mut menu = ProjectMenu::default();
        unsaved_change(&engine);
        assert!(!menu.may_close(&engine));
        // "Close without saving", and before the window closes another project opens.
        let answered = engine.generation();
        menu.close_anyway = Some(answered);
        assert!(menu.may_close(&engine));
        projects::open(&engine, c.path(), Unsaved::Discard(answered)).unwrap();
        projects::create(&engine, b.path(), Unsaved::Refuse).unwrap();
        unsaved_change(&engine);
        assert!(!menu.may_close(&engine), "asked again");

        // "Open without saving", the same.
        menu.asking = None;
        menu.open(&engine, Target::Open(c.path().to_path_buf()), Unsaved::Discard(answered));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while menu.busy() && std::time::Instant::now() < until {
            menu.poll(&engine, || {});
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(projects::same_dir(engine.session().dir(), b.path()));
        let asked = menu.asking.as_ref().map(|(_, _, generation)| *generation);
        assert_eq!(asked, Some(engine.generation()), "asked again");
        engine.shutdown();
    }
}
