//! Making and moving worktrees, and their details.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::dialogs::{Choice, Dialog, cancel_button, choices, field, labelled};
use super::inspector::fact;
use super::theme::palette;
use super::window::{MainWindow, short};
use crate::app::{AppState, Selection, Snapshot};
use crate::git::actions;
use crate::git::worktree::{self, Checkout, folder_problem, suggested_folder};

type List = Entity<SelectState<SearchableVec<String>>>;

pub(super) fn folder_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

/// What they typed, where `~` is their home folder.
fn typed_folder(text: &str) -> PathBuf {
    let text = text.trim();
    let home = text.strip_prefix("~/").zip(dirs::home_dir());
    let path = home.map_or(PathBuf::from(text), |(rest, home)| home.join(rest));
    // Git lists it without a slash at the end.
    path.components().collect()
}

pub(super) fn open(
    dialog: Dialog,
    state: Entity<AppState>,
    snapshot: &Snapshot,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| FolderDialog::new(dialog, state, snapshot, window, cx));
    let title = match &view.read(cx).moving {
        Some(path) => format!("Move {}", folder_name(path)),
        None => "New worktree".into(),
    };
    let focus = view.read(cx).first_focus(cx);
    let focused = Rc::new(Cell::new(false));
    window.open_dialog(cx, move |dialog, window, cx| {
        if !focused.replace(true) {
            focus.focus(window, cx);
        }
        let submit = view.clone();
        dialog
            .title(title.clone())
            .w(px(560.))
            .child(view.clone())
            .on_ok(move |_, window, cx| {
                submit.update(cx, |view, cx| view.submit(window, cx));
                // Submitting closes it, if everything is filled in.
                false
            })
    });
}

/// Asks where a worktree goes, and for a new one what it has checked out.
struct FolderDialog {
    state: Entity<AppState>,
    /// The worktree to move, if none is made.
    moving: Option<PathBuf>,
    /// The folder that suggestions go beside.
    beside: PathBuf,
    /// Names that a new branch can't have.
    taken: Vec<String>,
    /// Branches that no worktree has checked out.
    free: Vec<String>,
    branch: Option<String>,
    branches: List,
    starts: Vec<Choice>,
    start: usize,
    start_list: List,
    new_branch: bool,
    name: Entity<InputState>,
    folder: Entity<InputState>,
    /// What was last put in the folder field for them.
    suggested: String,
    open_now: bool,
    name_problem: Option<&'static str>,
    folder_problem: Option<&'static str>,
    /// Whether what is filled in now was checked and is fine.
    ready: bool,
    /// Goes up with every check, so late answers can be told apart.
    round: u64,
    /// Enter was pressed during the check.
    waiting: bool,
    done: bool,
    _subscriptions: Vec<Subscription>,
}

