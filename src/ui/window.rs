//! The main window: top bar, side lists, graph, details and status bar.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::command_panel::{self, CommandPanel};
use super::dialogs::{self, Dialog};
use super::gitea::open_connection;
use super::resolver::Resolver;
use super::theme::{self, icon, palette};
use crate::app::{AppState, Question, Selection, Snapshot};
use crate::git::{Branch, Head};

actions!(
    gitgui,
    [
        Refresh,
        FocusFilter,
        Cancel,
        NextCommit,
        PreviousCommit,
        NextConflict,
        PreviousConflict
    ]
);

/// Runs what the selection offers under this key.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = gitgui, no_json)]
pub struct Shortcut(&'static str);

const SHORTCUTS: [(&str, &str); 9] = [
    ("enter", "↵"),
    ("n", "N"),
    ("w", "W"),
    ("m", "M"),
    ("r", "R"),
    ("p", "P"),
    ("f2", "F2"),
    ("u", "U"),
    ("delete", "Del"),
];

/// Key context of the main window. Plain letters only work outside text fields.
pub(super) const CONTEXT: &str = "GitGui";
const CONTEXT_NO_INPUT: &str = "GitGui && !Input";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-r", Refresh, Some(CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(CONTEXT)),
        KeyBinding::new("/", FocusFilter, Some(CONTEXT_NO_INPUT)),
        KeyBinding::new("down", NextCommit, Some(CONTEXT_NO_INPUT)),
        KeyBinding::new("up", PreviousCommit, Some(CONTEXT_NO_INPUT)),
        KeyBinding::new("j", NextConflict, Some(CONTEXT_NO_INPUT)),
        KeyBinding::new("k", PreviousConflict, Some(CONTEXT_NO_INPUT)),
    ]);
    command_panel::bind_keys(cx);
    cx.bind_keys(
        SHORTCUTS.map(|(key, name)| KeyBinding::new(key, Shortcut(name), Some(CONTEXT_NO_INPUT))),
    );
}

const UNSAVED: &str =
    "You started fixing conflicts here. What isn't marked as resolved yet is lost.";

