//! What Gitea adds to the window, and its two dialogs.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::dialogs::{cancel_button, commits, field, labelled};
use super::inspector::fact;
use super::theme::{icon, palette};
use super::window::{MainWindow, short};
use crate::app::{Access, AppState, PullHead, Selection, Snapshot};
use crate::git::{actions, ahead_behind};
use crate::gitea::{Checks, GiteaError, server_address};

pub(super) fn checks_text(checks: Checks) -> &'static str {
    match checks {
        Checks::Passed => "checks passed",
        Checks::Failed => "checks failed",
        Checks::Running => "checks running",
    }
}

pub(super) fn checks_icon(checks: Checks, cx: &App) -> Icon {
    let palette = palette(cx);
    match checks {
        Checks::Passed => icon(IconName::Check, palette.passed),
        Checks::Failed => icon(IconName::X, palette.danger),
        Checks::Running => icon(IconName::Clock, palette.warning),
    }
}

/// The newest pull request of a branch, as its row shows it.
pub(super) struct PullMark {
    number: u64,
    checks: Option<Checks>,
}

impl PullMark {
    pub(super) fn text(&self) -> String {
        let checks = self.checks.map(|it| format!(", {}", checks_text(it)));
        format!("pull request {}{}", self.number, checks.unwrap_or_default())
    }

    pub(super) fn draw(self, cx: &App) -> impl IntoElement + use<> {
        let palette = palette(cx);
        h_flex()
            .flex_none()
            .gap(px(3.))
            .text_size(px(11.))
            .text_color(palette.muted)
            .children(self.checks.map(|it| checks_icon(it, cx)))
            .child(icon(IconName::GitPullRequest, palette.muted))
            .child(self.number.to_string())
    }
}

pub(super) fn pull_mark(
    state: &AppState,
    snapshot: &Snapshot,
    selection: &Selection,
) -> Option<PullMark> {
    let gitea = state.gitea.as_ref()?;
    let pull = gitea.pulls_from(snapshot, selection).into_iter().next()?;
    Some(PullMark {
        number: pull.number,
        checks: gitea.checks(&pull.sha),
    })
}

impl MainWindow {
    /// Reads the checks of the commits that are on screen.
    pub(super) fn want_checks<'a>(
        &self,
        shown: impl Iterator<Item = &'a str>,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        let wanted: Vec<_> = shown
            .filter(|sha| state.wants_checks(sha))
            .map(str::to_string)
            .collect();
        if !wanted.is_empty() {
            let state = self.state.clone();
            cx.defer(move |cx| state.update(cx, |state, cx| state.want_checks(wanted, cx)));
        }
    }

    pub(super) fn pull_details(
        &self,
        snapshot: &Snapshot,
        selection: &Selection,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let palette = palette(cx);
        let Some(gitea) = &self.state.read(cx).gitea else {
            return Vec::new();
        };
        let pulls = gitea.pulls_from(snapshot, selection).into_iter();
        let parts = pulls.map(|pull| {
            let checks = gitea.checks(&pull.sha);
            let label = format!(
                "Pull request {}: {}, into {}{}",
                pull.number,
                pull.title,
                pull.base,
                checks.map_or(String::new(), |it| format!(", {}", checks_text(it)))
            );
            let state = checks.map(|checks| {
                let text = match checks {
                    Checks::Passed => "Passed on",
                    Checks::Failed => "Failed on",
                    Checks::Running => "Running on",
                };
                h_flex()
                    .gap(px(5.))
                    .child(checks_icon(checks, cx))
                    .child(format!("{text} {}", short(&pull.sha)))
            });
            let url = pull.url.clone();
            self.part(cx)
                .id(SharedString::from(format!("pull:{}", pull.number)))
                .role(Role::Group)
                .aria_label(label)
                .test_support()
                .child(
                    h_flex()
                        .gap(px(6.))
                        .child(icon(IconName::GitPullRequest, palette.accent))
                        .child(
                            div()
                                .flex_1()
                                .font_semibold()
                                .child(format!("Pull request {}", pull.number)),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(palette.muted)
                                .child("Open"),
                        ),
                )
                .child(div().line_height(px(18.)).child(pull.title.clone()))
                .child(
                    v_flex()
                        .child(fact("Into", div().child(pull.base.clone()), cx))
                        .children(state.map(|state| fact("Checks", state, cx))),
                )
                .child(
                    h_flex().child(
                        Button::new(SharedString::from(format!("open-pull:{}", pull.number)))
                            .small()
                            .icon(IconName::ExternalLink)
                            .label("Open in Gitea")
                            .disabled(url.is_empty())
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    ),
                )
                .into_any_element()
        });
        parts.collect()
    }

    /// The state of the connection, for repositories that are on the server.
    pub(super) fn gitea_status(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let palette = palette(cx);
        let state = self.state.read(cx);
        let gitea = state.gitea.as_ref()?;
        let good = icon(IconName::Check, palette.passed);
        let bad = icon(IconName::TriangleAlert, palette.warning);
        let (mark, text, more) = match (state.gitea_access(), &gitea.problem) {
            (Access::Unknown | Access::Loading, _) => (
                icon(IconName::Loader, palette.faint),
                "Connecting to Gitea",
                None,
            ),
            (Access::Missing(why), _) => (
                bad,
                "Gitea needs a token",
                why.as_ref().map(ToString::to_string),
            ),
            (Access::Ready(_), None) => (good, "Gitea connected", None),
            (Access::Ready(_), Some(problem)) => {
                let text = match problem {
                    GiteaError::Unreachable(_) => "Gitea unreachable",
                    GiteaError::TokenRefused => "Gitea token refused",
                    GiteaError::NotFound => "Not found on Gitea",
                    _ => "Gitea has a problem",
                };
                (bad, text, Some(problem.to_string()))
            }
        };
        Some(
            Button::new("gitea-status")
                .ghost()
                .xsmall()
                .accessibility_label(text)
                .when_some(more, |button, more| button.tooltip(more))
                .child(
                    h_flex()
                        .gap(px(5.))
                        .text_size(px(11.))
                        .font_normal()
                        .text_color(palette.muted)
                        .child(mark)
                        .child(text),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    open_connection(this.state.clone(), window, cx)
                })),
        )
    }
}