impl FolderDialog {
    fn new(
        dialog: Dialog,
        state: Entity<AppState>,
        snapshot: &Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let root = state.read(cx).git.as_ref().map(|git| git.root());
        let beside = snapshot.main_folder().or(root).unwrap_or(Path::new("/"));
        let beside = beside.to_path_buf();
        let (moving, wanted, start) = match dialog {
            Dialog::MoveWorktree { path } => (Some(path), None, String::new()),
            Dialog::NewWorktree { branch, start } => (None, branch, start),
            _ => (None, None, String::new()),
        };
        let local = &snapshot.refs.local;
        let taken: Vec<_> = local.iter().map(|branch| branch.name.clone()).collect();
        let free = local
            .iter()
            .filter(|branch| !branch.current && snapshot.used_in(&branch.name).is_none());
        let free: Vec<_> = free.map(|branch| branch.name.clone()).collect();
        let new_branch = moving.is_none() && wanted.is_none();
        let branch = wanted.or(free.first().cloned());
        let (starts, start) = choices(&Dialog::NewBranch { start }, snapshot);

        let mut list = |names: Vec<String>, chosen: usize| {
            let index = Some(IndexPath::default().row(chosen));
            let names = SearchableVec::new(names);
            cx.new(|cx| SelectState::new(names, index, window, cx).searchable(true))
        };
        let chosen = free.iter().position(|name| Some(name) == branch.as_ref());
        let branches = list(free.clone(), chosen.unwrap_or(0));
        let labels = starts.iter().map(|choice| choice.label.clone());
        let start_list = list(labels.collect(), start);
        let old = moving.as_ref().map(|path| path.display().to_string());
        let name = cx.new(|cx| InputState::new(window, cx));
        let folder =
            cx.new(|cx| InputState::new(window, cx).default_value(old.unwrap_or_default()));

        let subscriptions = vec![
            cx.subscribe_in(&name, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.changed(window, cx),
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&folder, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.check(window, cx),
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&branches, window, |this, _, event, window, cx| {
                if let SelectEvent::Confirm(Some(name)) = event {
                    this.branch = Some(name.clone());
                    this.changed(window, cx);
                }
            }),
            cx.subscribe(&start_list, |this, _, event, _| {
                if let SelectEvent::Confirm(Some(label)) = event {
                    let found = this.starts.iter().position(|it| &it.label == label);
                    this.start = found.unwrap_or(this.start);
                }
            }),
        ];
        let mut this = FolderDialog {
            state,
            moving,
            beside,
            taken,
            free,
            branch,
            branches,
            starts,
            start,
            start_list,
            new_branch,
            name,
            folder,
            suggested: String::new(),
            open_now: true,
            name_problem: None,
            folder_problem: None,
            ready: false,
            round: 0,
            waiting: false,
            done: false,
            _subscriptions: subscriptions,
        };
        this.changed(window, cx);
        this
    }

    fn first_focus(&self, cx: &App) -> FocusHandle {
        match self.new_branch {
            true => self.name.read(cx).focus_handle(cx),
            false => self.folder.read(cx).focus_handle(cx),
        }
    }