pub struct MainWindow {
    pub(super) state: Entity<AppState>,
    pub(super) filter: Entity<InputState>,
    pub(super) focus: FocusHandle,
    pub(super) graph_scroll: UniformListScrollHandle,
    pub(super) sidebar_scroll: VirtualListScrollHandle,
    pub(super) command: CommandPanel,
    resolver: Entity<Resolver>,
    /// Whether the resolver is in place of the graph.
    resolving: bool,
    /// The commit the graph last scrolled to.
    scrolled_to: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl MainWindow {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        bind_keys(cx);
        theme::follow_system(window, cx);
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter branches and tags"));
        let subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| {
                this.state_changed(window, cx)
            }),
            cx.subscribe_in(&state, window, |this, _, question, window, cx| {
                let dialog = match question.clone() {
                    Question::ConnectGitea => {
                        return open_connection(this.state.clone(), window, cx);
                    }
                    Question::DeleteBranch { name, commits } => Dialog::DeleteBranch {
                        branch: name,
                        commits,
                    },
                    Question::Leave { to, commits } => Dialog::Leave { to, commits },
                    Question::RunCommand { args, reason } => Dialog::RunCommand { args, reason },
                    Question::OpenWorktree(path) => {
                        return this.open_repository(path, window, cx);
                    }
                    Question::RemoveWorktree { path, loss } => {
                        Dialog::RemoveWorktree { path, loss }
                    }
                    Question::ClearWorktrees(missing) => Dialog::ClearWorktrees(missing),
                };
                dialogs::open(dialog, this.state.clone(), window, cx);
            }),
            cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.observe_window_appearance(window, |_, window, cx| theme::follow_system(window, cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.state.update(cx, |state, cx| state.refresh(cx));
                }
            }),
        ];
        let command = CommandPanel::new(window, cx);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let resolver = cx.new(|cx| Resolver::new(state.clone(), focus.clone(), window, cx));
        let closing = resolver.downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let unsaved = closing.upgrade().is_some_and(|it| it.read(cx).unsaved());
            if unsaved {
                let close = |window: &mut Window, _: &mut App| window.remove_window();
                dialogs::confirm(
                    "Close with unsaved fixes?",
                    UNSAVED,
                    "Close anyway",
                    close,
                    window,
                    cx,
                );
            }
            !unsaved
        });
        MainWindow {
            resolver,
            resolving: false,
            state,
            filter,
            focus,
            graph_scroll: UniformListScrollHandle::new(),
            sidebar_scroll: VirtualListScrollHandle::new(),
            command,
            scrolled_to: None,
            _subscriptions: subscriptions,
        }
    }

    fn state_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let resolving = self.state.read(cx).stopped();
        if resolving != self.resolving {
            // What had the focus is gone.
            self.resolving = resolving;
            self.focus.focus(window, cx);
        }
        let state = self.state.read(cx);
        let sha = state.selected_sha().map(str::to_string);
        if sha != self.scrolled_to {
            let snapshot = state.snapshot.as_ref();
            let row = snapshot.and_then(|now| now.rows.get(sha.as_ref()?).copied());
            if let Some(row) = row {
                self.graph_scroll
                    .scroll_to_item(row, ScrollStrategy::Nearest);
            }
            self.scrolled_to = sha;
        }
        self.show_transcript(window, cx);
        window.set_window_title(&self.repository_name(cx).unwrap_or("gitgui".into()));
        cx.notify();
    }

    fn repository_name(&self, cx: &App) -> Option<String> {
        let git = self.state.read(cx).git.as_ref()?;
        Some(git.root().file_name()?.to_string_lossy().into_owned())
    }

    pub(super) fn select(&mut self, selection: Selection, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.select(selection, cx));
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(snapshot) = state.snapshot.as_ref().filter(|_| !self.resolving) else {
            return;
        };
        let row = state.selected_sha().and_then(|sha| snapshot.rows.get(sha));
        let next = row.map_or(0, |row| row.saturating_add_signed(by));
        if let Some(commit) = snapshot.log.commits.get(next) {
            self.select(Selection::Commit(commit.sha.clone()), cx);
        }
    }

    /// Opens another repository, unless that loses fixes and the user minds.
    pub(super) fn open_repository(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.clone();
        if !self.resolver.read(cx).unsaved() {
            return state.update(cx, |state, cx| state.open(path, cx));
        }
        dialogs::confirm(
            "Leave unsaved fixes?",
            UNSAVED,
            "Open anyway",
            move |_, cx| state.update(cx, |state, cx| state.open(path.clone(), cx)),
            window,
            cx,
        );
    }

    pub(super) fn open_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = chosen.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        this.open_repository(path, window, cx);
                    }
                }
                Ok(Err(error)) => this.state.update(cx, |state, cx| {
                    state.fail(format!("Couldn't show the folder dialog: {error}"));
                    cx.notify();
                }),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn repository_menu(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let this = cx.entity();
        let state = self.state.read(cx);
        let open = state.git.as_ref().map(|git| git.root().to_path_buf());
        let recent: Vec<PathBuf> = state.settings.recent.clone();
        let connection = match state.settings.gitea {
            Some(_) => "Gitea connection…",
            None => "Connect to Gitea…",
        };
        move |mut menu, _, _| {
            if !recent.is_empty() {
                menu = menu.label("Recent");
            }
            for path in &recent {
                let (this, target) = (this.clone(), path.clone());
                menu = menu.item(
                    PopupMenuItem::new(short_path(path))
                        .checked(open.as_ref() == Some(path))
                        .on_click(move |_, window, cx| {
                            let target = target.clone();
                            this.update(cx, |this, cx| this.open_repository(target, window, cx));
                        }),
                );
            }
            let (this, connect) = (this.clone(), this.clone());
            menu.when(!recent.is_empty(), |menu| menu.separator())
                .item(
                    PopupMenuItem::new("Open folder…")
                        .icon(IconName::FolderOpen)
                        .on_click(move |_, window, cx| {
                            this.update(cx, |this, cx| this.open_folder(window, cx))
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new(connection)
                        .icon(IconName::Link)
                        .on_click(move |_, window, cx| {
                            let state = connect.read(cx).state.clone();
                            open_connection(state, window, cx);
                        }),
                )
        }
    }

    fn top_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let name = self.repository_name(cx).unwrap_or_default();
        let state = self.state.read(cx);
        let head = state.snapshot.as_deref().map(head_text);
        let menu = self.repository_menu(cx);
        h_flex()
            .flex_none()
            .h(px(50.))
            .px(px(12.))
            .gap(px(8.))
            .bg(palette.panel)
            .border_b_1()
            .border_color(palette.line)
            .child(
                Button::new("repository")
                    .ghost()
                    .accessibility_label(format!("Repository {name}"))
                    .child(div().font_semibold().text_size(px(14.)).child(name))
                    .child(icon(IconName::ChevronDown, palette.muted))
                    .dropdown_menu(menu),
            )
            .child(div().text_color(palette.faint).child("/"))
            .map(|bar| match self.resolving {
                true => {
                    let header = |it: &mut Resolver, cx: &mut Context<Resolver>| {
                        it.header(cx).into_any_element()
                    };
                    bar.child(self.resolver.update(cx, header))
                }
                false => bar
                    .children(head.map(|head| self.head_button(head, cx)))
                    .child(div().flex_1())
                    .child(self.sync_buttons(cx)),
            })
    }

    /// What is checked out, with a list of branches to switch to.
    fn head_button(&self, head: String, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let state = self.state.read(cx);
        let snapshot = state.snapshot.as_ref();
        let entry = |now: &Snapshot, branch: &Branch| {
            let used = now.used_in(&branch.name).is_some();
            (branch.name.clone(), branch.current, used)
        };
        let branches: Vec<_> = snapshot
            .map(|now| now.refs.local.iter().map(|b| entry(now, b)))
            .into_iter()
            .flatten()
            .collect();
        let blocked = state.busy.is_some() || branches.is_empty();
        let this = cx.entity();
        Button::new("head")
            .ghost()
            .accessibility_label(head.clone())
            .disabled(blocked)
            .child(icon(IconName::GitBranch, palette.accent))
            .child(
                div()
                    .text_size(px(13.5))
                    .text_color(palette.text)
                    .child(head),
            )
            .child(icon(IconName::ChevronDown, palette.muted))
            .dropdown_menu(move |menu, _, _| {
                let menu = menu
                    .scrollable(true)
                    .max_h(px(480.))
                    .label("Switch to branch");
                branches.iter().fold(menu, |menu, (name, current, used)| {
                    let (this, target) = (this.clone(), name.clone());
                    menu.item(
                        PopupMenuItem::new(name.clone())
                            .when(*used, |item| item.icon(IconName::Folder))
                            .checked(*current)
                            .disabled(*current)
                            .on_click(move |_, window, cx| {
                                let target = target.clone();
                                this.update(cx, |this, cx| this.switch_to(target, window, cx));
                            }),
                    )
                })
            })
    }

    fn error_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let palette = palette(cx);
        let problem = self.state.read(cx).error.clone()?;
        Some(
            h_flex()
                .id("error")
                .role(Role::Alert)
                .aria_label(problem.message.clone())
                .test_support()
                .flex_none()
                .items_start()
                .gap(px(10.))
                .px(px(16.))
                .py(px(10.))
                .bg(palette.raised)
                .border_b_1()
                .border_color(palette.line)
                .child(
                    div()
                        .pt(px(4.))
                        .child(icon(IconName::TriangleAlert, palette.danger)),
                )
                .child(
                    div()
                        .id("error-text")
                        .flex_1()
                        .min_w_0()
                        .max_h(px(160.))
                        .overflow_y_scroll()
                        .line_height(px(21.))
                        .child(problem.message),
                )
                .children(problem.forget.map(|path| {
                    Button::new("forget")
                        .label("Remove from recent")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.update(cx, |state, cx| state.forget(&path, cx));
                        }))
                }))
                .child(
                    Button::new("dismiss")
                        .ghost()
                        .icon(IconName::X)
                        .accessibility_label("Dismiss")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |state, cx| state.dismiss_error(cx));
                        })),
                ),
        )
    }

    fn start_screen(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let recent = self.state.read(cx).settings.recent.clone();
        let rows = recent.into_iter().enumerate().map(|(ix, path)| {
            let label = short_path(&path);
            Button::new(("recent", ix))
                .ghost()
                .icon(IconName::Folder)
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let path = path.clone();
                    this.state.update(cx, |state, cx| state.open(path, cx));
                }))
        });
        let rows: Vec<_> = rows.collect();
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(18.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_semibold()
                    .child("Open a git repository"),
            )
            .child(
                Button::new("open-folder")
                    .primary()
                    .icon(IconName::FolderOpen)
                    .label("Open folder")
                    .on_click(cx.listener(|this, _, window, cx| this.open_folder(window, cx))),
            )
            .when(!rows.is_empty(), |view| {
                view.child(
                    v_flex()
                        .items_start()
                        .gap(px(3.))
                        .child(
                            div()
                                .px(px(10.))
                                .text_size(px(12.))
                                .font_semibold()
                                .text_color(palette.muted)
                                .child("Recent"),
                        )
                        .children(rows),
                )
            })
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let state = self.state.read(cx);
        let snapshot = state.snapshot.clone();
        let busy = state.busy.clone();
        h_flex()
            .flex_none()
            .h(px(30.))
            .px(px(16.))
            .gap(px(18.))
            .bg(palette.panel)
            .border_t_1()
            .border_color(palette.line)
            .text_size(px(12.))
            .text_color(palette.muted)
            .children(snapshot.as_deref().map(changes_text))
            .children(snapshot.as_ref().and_then(|now| {
                let since = now.fetched?.elapsed().ok()?.as_secs() as i64;
                Some(match since {
                    ..60 => "Fetched just now".to_string(),
                    _ => format!("Fetched {} ago", theme::age(since)),
                })
            }))
            .children(self.gitea_status(cx))
            .children(busy.map(|label| {
                h_flex()
                    .id("busy")
                    .role(Role::Status)
                    .aria_label(label.clone())
                    .test_support()
                    .gap(px(6.))
                    .text_color(palette.text)
                    .child(icon(IconName::Loader, palette.accent))
                    .child(label)
            }))
            .child(div().flex_1())
            .children(snapshot.map(|now| {
                let (count, more) = (now.log.commits.len(), now.log.more);
                match (count, more) {
                    (1, _) => "1 commit, all branches".to_string(),
                    (_, false) => format!("{count} commits, all branches"),
                    (_, true) => format!("First {count} commits, all branches"),
                }
            }))
    }
}

