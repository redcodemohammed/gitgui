//! Questions that need more than one click.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::theme::{MONO, palette};
use super::window::short;
use super::worktrees::{self, folder_name};
use crate::app::{AppState, Missing, Move, Selection, Snapshot};
use crate::git::actions::{self, Commits};
use crate::git::ahead_behind;
use crate::git::worktree::Loss;
use crate::transcript::command_line;

#[derive(Clone, Debug, PartialEq)]
pub enum Dialog {
    /// The start is a commit or a full ref name, such as `refs/heads/main`.
    NewBranch {
        start: String,
    },
    NewTag {
        target: String,
    },
    Merge {
        from: Option<String>,
    },
    Rebase {
        onto: Option<String>,
    },
    Rename {
        branch: String,
    },
    Upstream {
        branch: String,
    },
    /// With the commits, by short hash and subject, that would be lost.
    DeleteBranch {
        branch: String,
        commits: Commits,
    },
    /// With the commits that would be on no branch.
    Leave {
        to: Move,
        commits: Commits,
    },
    DeleteRemoteBranch {
        remote: String,
        name: String,
    },
    /// On the remote if there is one, else here.
    DeleteTag {
        name: String,
        remote: Option<String>,
    },
    /// A typed command that can destroy work.
    RunCommand {
        args: Vec<String>,
        reason: String,
    },
    /// For this branch, or for a new one that starts there.
    NewWorktree {
        branch: Option<String>,
        start: String,
    },
    MoveWorktree {
        path: PathBuf,
    },
    /// With what would be lost.
    RemoveWorktree {
        path: PathBuf,
        loss: Loss,
    },
    /// Those whose folder is gone.
    ClearWorktrees(Missing),
}

/// Commits listed before the rest are only counted.
const LISTED: usize = 8;

pub fn open(dialog: Dialog, state: Entity<AppState>, window: &mut Window, cx: &mut App) {
    // The menu or button may be older than the state it acts on.
    let Some(snapshot) = state.read(cx).snapshot.clone() else {
        return;
    };
    if matches!(
        dialog,
        Dialog::NewWorktree { .. } | Dialog::MoveWorktree { .. }
    ) {
        return worktrees::open(dialog, state, &snapshot, window, cx);
    }
    let view = cx.new(|cx| ActionDialog::new(dialog, state, &snapshot, window, cx));
    let title = view.read(cx).title(&snapshot);
    let first_focus = view.read(cx).first_focus(cx);
    let focused = Rc::new(Cell::new(false));
    window.open_dialog(cx, move |dialog, window, cx| {
        if let Some(focus) = first_focus.as_ref().filter(|_| !focused.replace(true)) {
            focus.focus(window, cx);
        }
        let submit = view.clone();
        dialog
            .title(title.clone())
            .w(px(480.))
            .child(view.clone())
            .on_ok(move |_, window, cx| {
                submit.update(cx, |view, cx| view.submit(window, cx));
                // Submitting closes it, if everything is filled in.
                false
            })
    });
}

/// Asks before something is lost, and goes ahead when told to.
pub fn confirm(
    title: &str,
    text: &str,
    button: &str,
    go: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let [title, text, button] =
        [title, text, button].map(|text| SharedString::from(text.to_string()));
    let go = Rc::new(go);
    window.open_dialog(cx, move |dialog, _, _| {
        let go = go.clone();
        dialog.title(title.clone()).w(px(480.)).child(
            v_flex()
                .gap(px(16.))
                .text_size(px(13.5))
                .line_height(px(21.))
                .child(
                    div()
                        .id("dialog-text")
                        .role(Role::Label)
                        .aria_label(text.clone())
                        .test_support()
                        .child(text.clone()),
                )
                .child(
                    h_flex()
                        .justify_end()
                        .gap(px(10.))
                        .child(cancel_button())
                        .child(
                            Button::new("submit")
                                .danger()
                                .label(button.clone())
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    go(window, cx);
                                }),
                        ),
                ),
        )
    });
}