    /// Another branch goes in another folder, unless they typed one.
    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let branch = match self.new_branch {
            true => self.name.read(cx).value().to_string(),
            false => self.branch.clone().unwrap_or_default(),
        };
        let untouched = self.folder.read(cx).value() == self.suggested;
        if self.moving.is_none() && untouched {
            let folder = suggested_folder(&self.beside, &branch);
            self.suggested = folder.display().to_string();
            let text = self.suggested.clone();
            self.folder
                .update(cx, |folder, cx| folder.set_value(text, window, cx));
        }
        self.check(window, cx);
    }

    fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.round += 1;
        self.ready = false;
        self.waiting = false;
        cx.notify();
        let round = self.round;
        let Some(git) = self.state.read(cx).git.clone() else {
            return;
        };
        let name = self.name.read(cx).value().to_string();
        let name = self.new_branch.then_some(name);
        let taken = name.as_ref().is_some_and(|name| self.taken.contains(name));
        let folder = typed_folder(&self.folder.read(cx).value());
        let moving = self.moving.is_some();
        let unchanged = self.moving.as_ref() == Some(&folder);
        let check = cx.background_spawn(async move {
            let name_problem = match &name {
                Some(_) if taken => Some("A branch with this name already exists."),
                Some(name) if !name.is_empty() && !actions::valid_branch_name(&git, name) => {
                    Some("Git doesn't allow this name.")
                }
                _ => None,
            };
            let nameless = name.is_some_and(|name| name.is_empty());
            // It is too early to complain.
            let folder_problem = match unchanged || nameless {
                true => None,
                false => folder_problem(&folder, moving),
            };
            (name_problem, folder_problem, nameless || unchanged)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (name_problem, folder_problem, early) = check.await;
            this.update_in(cx, |this, window, cx| {
                if this.round != round {
                    return;
                }
                this.name_problem = name_problem;
                this.folder_problem = folder_problem;
                this.ready = !early && name_problem.is_none() && folder_problem.is_none();
                cx.notify();
                if this.waiting {
                    this.submit(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.waiting = !self.ready;
        if self.done || !self.ready {
            return;
        }
        let folder = typed_folder(&self.folder.read(cx).value());
        let state = self.state.clone();
        if let Some(from) = self.moving.clone() {
            state.update(cx, |state, cx| {
                let made = Selection::Worktree(folder.clone());
                state.act_and_select(
                    "Moving the worktree…",
                    move |git| worktree::move_to(git, &from, &folder),
                    made,
                    cx,
                );
            });
        } else {
            let start = self.starts.get(self.start).map(|start| start.name.clone());
            let what = match (self.new_branch, start, self.branch.clone()) {
                (true, Some(start), _) => Checkout::New {
                    name: self.name.read(cx).value().to_string(),
                    start,
                },
                (false, _, Some(branch)) => Checkout::Branch(branch),
                _ => return,
            };
            let open = self.open_now;
            state.update(cx, |state, cx| state.add_worktree(folder, what, open, cx));
        }
        self.done = true;
        window.close_dialog(cx);
    }
}

impl Render for FolderDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let making = self.moving.is_none();
        let problem = |id, text: Option<&'static str>| {
            text.map(|text| labelled(id, text.into()).text_color(palette.danger))
        };
        v_flex()
            .gap(px(16.))
            .text_size(px(13.5))
            .line_height(px(21.))
            .when(making && !self.free.is_empty(), |view| {
                view.child(
                    Checkbox::new("new-branch-too")
                        .label("Create a new branch for it")
                        .checked(self.new_branch)
                        .on_click(cx.listener(|this, checked, window, cx| {
                            this.new_branch = *checked;
                            this.changed(window, cx);
                        })),
                )
            })
            .when(making && self.new_branch, |view| {
                view.child(
                    field(
                        "Branch name",
                        Input::new(&self.name)
                            .id("name")
                            .aria_label("Branch name")
                            .into_any_element(),
                        cx,
                    )
                    .children(problem("name-problem", self.name_problem)),
                )
                .child(field(
                    "Start from",
                    Select::new(&self.start_list)
                        .id("start")
                        .accessibility_label("Start from")
                        .into_any_element(),
                    cx,
                ))
            })
            .when(making && !self.new_branch, |view| {
                view.child(field(
                    "Branch",
                    Select::new(&self.branches)
                        .id("branch")
                        .accessibility_label("Branch")
                        .into_any_element(),
                    cx,
                ))
            })
            .child(
                field(
                    "Folder",
                    Input::new(&self.folder)
                        .id("folder")
                        .aria_label("Folder")
                        .into_any_element(),
                    cx,
                )
                .children(problem("folder-problem", self.folder_problem)),
            )
            .when(making, |view| {
                view.child(
                    Checkbox::new("open-now")
                        .label("Open it now")
                        .checked(self.open_now)
                        .on_click(cx.listener(|this, checked, _, cx| {
                            this.open_now = *checked;
                            cx.notify();
                        })),
                )
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(10.))
                    .child(cancel_button())
                    .child(
                        Button::new("submit")
                            .primary()
                            .label(match making {
                                true => "Create worktree",
                                false => "Move folder",
                            })
                            .disabled(!self.ready)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

impl MainWindow {
    pub(super) fn worktree_details(
        &self,
        snapshot: &Snapshot,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(tree) = snapshot.worktree(path) else {
            return div();
        };
        let note = match (tree.current, tree.main) {
            (true, _) => "Open",
            (_, true) => "Main folder",
            _ => "Worktree",
        };
        let branch = match &tree.branch {
            Some(name) => name.clone(),
            None => format!("None, at {}", short(&tree.sha)),
        };
        let locked = tree.locked.as_ref().map(|reason| match reason.is_empty() {
            true => "Yes".to_string(),
            false => reason.clone(),
        });
        self.heading(folder_name(path), note, cx)
            .child(
                v_flex()
                    .child(fact("Branch", div().child(branch), cx))
                    .child(fact("Folder", div().child(path.display().to_string()), cx))
                    .children(locked.map(|why| fact("Locked", div().child(why), cx)))
                    .children(tree.gone.then(|| {
                        let text = div().text_color(palette(cx).warning);
                        fact("Status", text.child("The folder is missing"), cx)
                    })),
            )
            .child(self.action_rows(&Selection::Worktree(path.to_path_buf()), cx))
    }
}