/// The name of the branch, or what is checked out instead of one.
pub(super) fn head_text(snapshot: &Snapshot) -> String {
    match &snapshot.status.head {
        Head::Branch(name) | Head::Unborn(name) => name.clone(),
        Head::Detached(sha) => format!("Detached at {}", short(sha)),
    }
}

pub(super) fn short(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

fn changes_text(snapshot: &Snapshot) -> String {
    match snapshot.status.changed {
        0 => "No uncommitted changes".into(),
        1 => "1 uncommitted file".into(),
        count => format!("{count} uncommitted files"),
    }
}

fn short_path(path: &std::path::Path) -> String {
    let home = dirs::home_dir();
    match home.and_then(|home| path.strip_prefix(home).ok().map(PathBuf::from)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let open = self.state.read(cx).snapshot.is_some();
        let base = v_flex()
            .id("main")
            .test_support()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .bg(palette.background)
            .text_color(palette.text)
            .text_size(px(13.5))
            .font_family(theme::SANS)
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                this.state.update(cx, |state, cx| state.refresh(cx));
            }))
            .on_action(cx.listener(|this, _: &FocusFilter, window, cx| {
                this.filter
                    .update(cx, |filter, cx| filter.focus(window, cx));
            }))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| {
                this.filter
                    .update(cx, |filter, cx| filter.set_value("", window, cx));
                this.focus.focus(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, shortcut: &Shortcut, window, cx| {
                // Enter belongs to a focused button before it belongs to the list.
                if shortcut.0 == "↵" && !this.focus.is_focused(window) {
                    return cx.propagate();
                }
                this.shortcut(shortcut.0, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextConflict, _, cx| {
                this.resolver.update(cx, |it, cx| it.step(true, cx));
            }))
            .on_action(cx.listener(|this, _: &PreviousConflict, _, cx| {
                this.resolver.update(cx, |it, cx| it.step(false, cx));
            }))
            .on_action(cx.listener(|this, _: &NextCommit, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousCommit, _, cx| this.step(-1, cx)));
        if !open {
            return base
                .children(self.error_bar(cx))
                .child(self.start_screen(cx));
        }
        let base = base.child(self.top_bar(cx)).children(self.error_bar(cx));
        if self.resolving {
            return base
                .child(
                    v_flex().flex_1().min_h_0().child(
                        v_resizable("resolving")
                            .child(
                                resizable_panel()
                                    .size_range(px(240.)..Pixels::MAX)
                                    .child(self.resolver.clone()),
                            )
                            .child(
                                resizable_panel()
                                    .size(px(90.))
                                    .size_range(px(38.)..px(900.))
                                    .child(self.command_panel(cx)),
                            ),
                    ),
                )
                .child(self.status_bar(cx));
        }
        base.child(
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(self.sidebar(window, cx))
                .child(
                    v_flex().flex_1().min_w_0().child(
                        v_resizable("centre")
                            .child(
                                resizable_panel()
                                    .size_range(px(120.)..Pixels::MAX)
                                    .child(self.graph(window, cx)),
                            )
                            .child(
                                resizable_panel()
                                    .size(px(190.))
                                    .size_range(px(72.)..px(900.))
                                    .child(self.command_panel(cx)),
                            ),
                    ),
                )
                .child(self.inspector(window, cx)),
        )
        .child(self.status_bar(cx))
    }
}