pub(super) fn cancel_button() -> Button {
    Button::new("cancel")
        .label("Cancel")
        .on_click(|_, window, cx| window.close_dialog(cx))
}

pub(super) fn field(label: &'static str, input: AnyElement, cx: &App) -> Div {
    v_flex()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(12.5))
                .font_medium()
                .text_color(palette(cx).muted)
                .child(label),
        )
        .child(input)
}

/// Text that screen readers find by itself.
pub(super) fn labelled(id: &'static str, text: String) -> impl IntoElement + Styled + use<> {
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(text.clone())
        .test_support()
        .child(text)
}

/// Something a list offers.
pub(super) struct Choice {
    pub(super) label: String,
    /// What git is told.
    pub(super) name: String,
    sha: String,
}

#[derive(PartialEq)]
enum Name {
    /// Nothing to say yet, and nothing to submit.
    Empty,
    Checking,
    Bad(&'static str),
    Good,
}

struct ActionDialog {
    dialog: Dialog,
    state: Entity<AppState>,
    snapshot: Arc<Snapshot>,
    name: Entity<InputState>,
    check: Name,
    message: Entity<InputState>,
    choices: Vec<Choice>,
    select: Entity<SelectState<SearchableVec<String>>>,
    chosen: usize,
    /// Commits only the chosen branch has, and only the current one has.
    counts: Option<(u32, u32)>,
    switch_now: bool,
    push: bool,
    /// Enter was pressed while the name was still being checked.
    waiting: bool,
    done: bool,
    _subscriptions: Vec<Subscription>,
}

impl ActionDialog {
    fn new(
        dialog: Dialog,
        state: Entity<AppState>,
        snapshot: &Arc<Snapshot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (choices, chosen) = choices(&dialog, snapshot);
        let labels: Vec<_> = choices.iter().map(|choice| choice.label.clone()).collect();
        let index = IndexPath::default().row(chosen);
        let select = cx.new(|cx| {
            SelectState::new(SearchableVec::new(labels), Some(index), window, cx).searchable(true)
        });
        let old_name = match &dialog {
            Dialog::Rename { branch } => branch.clone(),
            _ => String::new(),
        };
        let name = cx.new(|cx| InputState::new(window, cx).default_value(old_name));
        let message = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&name, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.check_name(window, cx),
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&message, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit(window, cx);
                }
            }),
            cx.subscribe(&select, |this, _, event, cx| {
                let SelectEvent::Confirm(Some(label)) = event else {
                    return;
                };
                let found = this.choices.iter().position(|c| &c.label == label);
                this.chosen = found.unwrap_or(this.chosen);
                this.count(cx);
                cx.notify();
            }),
        ];
        let mut this = ActionDialog {
            dialog,
            state,
            snapshot: snapshot.clone(),
            name,
            check: Name::Empty,
            message,
            choices,
            select,
            chosen,
            counts: None,
            switch_now: true,
            push: false,
            waiting: false,
            done: false,
            _subscriptions: subscriptions,
        };
        this.count(cx);
        this
    }

    fn first_focus(&self, cx: &App) -> Option<FocusHandle> {
        self.asks_for_name()
            .then(|| self.name.read(cx).focus_handle(cx))
    }

    fn asks_for_name(&self) -> bool {
        matches!(
            self.dialog,
            Dialog::NewBranch { .. } | Dialog::NewTag { .. } | Dialog::Rename { .. }
        )
    }

    fn title(&self, snapshot: &Snapshot) -> String {
        let current = snapshot.current_branch().unwrap_or("HEAD");
        match &self.dialog {
            Dialog::NewBranch { .. } => "New branch".into(),
            Dialog::NewTag { .. } => "New tag".into(),
            Dialog::Merge { .. } => format!("Merge into {current}"),
            Dialog::Rebase { .. } => format!("Rebase {current}"),
            Dialog::Rename { branch } => format!("Rename {branch}"),
            Dialog::Upstream { branch } => format!("Upstream of {branch}"),
            Dialog::DeleteBranch { branch, .. } => format!("Delete {branch}?"),
            Dialog::Leave { .. } => "Leave these commits?".into(),
            Dialog::DeleteRemoteBranch { remote, name } => format!("Delete {name} on {remote}?"),
            Dialog::DeleteTag { name, remote: None } => format!("Delete tag {name}?"),
            Dialog::DeleteTag {
                name,
                remote: Some(remote),
            } => format!("Delete tag {name} on {remote}?"),
            Dialog::RunCommand { .. } => "Run this command?".into(),
            Dialog::RemoveWorktree { path, .. } => format!("Remove {}?", folder_name(path)),
            Dialog::ClearWorktrees(_) => "Clear missing worktrees?".into(),
            // These have a dialog of their own.
            Dialog::NewWorktree { .. } | Dialog::MoveWorktree { .. } => String::new(),
        }
    }

    fn check_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().to_string();
        let refs = &self.snapshot.refs;
        let for_tag = matches!(self.dialog, Dialog::NewTag { .. });
        let unchanged = matches!(&self.dialog, Dialog::Rename { branch } if *branch == name);
        self.waiting = false;
        self.check = if name.is_empty() || unchanged {
            Name::Empty
        } else if for_tag && refs.tags.iter().any(|tag| tag.name == name) {
            Name::Bad("A tag with this name already exists.")
        } else if !for_tag && refs.local.iter().any(|branch| branch.name == name) {
            Name::Bad("A branch with this name already exists.")
        } else {
            Name::Checking
        };
        cx.notify();
        let git = self.state.read(cx).git.clone();
        let Some(git) = git.filter(|_| self.check == Name::Checking) else {
            return;
        };
        let checked = name.clone();
        let check = cx.background_spawn(async move {
            match for_tag {
                true => actions::valid_tag_name(&git, &checked),
                false => actions::valid_branch_name(&git, &checked),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let good = check.await;
            this.update_in(cx, |this, window, cx| {
                if this.name.read(cx).value() != name {
                    return;
                }
                this.check = match good {
                    true => Name::Good,
                    false => Name::Bad("Git doesn't allow this name."),
                };
                cx.notify();
                if this.waiting {
                    this.submit(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Counts what a merge or rebase would bring in or move.
    fn count(&mut self, cx: &mut Context<Self>) {
        self.counts = None;
        if !matches!(self.dialog, Dialog::Merge { .. } | Dialog::Rebase { .. }) {
            return;
        }
        let Some((git, choice)) = self.state.read(cx).git.clone().zip(self.choice()) else {
            return;
        };
        let (sha, chosen) = (choice.sha.clone(), self.chosen);
        let count = cx.background_spawn(async move { ahead_behind(&git, &sha, "HEAD") });
        cx.spawn(async move |this, cx| {
            let Ok(counts) = count.await else { return };
            this.update(cx, |this, cx| {
                if this.chosen == chosen {
                    this.counts = Some(counts);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn choice(&self) -> Option<&Choice> {
        self.choices.get(self.chosen)
    }

    fn ready(&self) -> bool {
        if self.asks_for_name() {
            return self.check == Name::Good;
        }
        match (&self.dialog, self.counts) {
            // Nothing to bring in, so nothing to do.
            (Dialog::Merge { .. }, Some((0, _))) => false,
            (Dialog::Rebase { .. }, Some((0, _))) => false,
            (Dialog::Merge { .. } | Dialog::Rebase { .. } | Dialog::Upstream { .. }, _) => {
                self.choice().is_some()
            }
            _ => true,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.waiting = self.check == Name::Checking;
        if self.done || !self.ready() {
            return;
        }
        self.done = true;
        window.close_dialog(cx);
        let state = self.state.clone();
        state.update(cx, |state, cx| self.apply(state, cx));
    }

    fn apply(&self, state: &mut AppState, cx: &mut Context<AppState>) {
        let name = self.name.read(cx).value().to_string();
        let choice = self.choice().map(|choice| choice.name.clone());
        let remote = self.snapshot.publish_to.clone().filter(|_| self.push);
        match self.dialog.clone() {
            Dialog::NewBranch { start } => {
                let (start, switch) = (choice.unwrap_or(start), self.switch_now);
                if switch {
                    let to = Move::Create {
                        name,
                        start,
                        publish: remote,
                    };
                    return state.go_to(to, Vec::new(), cx);
                }
                let made = Selection::Branch(name.clone());
                state.act_and_select(
                    format!("Creating {name}…"),
                    move |git| {
                        let made = actions::create_branch(git, &name, &start, false)?;
                        match remote {
                            Some(remote) => actions::publish(git, &remote, &name),
                            None => Ok(made),
                        }
                    },
                    made,
                    cx,
                );
            }
            Dialog::NewTag { target } => {
                let target = choice.unwrap_or(target);
                let message = self.message.read(cx).value().trim().to_string();
                let message = Some(message).filter(|message| !message.is_empty());
                let made = Selection::Tag(name.clone());
                state.act_and_select(
                    format!("Creating {name}…"),
                    move |git| {
                        let made = actions::create_tag(git, &name, &target, message.as_deref())?;
                        match remote {
                            Some(remote) => actions::push_tag(git, &remote, &name),
                            None => Ok(made),
                        }
                    },
                    made,
                    cx,
                );
            }
            Dialog::Merge { .. } => {
                let Some(from) = choice else { return };
                let label = format!("Merging {from}…");
                state.act(label, move |git| actions::merge(git, &from), cx);
            }
            Dialog::Rebase { .. } => {
                let Some(onto) = choice else { return };
                let label = format!("Rebasing onto {onto}…");
                state.act(label, move |git| actions::rebase(git, &onto), cx);
            }
            Dialog::Rename { branch } => {
                let made = Selection::Branch(name.clone());
                state.act_and_select(
                    format!("Renaming {branch}…"),
                    move |git| actions::rename_branch(git, &branch, &name),
                    made,
                    cx,
                );
            }
            Dialog::Upstream { branch } => {
                let upstream = choice.filter(|name| !name.is_empty());
                state.act(
                    "Changing the upstream…",
                    move |git| actions::set_upstream(git, &branch, upstream.as_deref()),
                    cx,
                );
            }
            Dialog::DeleteBranch { branch, commits } => state.delete_branch(branch, commits, cx),
            Dialog::Leave { to, commits } => state.go_to(to, commits, cx),
            Dialog::DeleteRemoteBranch { remote, name } => {
                let Some(sha) = self.doomed() else { return };
                state.act(
                    format!("Deleting {name} on {remote}…"),
                    move |git| actions::delete_remote_branch(git, &remote, &name, &sha),
                    cx,
                );
            }
            Dialog::DeleteTag { name, remote } => {
                let Some(sha) = self.doomed() else { return };
                state.act(
                    format!("Deleting {name}…"),
                    move |git| match remote {
                        Some(remote) => actions::delete_remote_tag(git, &remote, &name, &sha),
                        None => actions::delete_tag(git, &name, &sha),
                    },
                    cx,
                );
            }
            Dialog::RunCommand { args, .. } => state.run_command(args, cx),
            Dialog::RemoveWorktree { path, loss } => state.remove_worktree(path, Some(loss), cx),
            Dialog::ClearWorktrees(missing) => state.clear_worktrees(Some(missing), cx),
            Dialog::NewWorktree { .. } | Dialog::MoveWorktree { .. } => {}
        }
    }

    /// What the remote branch or tag to delete was when the question came up.
    fn doomed(&self) -> Option<String> {
        let refs = &self.snapshot.refs;
        match &self.dialog {
            Dialog::DeleteRemoteBranch { remote, name } => {
                let mut all = refs.remote.iter();
                let found = all.find(|it| &it.remote == remote && &it.name == name)?;
                Some(found.sha.clone())
            }
            Dialog::DeleteTag { name, .. } => {
                let found = refs.tags.iter().find(|tag| &tag.name == name)?;
                Some(found.sha.clone())
            }
            _ => None,
        }
    }

    /// What will happen, in words.
    fn text(&self) -> Option<String> {
        let current = self.snapshot.current_branch().unwrap_or("HEAD");
        let choice = self.choice().map(|choice| choice.label.as_str());
        Some(match &self.dialog {
            Dialog::Merge { .. } => match (self.counts?, choice?) {
                ((0, _), from) => format!("{current} already has everything from {from}."),
                ((count, _), from) => format!("Brings in {} from {from}.", commits(count)),
            },
            Dialog::Rebase { .. } => match (self.counts?, choice?) {
                ((0, _), onto) => format!("{current} already has everything from {onto}."),
                ((_, 0), onto) => {
                    format!("{current} has no commits of its own, so it moves forward to {onto}.")
                }
                ((_, own), onto) => {
                    let own = commits(own);
                    format!("Puts {own} on top of {onto} again, with new hashes.")
                }
            },
            Dialog::Rename { branch } => {
                let mut all = self.snapshot.refs.local.iter();
                let upstream = all.find(|b| &b.name == branch)?.upstream.as_ref()?;
                format!("{upstream} keeps its name.")
            }
            Dialog::DeleteBranch { commits: lost, .. } => {
                let (exist, they) = match lost.len() {
                    1 => ("exists", "It isn't"),
                    _ => ("exist", "They aren't"),
                };
                let count = commits(lost.len() as u32);
                format!(
                    "This branch has {count} that {exist} nowhere else. {they} merged or published."
                )
            }
            Dialog::Leave { to, commits: left } => {
                let (count, they) = match left.len() {
                    1 => ("1 commit is".to_string(), "it is"),
                    count => (format!("{count} commits are"), "they are"),
                };
                format!(
                    "{count} on no branch or tag. After switching to {}, {they} hard to find again.",
                    to.branch()
                )
            }
            Dialog::DeleteRemoteBranch { remote, .. } => {
                format!("This removes the branch from {remote} for everyone who uses it.")
            }
            Dialog::DeleteTag { remote: None, .. } => {
                "This removes the tag here. A pushed tag stays on the remote.".into()
            }
            Dialog::DeleteTag {
                remote: Some(remote),
                ..
            } => format!("This removes the tag from {remote} for everyone who uses it."),
            Dialog::RunCommand { reason, .. } => reason.clone(),
            Dialog::RemoveWorktree { path, loss } => {
                let tree = self.snapshot.worktree(path);
                let branch = tree.and_then(|tree| tree.branch.as_ref());
                let mut text = format!("This deletes {}.", path.display());
                if let Some(branch) = branch {
                    text += &format!(" The branch {branch} and its commits stay.");
                }
                match loss.files.len() {
                    0 => {}
                    1 => text += " 1 file with uncommitted changes would be lost.",
                    count => {
                        text += &format!(" {count} files with uncommitted changes would be lost.")
                    }
                }
                text + &lost_commits(&loss.commits)
            }
            Dialog::ClearWorktrees(missing) => {
                let text = "Git still lists these worktrees, but their folders are gone. \
                            Branches and their commits stay.";
                text.to_string() + &lost_commits(&missing.commits)
            }
            Dialog::NewBranch { .. }
            | Dialog::NewTag { .. }
            | Dialog::Upstream { .. }
            | Dialog::NewWorktree { .. }
            | Dialog::MoveWorktree { .. } => {
                return None;
            }
        })
    }

    fn hint(&self) -> Option<&'static str> {
        match &self.dialog {
            Dialog::Merge { .. } => Some(
                "If files conflict, the resolver opens. You can abort from there and nothing is lost.",
            ),
            Dialog::Rebase { .. } => {
                let mut all = self.snapshot.refs.local.iter();
                let published = all.any(|branch| branch.current && branch.upstream.is_some());
                Some(match published {
                    true => {
                        "This branch is already published. After a rebase, git refuses a normal \
                         push of it."
                    }
                    false => {
                        "If files conflict, the resolver opens. You can abort from there and \
                         nothing is lost."
                    }
                })
            }
            Dialog::Leave { .. } => {
                Some("To keep them, cancel and create a branch at the current commit first.")
            }
            Dialog::RemoveWorktree { .. } => {
                Some("Files that git ignores, such as build results, are deleted too.")
            }
            Dialog::ClearWorktrees(_) => {
                Some("If one is on a drive that isn't connected, cancel and connect it first.")
            }
            _ => None,
        }
    }

    fn command(&self) -> Option<String> {
        let choice = self.choice().map(|choice| choice.name.as_str());
        Some(match &self.dialog {
            Dialog::Merge { .. } => format!("git merge {}", choice?),
            Dialog::Rebase { .. } => format!("git rebase {}", choice?),
            Dialog::DeleteBranch { branch, .. } => format!("git branch -D {branch}"),
            Dialog::DeleteRemoteBranch { remote, name } => {
                let full = format!("refs/heads/{name}");
                self.remote_delete(remote, &full)?
            }
            Dialog::DeleteTag { name, remote: None } => format!("git tag -d {name}"),
            Dialog::DeleteTag {
                name,
                remote: Some(remote),
            } => self.remote_delete(remote, &format!("refs/tags/{name}"))?,
            Dialog::RunCommand { args, .. } => command_line(args),
            Dialog::RemoveWorktree { path, loss } => {
                let mut args = vec!["worktree".to_string(), "remove".into()];
                if !loss.files.is_empty() {
                    args.push("--force".into());
                }
                args.push(path.display().to_string());
                command_line(&args)
            }
            Dialog::ClearWorktrees(_) => "git worktree prune".into(),
            _ => return None,
        })
    }

    fn remote_delete(&self, remote: &str, full: &str) -> Option<String> {
        let sha = self.doomed()?;
        let lease = format!("--force-with-lease={full}:{}", short(&sha));
        Some(format!("git push {lease} {remote} --delete {full}"))
    }

    fn button(&self) -> (String, bool) {
        match &self.dialog {
            Dialog::NewBranch { .. } => ("Create branch".into(), false),
            Dialog::NewTag { .. } => ("Create tag".into(), false),
            Dialog::Merge { .. } => ("Merge".into(), false),
            Dialog::Rebase { .. } => ("Rebase".into(), false),
            Dialog::Rename { .. } => ("Rename branch".into(), false),
            Dialog::Upstream { .. } => ("Set upstream".into(), false),
            Dialog::DeleteBranch { .. } => ("Delete branch".into(), true),
            Dialog::Leave { .. } => ("Switch anyway".into(), true),
            Dialog::DeleteRemoteBranch { remote, .. } => (format!("Delete on {remote}"), true),
            Dialog::DeleteTag { remote: None, .. } => ("Delete tag".into(), true),
            Dialog::DeleteTag {
                remote: Some(remote),
                ..
            } => (format!("Delete on {remote}"), true),
            Dialog::RunCommand { .. } => ("Run command".into(), true),
            Dialog::RemoveWorktree { loss, .. } => match *loss == Loss::default() {
                true => ("Remove worktree".into(), true),
                false => ("Remove and lose changes".into(), true),
            },
            Dialog::ClearWorktrees(missing) => match missing.commits.is_empty() {
                true => ("Clear worktrees".into(), true),
                false => ("Clear and lose commits".into(), true),
            },
            Dialog::NewWorktree { .. } | Dialog::MoveWorktree { .. } => (String::new(), false),
        }
    }

    /// What the dialog lists line by line.
    fn listed(&self) -> Vec<String> {
        let (mut lines, commits) = match &self.dialog {
            Dialog::DeleteBranch { commits, .. } | Dialog::Leave { commits, .. } => {
                (Vec::new(), commits)
            }
            Dialog::RemoveWorktree { loss, .. } => (loss.files.clone(), &loss.commits),
            Dialog::ClearWorktrees(missing) => {
                let paths = missing.paths.iter();
                let paths = paths.map(|path| path.display().to_string());
                (paths.collect(), &missing.commits)
            }
            _ => return Vec::new(),
        };
        let commits = commits.iter();
        lines.extend(commits.map(|(sha, subject)| format!("{sha} {subject}")));
        if lines.len() > LISTED {
            let more = lines.len() - LISTED;
            lines.truncate(LISTED);
            lines.push(format!("and {more} more"));
        }
        lines
    }
}

fn lost_commits(lost: &Commits) -> String {
    match lost.len() {
        0 => String::new(),
        1 => " 1 commit on no branch or tag would be lost.".into(),
        count => format!(" {count} commits on no branch or tag would be lost."),
    }
}

pub(super) fn commits(count: u32) -> String {
    match count {
        1 => "1 commit".into(),
        count => format!("{count} commits"),
    }
}

/// What the dialog's list offers, and what it starts on.
pub(super) fn choices(dialog: &Dialog, snapshot: &Snapshot) -> (Vec<Choice>, usize) {
    let refs = &snapshot.refs;
    let choice = |label: String, name: String, sha: &str| Choice {
        label,
        name,
        sha: sha.to_string(),
    };
    let remotes = || {
        refs.remote.iter().map(|branch| {
            let name = format!("{}/{}", branch.remote, branch.name);
            choice(name.clone(), name, &branch.sha)
        })
    };
    match dialog {
        Dialog::NewBranch { start: wanted } | Dialog::NewTag { target: wanted } => {
            let mut all = Vec::new();
            if let Some(commit) = snapshot.commit(wanted) {
                let label = format!("{} {}", short(&commit.sha), commit.subject);
                all.push(choice(label, commit.sha.clone(), &commit.sha));
            }
            all.extend(refs.local.iter().map(|branch| {
                let full = format!("refs/heads/{}", branch.name);
                choice(branch.name.clone(), full, &branch.sha)
            }));
            all.extend(remotes().map(|remote| Choice {
                name: format!("refs/remotes/{}", remote.name),
                ..remote
            }));
            all.extend(refs.tags.iter().map(|tag| {
                let full = format!("refs/tags/{}", tag.name);
                choice(format!("{} (tag)", tag.name), full, &tag.commit)
            }));
            let chosen = all.iter().position(|choice| &choice.name == wanted);
            (all, chosen.unwrap_or(0))
        }
        Dialog::Merge { from: wanted } | Dialog::Rebase { onto: wanted } => {
            let local = refs.local.iter().filter(|branch| !branch.current);
            let local = local.map(|b| choice(b.name.clone(), b.name.clone(), &b.sha));
            let all: Vec<_> = local.chain(remotes()).collect();
            let main = refs.main.as_ref().map(|main| main.name.clone());
            let wanted = wanted.clone().or(main);
            let find = |choice: &Choice| Some(&choice.name) == wanted.as_ref();
            let chosen = all.iter().position(find);
            (all, chosen.unwrap_or(0))
        }
        Dialog::Upstream { branch } => {
            let mut all = vec![choice("None".into(), String::new(), "")];
            all.extend(remotes());
            let upstream = refs.local.iter().find(|b| &b.name == branch);
            let upstream = upstream.and_then(|b| b.upstream.clone());
            let same = refs.remote.iter().find(|remote| &remote.name == branch);
            let same = same.map(|remote| format!("{}/{}", remote.remote, remote.name));
            let wanted = upstream.or(same);
            let chosen = wanted.and_then(|name| all.iter().position(|c| c.name == name));
            let first = usize::from(all.len() > 1);
            (all, chosen.unwrap_or(first))
        }
        _ => (Vec::new(), 0),
    }
}

impl Render for ActionDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let list_label = match self.dialog {
            Dialog::NewBranch { .. } => Some("Start from"),
            Dialog::NewTag { .. } => Some("At commit"),
            Dialog::Merge { .. } => Some("Branch to merge"),
            Dialog::Rebase { .. } => Some("Rebase onto"),
            Dialog::Upstream { .. } => Some("Remote branch"),
            _ => None,
        };
        let publish_to = self.snapshot.publish_to.clone();
        let (new_branch, new_tag) = (
            matches!(self.dialog, Dialog::NewBranch { .. }),
            matches!(self.dialog, Dialog::NewTag { .. }),
        );
        let lines = self.listed();
        let (button, danger) = self.button();

        v_flex()
            .gap(px(16.))
            .text_size(px(13.5))
            .line_height(px(21.))
            .when(self.asks_for_name(), |view| {
                view.child(
                    field(
                        "Name",
                        Input::new(&self.name)
                            .id("name")
                            .aria_label("Name")
                            .into_any_element(),
                        cx,
                    )
                    .when_some(
                        match self.check {
                            Name::Bad(problem) => Some(problem),
                            _ => None,
                        },
                        |view, problem| {
                            view.child(
                                labelled("name-problem", problem.into()).text_color(palette.danger),
                            )
                        },
                    ),
                )
            })
            .when_some(list_label, |view, label| {
                view.child(field(
                    label,
                    Select::new(&self.select)
                        .id("choice")
                        .accessibility_label(label)
                        .into_any_element(),
                    cx,
                ))
            })
            .when(new_tag, |view| {
                view.child(field(
                    "Message (leave empty for a plain tag)",
                    Input::new(&self.message)
                        .id("message")
                        .aria_label("Message")
                        .into_any_element(),
                    cx,
                ))
            })
            .when(new_branch, |view| {
                view.child(
                    Checkbox::new("switch-now")
                        .label("Switch to it now")
                        .checked(self.switch_now)
                        .on_click(cx.listener(|this, checked, _, cx| {
                            this.switch_now = *checked;
                            cx.notify();
                        })),
                )
            })
            .when_some(
                publish_to.filter(|_| new_branch || new_tag),
                |view, remote| {
                    let (id, label) = match new_tag {
                        true => ("push-tag", format!("Push the tag to {remote}")),
                        false => ("publish", format!("Publish to {remote}")),
                    };
                    view.child(Checkbox::new(id).label(label).checked(self.push).on_click(
                        cx.listener(|this, checked, _, cx| {
                            this.push = *checked;
                            cx.notify();
                        }),
                    ))
                },
            )
            .when_some(self.text(), |view, text| {
                view.child(labelled("dialog-text", text))
            })
            .when(!lines.is_empty(), |view| {
                view.child(
                    v_flex()
                        .id("dialog-list")
                        .role(Role::List)
                        .aria_label(lines.join("\n"))
                        .test_support()
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(palette.line)
                        .children(lines.into_iter().map(|line| div().truncate().child(line))),
                )
            })
            .when_some(self.command(), |view, command| {
                view.child(
                    labelled("dialog-command", command)
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(6.))
                        .bg(palette.raised)
                        .font_family(MONO)
                        .text_size(px(13.)),
                )
            })
            .when_some(self.hint(), |view, hint| {
                view.child(div().text_color(palette.muted).child(hint))
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(10.))
                    .child(cancel_button())
                    .child(
                        Button::new("submit")
                            .label(button)
                            .map(|button| match danger {
                                true => button.danger(),
                                false => button.primary(),
                            })
                            .disabled(!self.ready())
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}