fn problem_text(problem: &Option<SharedString>, cx: &App) -> Option<impl IntoElement + use<>> {
    let problem = problem.clone()?;
    let text = labelled("dialog-problem", problem.to_string());
    Some(text.text_color(palette(cx).danger))
}

/// Shows a dialog with its first field ready for typing.
fn show<V: Render>(
    view: Entity<V>,
    title: SharedString,
    focus: FocusHandle,
    submit: fn(&mut V, &mut Window, &mut Context<V>),
    window: &mut Window,
    cx: &mut App,
) {
    let focused = Rc::new(Cell::new(false));
    window.open_dialog(cx, move |dialog, window, cx| {
        if !focused.replace(true) {
            focus.focus(window, cx);
        }
        let submitted = view.clone();
        dialog
            .title(title.clone())
            .w(px(440.))
            .child(view.clone())
            .on_ok(move |_, window, cx| {
                submitted.update(cx, |view, cx| submit(view, window, cx));
                false
            })
    });
}

struct ConnectDialog {
    state: Entity<AppState>,
    address: Entity<InputState>,
    token: Entity<InputState>,
    keyring: Option<bool>,
    connected: bool,
    busy: bool,
    problem: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

pub(super) fn open_connection(state: Entity<AppState>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ConnectDialog::new(state, window, cx));
    let this = view.read(cx);
    let (title, first) = match this.connected {
        true => ("Gitea connection", &this.token),
        false => ("Connect to Gitea", &this.address),
    };
    let focus = first.read(cx).focus_handle(cx);
    show(view, title.into(), focus, ConnectDialog::submit, window, cx);
}

impl ConnectDialog {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let now = state.read(cx);
        let server = now.settings.gitea.clone();
        let problem = match now.gitea_access() {
            Access::Missing(why) => why.as_ref().map(ToString::to_string),
            _ => {
                let gitea = now.gitea.as_ref();
                gitea.and_then(|it| it.problem.as_ref().map(ToString::to_string))
            }
        };
        let keyring = now.keyring_available();
        cx.spawn(async move |this, cx| {
            let found = keyring.await;
            this.update(cx, |this, cx| {
                this.keyring = found;
                cx.notify();
            })
            .ok();
        })
        .detach();
        let connected = server.is_some();
        let address = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://gitea.example.com")
                .default_value(server.unwrap_or_default())
        });
        let token = cx.new(|cx| InputState::new(window, cx).masked(true));
        let subscriptions = [&address, &token].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, window, cx| match event {
                InputEvent::Change => {
                    this.problem = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                _ => {}
            })
        });
        ConnectDialog {
            state,
            address,
            token,
            keyring: None,
            connected,
            busy: false,
            problem: problem.map(Into::into),
            _subscriptions: subscriptions.into(),
        }
    }

    fn server(&self, cx: &App) -> Option<String> {
        server_address(&self.address.read(cx).value())
    }

    fn ready(&self, cx: &App) -> bool {
        let token = self.token.read(cx).value();
        !self.busy && self.server(cx).is_some() && !token.trim().is_empty()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = self.server(cx).filter(|_| self.ready(cx)) else {
            return;
        };
        self.busy = true;
        self.problem = None;
        cx.notify();
        let token = self.token.read(cx).value().to_string();
        let connect = self
            .state
            .update(cx, |state, cx| state.connect_gitea(server, token, cx));
        cx.spawn_in(window, async move |this, cx| {
            let result = connect.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(()) => window.close_dialog(cx),
                    Err(problem) => this.problem = Some(problem.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for ConnectDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let open_to_all = self
            .server(cx)
            .is_some_and(|server| server.starts_with("http://"));
        let note = match self.keyring {
            Some(false) => "No keyring is running, so you'll be asked again next time.",
            _ => "The token is saved in your system keyring.",
        };
        let input = |id: &'static str, label: &'static str, state| {
            field(
                label,
                Input::new(state)
                    .id(id)
                    .small()
                    .aria_label(label)
                    .disabled(self.busy)
                    .into_any_element(),
                cx,
            )
        };
        v_flex()
            .gap(px(12.))
            .text_size(px(12.5))
            .line_height(px(19.))
            .child(
                input("address", "Server address", &self.address).when(open_to_all, |view| {
                    let text = "This address isn't encrypted. Your token could be read on the \
                                network.";
                    view.child(labelled("not-encrypted", text.into()).text_color(palette.warning))
                }),
            )
            .child(input("token", "Access token", &self.token))
            .child(div().text_color(palette.muted).child(
                "Create a token in Gitea under Settings, Applications. Give it read and write \
                 access to repositories.",
            ))
            .child(labelled("token-note", note.into()).text_color(palette.muted))
            .children(problem_text(&self.problem, cx))
            .child(
                h_flex()
                    .gap(px(8.))
                    .when(self.connected, |row| {
                        row.child(
                            Button::new("disconnect")
                                .small()
                                .label("Disconnect")
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    window.close_dialog(cx);
                                    this.state
                                        .update(cx, |state, cx| state.disconnect_gitea(cx));
                                })),
                        )
                    })
                    .child(div().flex_1())
                    .child(cancel_button())
                    .child(
                        Button::new("submit")
                            .small()
                            .primary()
                            .label(if self.busy {
                                "Connecting…"
                            } else {
                                "Connect"
                            })
                            .disabled(!self.ready(cx))
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

struct PullDialog {
    state: Entity<AppState>,
    selection: Selection,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    /// Branches it can go into.
    bases: Vec<String>,
    select: Entity<SelectState<SearchableVec<String>>>,
    base: String,
    /// How many commits it would bring in.
    count: Option<u32>,
    busy: bool,
    problem: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

/// Branches a pull request from here could go into, the main one first.
pub(super) fn bases(state: &AppState, snapshot: &Snapshot, selection: &Selection) -> Vec<String> {
    let Some((gitea, head)) = state
        .gitea
        .as_ref()
        .zip(pull_head(state, snapshot, selection))
    else {
        return Vec::new();
    };
    let refs = &snapshot.refs;
    let main = refs.main.as_ref().map(|main| main.name.as_str());
    let prefix = format!("{}/", gitea.remote);
    let main = main.map(|name| name.strip_prefix(&prefix).unwrap_or(name));
    let there = refs.remote.iter().filter(|it| it.remote == gitea.remote);
    let mut all: Vec<_> = there
        .map(|it| it.name.clone())
        .filter(|name| *name != head.name)
        .collect();
    all.sort_by_key(|name| Some(name.as_str()) != main);
    all
}

fn pull_head(state: &AppState, snapshot: &Snapshot, selection: &Selection) -> Option<PullHead> {
    let gitea = state.gitea.as_ref()?;
    match selection {
        Selection::Branch(name) => gitea.head(snapshot, name),
        Selection::Remote(remote, name) if *remote == gitea.remote => Some(PullHead {
            name: name.clone(),
            publish: None,
            unpushed: 0,
        }),
        _ => None,
    }
}

pub(super) fn open_new_pull(
    selection: Selection,
    state: Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(snapshot) = state.read(cx).snapshot.clone() else {
        return;
    };
    let bases = bases(state.read(cx), &snapshot, &selection);
    if bases.is_empty() {
        return;
    }
    let view = cx.new(|cx| PullDialog::new(state, &snapshot, selection, bases, window, cx));
    let focus = view.read(cx).title.read(cx).focus_handle(cx);
    let title = "New pull request".into();
    show(view, title, focus, PullDialog::submit, window, cx);
}

impl PullDialog {
    fn new(
        state: Entity<AppState>,
        snapshot: &Snapshot,
        selection: Selection,
        bases: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sha = tip(snapshot, &selection);
        let subject = sha.and_then(|sha| Some(snapshot.commit(sha)?.subject.clone()));
        let title =
            cx.new(|cx| InputState::new(window, cx).default_value(subject.unwrap_or_default()));
        let body = cx.new(|cx| TextareaState::new(window, cx));
        let select = cx.new(|cx| {
            let first = Some(IndexPath::default());
            SelectState::new(SearchableVec::new(bases.clone()), first, window, cx).searchable(true)
        });
        let subscriptions = vec![
            cx.subscribe_in(&title, window, |this, _, event, window, cx| match event {
                InputEvent::Change => {
                    this.problem = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                _ => {}
            }),
            cx.subscribe(&select, |this, _, event, cx| {
                let SelectEvent::Confirm(Some(base)) = event else {
                    return;
                };
                this.base = base.clone();
                this.problem = None;
                this.count_commits(cx);
                cx.notify();
            }),
        ];
        let mut this = PullDialog {
            state,
            selection,
            title,
            body,
            base: bases.first().cloned().unwrap_or_default(),
            bases,
            select,
            count: None,
            busy: false,
            problem: None,
            _subscriptions: subscriptions,
        };
        this.count_commits(cx);
        this
    }

    fn count_commits(&mut self, cx: &mut Context<Self>) {
        self.count = None;
        let state = self.state.read(cx);
        let wanted = || {
            let snapshot = state.snapshot.as_ref()?;
            let remote = &state.gitea.as_ref()?.remote;
            let mut all = snapshot.refs.remote.iter();
            let base = all.find(|it| &it.remote == remote && it.name == self.base)?;
            let head = tip(snapshot, &self.selection)?.to_string();
            Some((state.git.clone()?, head, base.sha.clone()))
        };
        let Some((git, head, base)) = wanted() else {
            return;
        };
        let into = self.base.clone();
        let count = cx.background_spawn(async move { ahead_behind(&git, &head, &base) });
        cx.spawn(async move |this, cx| {
            let Ok((ahead, _)) = count.await else { return };
            this.update(cx, |this, cx| {
                if this.base == into {
                    this.count = Some(ahead);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn head(&self, cx: &App) -> Option<PullHead> {
        let state = self.state.read(cx);
        pull_head(state, state.snapshot.as_deref()?, &self.selection)
    }

    fn ready(&self, cx: &App) -> bool {
        !self.busy
            && self.state.read(cx).busy.is_none()
            && self.count != Some(0)
            && self.head(cx).is_some()
            && !self.title.read(cx).value().trim().is_empty()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(head) = self.head(cx).filter(|_| self.ready(cx)) else {
            return;
        };
        self.busy = true;
        self.problem = None;
        cx.notify();
        let remote = self.state.read(cx).gitea.as_ref();
        let remote = remote.map(|it| it.remote.clone()).unwrap_or_default();
        let Some(publish) = head.publish else {
            return self.create(head.name, window, cx);
        };
        let this = cx.entity().downgrade();
        let handle = window.window_handle();
        self.state.update(cx, |state, cx| {
            state.act_then(
                format!("Publishing {}…", publish.branch),
                move |git| match publish.follow {
                    true => actions::publish(git, &remote, &publish.branch),
                    false => actions::push_branch(git, &remote, &publish.branch),
                },
                move |state, done, cx| {
                    // The dialog says what went wrong, if it is still open.
                    let open = this.upgrade();
                    let worked = done.is_some();
                    let problem = match (&open, worked) {
                        (Some(_), false) => state.error.take(),
                        _ => None,
                    };
                    cx.defer(move |cx| {
                        let Some(this) = open else { return };
                        let go = |_: AnyView, window: &mut Window, cx: &mut App| {
                            this.update(cx, |this, cx| match worked {
                                true => this.create(head.name, window, cx),
                                false => {
                                    this.busy = false;
                                    this.problem = problem.map(|it| it.message);
                                    cx.notify();
                                }
                            });
                        };
                        handle.update(cx, go).ok();
                    });
                },
                cx,
            );
        });
    }

    fn create(&mut self, head: String, window: &mut Window, cx: &mut Context<Self>) {
        let base = self.base.clone();
        let title = self.title.read(cx).value().trim().to_string();
        let body = self.body.read(cx).value().to_string();
        let create = self.state.update(cx, |state, cx| {
            state.create_pull(head, base, title, body, cx)
        });
        let state = self.state.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = create.await;
            let closed = this.upgrade().is_none();
            match result {
                Err(problem) if closed => state.update(cx, |state, cx| {
                    state.fail(format!("The pull request wasn't created. {problem}"));
                    cx.notify();
                }),
                result => {
                    this.update_in(cx, |this, window, cx| {
                        this.busy = false;
                        match result {
                            Ok(()) => window.close_dialog(cx),
                            Err(problem) => this.problem = Some(problem.to_string().into()),
                        }
                        cx.notify();
                    })
                    .ok();
                }
            }
        })
        .detach();
    }
}

fn tip<'a>(snapshot: &'a Snapshot, selection: &Selection) -> Option<&'a str> {
    let refs = &snapshot.refs;
    match selection {
        Selection::Branch(name) => {
            let found = refs.local.iter().find(|it| &it.name == name)?;
            Some(&found.sha)
        }
        Selection::Remote(remote, name) => {
            let mut all = refs.remote.iter();
            let found = all.find(|it| &it.remote == remote && &it.name == name)?;
            Some(&found.sha)
        }
        _ => None,
    }
}

impl Render for PullDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let head = self.head(cx);
        let name = match &self.selection {
            Selection::Branch(name) | Selection::Remote(_, name) => name.clone(),
            _ => String::new(),
        };
        let from = match &head {
            Some(head) if head.name != name => format!("{name}, called {} there", head.name),
            _ => name.clone(),
        };
        let publish = head.as_ref().is_some_and(|head| head.publish.is_some());
        let unpushed = head.map_or(0, |head| head.unpushed);
        let remote = self.state.read(cx).gitea.as_ref();
        let remote = remote.map(|it| it.remote.clone()).unwrap_or_default();
        let note = if self.count == Some(0) {
            Some(format!("{} already has everything from {name}.", self.base))
        } else if publish {
            Some(format!(
                "This branch is only on your computer. It will be published to {remote} first."
            ))
        } else if unpushed > 0 {
            let (are, they) = match unpushed {
                1 => ("isn't", "It"),
                _ => ("aren't", "They"),
            };
            Some(format!(
                "{} {are} pushed yet. {they} won't be in the pull request until you push.",
                commits(unpushed)
            ))
        } else {
            None
        };
        let button = match (self.busy, publish) {
            (true, _) => "Creating…",
            (false, true) => "Publish and create",
            (false, false) => "Create pull request",
        };
        v_flex()
            .gap(px(12.))
            .text_size(px(12.5))
            .line_height(px(19.))
            .child(
                h_flex()
                    .gap(px(7.))
                    .child(icon(IconName::GitBranch, palette.accent))
                    .child(div().min_w_0().truncate().font_medium().child(from))
                    .children(self.count.map(|count| {
                        labelled("dialog-count", commits(count))
                            .flex_none()
                            .text_color(palette.muted)
                    })),
            )
            .child(field(
                "Merge into",
                Select::new(&self.select)
                    .id("choice")
                    .small()
                    .disabled(self.busy || self.bases.len() < 2)
                    .accessibility_label("Merge into")
                    .into_any_element(),
                cx,
            ))
            .child(field(
                "Title",
                Input::new(&self.title)
                    .id("title")
                    .small()
                    .aria_label("Title")
                    .disabled(self.busy)
                    .into_any_element(),
                cx,
            ))
            .child(field(
                "Description",
                Textarea::new(&self.body)
                    .h(px(96.))
                    .aria_label("Description")
                    .disabled(self.busy)
                    .into_any_element(),
                cx,
            ))
            .when_some(note, |view, note| {
                view.child(labelled("dialog-text", note).text_color(palette.muted))
            })
            .children(problem_text(&self.problem, cx))
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(cancel_button())
                    .child(
                        Button::new("submit")
                            .small()
                            .primary()
                            .icon(IconName::GitPullRequest)
                            .label(button)
                            .disabled(!self.ready(cx))
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}
