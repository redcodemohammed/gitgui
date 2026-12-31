//! What can be done with each branch, tag and commit. Menus, the details
//! panel and shortcuts all come from the one list here.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::dialogs::{self, Dialog};
use super::gitea::{bases, open_new_pull};
use super::theme::{ghost, icon, palette};
use super::window::{MainWindow, short};
use super::worktrees::folder_name;
use crate::app::{Access, AppState, Move, Selection, Snapshot};
use crate::git::{Track, actions, worktree};

#[derive(Clone, Debug)]
pub(super) enum Act {
    Switch(String),
    /// Remote, then branch.
    Track(String, String),
    DeleteBranch(String),
    /// Remote, then tag.
    PushTag(String, String),
    Open(Dialog),
    OpenUrl(String),
    /// A pull request from this branch.
    NewPull(Selection),
    OpenWorktree(PathBuf),
    RemoveWorktree(PathBuf),
    LockWorktree(PathBuf),
    UnlockWorktree(PathBuf),
    ClearWorktrees,
}

#[derive(Clone, Debug)]
pub(super) struct Item {
    id: &'static str,
    icon: IconName,
    pub(super) label: String,
    /// Shown beside it, and what the shortcut looks for.
    pub(super) key: &'static str,
    danger: bool,
    /// Why it can't be used now.
    pub(super) blocked: Option<&'static str>,
    pub(super) act: Act,
}

impl Item {
    fn new(id: &'static str, icon: IconName, label: impl Into<String>, act: Act) -> Item {
        Item {
            id,
            icon,
            label: label.into(),
            key: "",
            danger: false,
            blocked: None,
            act,
        }
    }

    fn key(mut self, key: &'static str) -> Item {
        self.key = key;
        self
    }

    fn danger(mut self) -> Item {
        self.danger = true;
        self
    }

    fn blocked_when(mut self, blocked: bool, why: &'static str) -> Item {
        if blocked && self.blocked.is_none() {
            self.blocked = Some(why);
        }
        self
    }
}

/// Everything that can be done with the selection, in groups.
pub(super) fn items(state: &AppState, selection: &Selection) -> Vec<Vec<Item>> {
    let Some(snapshot) = state.snapshot.as_deref() else {
        return Vec::new();
    };
    let mut groups = match selection {
        Selection::Branch(name) => branch_items(snapshot, name),
        Selection::Remote(remote, name) => remote_items(snapshot, remote, name),
        Selection::Tag(name) => tag_items(snapshot, name),
        Selection::Commit(sha) => vec![vec![
            Item::new(
                "branch-here",
                IconName::GitBranch,
                "Branch here",
                Act::Open(Dialog::NewBranch { start: sha.clone() }),
            )
            .key("N"),
            Item::new(
                "tag-here",
                IconName::Tag,
                "Tag here",
                Act::Open(Dialog::NewTag {
                    target: sha.clone(),
                }),
            ),
            worktree_item(None, sha.clone()),
        ]],
        Selection::Worktree(path) => worktree_items(snapshot, path),
    };
    // After what is done with branches here, before renaming and deleting.
    if let Some(item) = pull_item(state, snapshot, selection) {
        groups.insert(groups.len() - 1, vec![item]);
    }
    if state.busy.is_some() {
        for item in groups.iter_mut().flatten() {
            item.blocked = Some("Another change is still running");
        }
    }
    groups
}

fn pull_item(state: &AppState, snapshot: &Snapshot, selection: &Selection) -> Option<Item> {
    let gitea = state.gitea.as_ref()?;
    let on_server = match selection {
        Selection::Branch(name) => gitea.name_there(snapshot, name).is_some(),
        Selection::Remote(remote, _) => *remote == gitea.remote,
        _ => false,
    };
    if !on_server {
        return None;
    }
    let id = "do:pull-request";
    let item = match gitea.pulls_from(snapshot, selection).first() {
        Some(pull) => Item::new(
            id,
            IconName::ExternalLink,
            format!("Open pull request {}", pull.number),
            Act::OpenUrl(pull.url.clone()),
        )
        .blocked_when(pull.url.is_empty(), "Gitea gave no address for it"),
        None => Item::new(
            id,
            IconName::GitPullRequest,
            "New pull request…",
            Act::NewPull(selection.clone()),
        )
        .blocked_when(
            !matches!(state.gitea_access(), Access::Ready(_)),
            "Gitea isn't connected",
        )
        .blocked_when(
            bases(state, snapshot, selection).is_empty(),
            "There is no other branch on the server",
        ),
    };
    Some(item.key("P"))
}

const NO_BRANCH: &str = "Switch to a branch first";

/// Makes this branch the current one here, or shows where it already is.
fn switch_item(snapshot: &Snapshot, name: &str) -> Item {
    let (id, key) = ("do:switch", "↵");
    let item = match snapshot.used_in(name) {
        Some(tree) => Item::new(
            id,
            IconName::FolderOpen,
            "Open worktree",
            Act::OpenWorktree(tree.path.clone()),
        )
        .blocked_when(
            tree.gone,
            "Its folder is missing. Clear it under Worktrees.",
        ),
        None => Item::new(
            id,
            IconName::ArrowRightLeft,
            "Switch to branch",
            Act::Switch(name.into()),
        ),
    };
    item.key(key)
}

/// A new folder for this branch, or for a new one that starts there.
fn worktree_item(branch: Option<String>, start: String) -> Item {
    Item::new(
        "do:worktree",
        IconName::FolderPlus,
        "New worktree…",
        Act::Open(Dialog::NewWorktree { branch, start }),
    )
    .key("W")
}

fn worktree_items(snapshot: &Snapshot, path: &Path) -> Vec<Vec<Item>> {
    let Some(tree) = snapshot.worktree(path) else {
        return Vec::new();
    };
    let path = || path.to_path_buf();
    let mut first = Vec::new();
    if !tree.current {
        first.push(
            Item::new(
                "do:open",
                IconName::FolderOpen,
                "Open worktree",
                Act::OpenWorktree(path()),
            )
            .key("↵")
            .blocked_when(tree.gone, "Its folder is missing"),
        );
    }
    if !tree.sha.is_empty() {
        let start = match &tree.branch {
            Some(name) => format!("refs/heads/{name}"),
            None => tree.sha.clone(),
        };
        first.push(worktree_item(None, start));
    }
    // Git never moves, locks or removes this one.
    if tree.main {
        return vec![first];
    }
    let locked = tree.locked.is_some();
    let lock = match locked {
        true => Item::new(
            "do:lock",
            IconName::LockOpen,
            "Unlock",
            Act::UnlockWorktree(path()),
        ),
        false => Item::new("do:lock", IconName::Lock, "Lock", Act::LockWorktree(path())),
    };
    let last = match tree.gone {
        true => Item::new(
            "do:clear",
            IconName::Trash,
            "Clear missing worktrees…",
            Act::ClearWorktrees,
        ),
        false => Item::new(
            "do:remove",
            IconName::Trash,
            "Remove…",
            Act::RemoveWorktree(path()),
        ),
    };
    let keep = |item: Item| {
        item.blocked_when(tree.current, "Open another worktree first")
            .blocked_when(locked, "Unlock it first")
    };
    let mut middle = Vec::new();
    if !tree.gone {
        middle.push(keep(Item::new(
            "do:move",
            IconName::FolderInput,
            "Move folder…",
            Act::Open(Dialog::MoveWorktree { path: path() }),
        )));
    }
    middle.push(lock);
    vec![first, middle, vec![keep(last.key("Del").danger())]]
}

fn branch_items(snapshot: &Snapshot, name: &str) -> Vec<Vec<Item>> {
    let refs = &snapshot.refs;
    let Some(branch) = refs.local.iter().find(|branch| branch.name == name) else {
        return Vec::new();
    };
    let full = format!("refs/heads/{name}");
    let detached = snapshot.current_branch().is_none();
    let alone = refs.local.len() + refs.remote.len() < 2;

    let mut first = Vec::new();
    if !branch.current {
        first.push(switch_item(snapshot, name));
    }
    let used = snapshot.used_in(name).is_some();
    let free = !branch.current && !used;
    first.push(
        Item::new(
            "do:branch",
            IconName::Plus,
            "New branch from here…",
            Act::Open(Dialog::NewBranch {
                start: full.clone(),
            }),
        )
        .key("N"),
    );
    first.push(worktree_item(free.then(|| name.into()), full));
    let (merge, rebase, from) = match branch.current {
        true => ("Merge another branch in…", "Rebase onto…", None),
        false => (
            "Merge into current…",
            "Rebase current onto this…",
            Some(name.to_string()),
        ),
    };
    let combine = combine_items(merge, rebase, from, detached, alone);

    let mut last = vec![
        Item::new(
            "do:rename",
            IconName::Pencil,
            "Rename…",
            Act::Open(Dialog::Rename {
                branch: name.into(),
            }),
        )
        .key("F2"),
        Item::new(
            "do:upstream",
            IconName::Link,
            "Change upstream…",
            Act::Open(Dialog::Upstream {
                branch: name.into(),
            }),
        )
        .key("U")
        .blocked_when(
            refs.remote.is_empty() && branch.upstream.is_none(),
            "There are no remote branches",
        ),
        Item::new(
            "do:delete",
            IconName::Trash,
            "Delete…",
            Act::DeleteBranch(name.into()),
        )
        .key("Del")
        .danger()
        .blocked_when(branch.current, "Switch to another branch first")
        .blocked_when(used, "Another worktree has it checked out"),
    ];
    let upstream = branch.upstream.as_deref();
    let published = refs
        .remote
        .iter()
        .find(|remote| upstream == Some(&format!("{}/{}", remote.remote, remote.name)));
    if let Some(remote) = published {
        last.push(delete_remote_item(&remote.remote, &remote.name));
    }
    vec![first, combine, last]
}

fn combine_items(
    merge: &str,
    rebase: &str,
    from: Option<String>,
    detached: bool,
    alone: bool,
) -> Vec<Item> {
    let merge = Item::new(
        "do:merge",
        IconName::GitMerge,
        merge,
        Act::Open(Dialog::Merge { from: from.clone() }),
    )
    .key("M");
    let rebase = Item::new(
        "do:rebase",
        IconName::GitPullRequestArrow,
        rebase,
        Act::Open(Dialog::Rebase { onto: from }),
    )
    .key("R");
    [merge, rebase]
        .map(|item| {
            item.blocked_when(detached, NO_BRANCH)
                .blocked_when(alone, "There is no other branch")
        })
        .into()
}

fn delete_remote_item(remote: &str, name: &str) -> Item {
    Item::new(
        "do:delete-remote",
        IconName::Trash,
        format!("Delete on {remote}…"),
        Act::Open(Dialog::DeleteRemoteBranch {
            remote: remote.into(),
            name: name.into(),
        }),
    )
    .danger()
}

fn remote_items(snapshot: &Snapshot, remote: &str, name: &str) -> Vec<Vec<Item>> {
    let exists = snapshot.refs.local.iter().any(|b| b.name == name);
    let switch = match exists {
        true => switch_item(snapshot, name),
        false => Item::new(
            "do:switch",
            IconName::ArrowRightLeft,
            "Switch to branch",
            Act::Track(remote.into(), name.into()),
        )
        .key("↵"),
    };
    vec![
        vec![
            switch,
            Item::new(
                "do:branch",
                IconName::Plus,
                "New branch from here…",
                Act::Open(Dialog::NewBranch {
                    start: format!("refs/remotes/{remote}/{name}"),
                }),
            )
            .key("N"),
            worktree_item(None, format!("refs/remotes/{remote}/{name}")),
        ],
        combine_items(
            "Merge into current…",
            "Rebase current onto this…",
            Some(format!("{remote}/{name}")),
            snapshot.current_branch().is_none(),
            false,
        ),
        vec![delete_remote_item(remote, name).key("Del")],
    ]
}

fn tag_items(snapshot: &Snapshot, name: &str) -> Vec<Vec<Item>> {
    let mut last = vec![
        Item::new(
            "do:delete",
            IconName::Trash,
            "Delete…",
            Act::Open(Dialog::DeleteTag {
                name: name.into(),
                remote: None,
            }),
        )
        .key("Del")
        .danger(),
    ];
    let mut first = vec![
        Item::new(
            "do:branch",
            IconName::Plus,
            "New branch from here…",
            Act::Open(Dialog::NewBranch {
                start: format!("refs/tags/{name}"),
            }),
        )
        .key("N"),
        worktree_item(None, format!("refs/tags/{name}")),
    ];
    if let Some(remote) = &snapshot.publish_to {
        first.push(Item::new(
            "do:push-tag",
            IconName::ArrowUp,
            format!("Push tag to {remote}"),
            Act::PushTag(remote.clone(), name.into()),
        ));
        last.push(
            Item::new(
                "do:delete-remote",
                IconName::Trash,
                format!("Delete on {remote}…"),
                Act::Open(Dialog::DeleteTag {
                    name: name.into(),
                    remote: Some(remote.clone()),
                }),
            )
            .danger(),
        );
    }
    vec![first, last]
}

impl MainWindow {
    pub(super) fn run(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.clone();
        match act {
            Act::Switch(name) => self.switch_to(name, window, cx),
            Act::Track(remote, name) => state.update(cx, |state, cx| {
                state.go_to(Move::Track { remote, name }, Vec::new(), cx);
            }),
            Act::DeleteBranch(name) => state.update(cx, |state, cx| {
                state.delete_branch(name, Vec::new(), cx);
            }),
            Act::PushTag(remote, name) => state.update(cx, |state, cx| {
                state.act(
                    format!("Pushing {name}…"),
                    move |git| actions::push_tag(git, &remote, &name),
                    cx,
                );
            }),
            Act::Open(dialog) => dialogs::open(dialog, state, window, cx),
            Act::OpenUrl(url) => cx.open_url(&url),
            Act::NewPull(selection) => open_new_pull(selection, state, window, cx),
            Act::OpenWorktree(path) => self.open_repository(path, window, cx),
            Act::RemoveWorktree(path) => state.update(cx, |state, cx| {
                state.remove_worktree(path, None, cx);
            }),
            Act::LockWorktree(path) => state.update(cx, |state, cx| {
                let lock = move |git: &_| worktree::lock(git, &path);
                state.act("Locking the worktree…", lock, cx);
            }),
            Act::UnlockWorktree(path) => state.update(cx, |state, cx| {
                let unlock = move |git: &_| worktree::unlock(git, &path);
                state.act("Unlocking the worktree…", unlock, cx);
            }),
            Act::ClearWorktrees => state.update(cx, |state, cx| {
                state.clear_worktrees(None, cx);
            }),
        }
    }

    /// Checks out a branch, or shows the worktree that already has it.
    pub(super) fn switch_to(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = self.state.read(cx).snapshot.as_ref();
        let used = snapshot.and_then(|now| now.used_in(&name));
        if let Some(path) = used.filter(|tree| !tree.gone).map(|tree| tree.path.clone()) {
            return self.open_repository(path, window, cx);
        }
        self.state.update(cx, |state, cx| {
            state.go_to(Move::Switch(name), Vec::new(), cx);
        });
    }

    /// Runs what the selection offers under this key, if it can be used now.
    pub(super) fn shortcut(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        // The resolver hides what would be acted on.
        let Some(selection) = state.selection.as_ref().filter(|_| !state.stopped()) else {
            return;
        };
        let mut items = items(state, selection).into_iter().flatten();
        let found = items.find(|item| item.key == key && item.blocked.is_none());
        if let Some(item) = found {
            self.run(item.act, window, cx);
        }
    }

    /// The right-click menu of a branch, tag or commit.
    pub(super) fn menu_for(
        &self,
        selection: Selection,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let this = cx.entity();
        move |mut menu, _, cx| {
            let title = match &selection {
                Selection::Commit(sha) => short(sha).to_string(),
                Selection::Branch(name) | Selection::Tag(name) => name.clone(),
                Selection::Remote(remote, name) => format!("{remote}/{name}"),
                Selection::Worktree(path) => folder_name(path),
            };
            menu = menu.label(title);
            let groups = items(this.read(cx).state.read(cx), &selection);
            for (ix, group) in groups.into_iter().enumerate() {
                if ix > 0 {
                    menu = menu.separator();
                }
                for item in group {
                    let this = this.clone();
                    let (label, act) = (item.label.clone(), item.act.clone());
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .icon(item.icon)
                            .when(item.danger, |entry| entry.danger())
                            .disabled(item.blocked.is_some())
                            .on_click(move |_, window, cx| {
                                let act = act.clone();
                                this.update(cx, |this, cx| this.run(act, window, cx));
                            }),
                    );
                }
            }
            menu
        }
    }

    /// The same actions as rows of the details panel.
    pub(super) fn action_rows(
        &self,
        selection: &Selection,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = palette(cx);
        let groups = items(self.state.read(cx), selection);
        v_flex()
            .mx(px(-10.))
            .children(groups.into_iter().flatten().map(|item| {
                let color = match item.danger {
                    true => palette.danger,
                    false => palette.text,
                };
                let act = item.act;
                Button::new(item.id)
                    .ghost()
                    .h(px(32.))
                    .w_full()
                    .px(px(10.))
                    .accessibility_label(item.label.clone())
                    .disabled(item.blocked.is_some())
                    .when_some(item.blocked, |button, why| button.tooltip(why))
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(10.))
                            .font_normal()
                            .text_size(px(13.5))
                            .when(item.blocked.is_none(), |row| row.text_color(color))
                            .child(icon(
                                item.icon,
                                match item.danger {
                                    true => palette.danger,
                                    false => palette.muted,
                                },
                            ))
                            .child(div().flex_1().text_left().child(item.label))
                            .when(!item.key.is_empty(), |row| row.child(Kbd::label(item.key))),
                    )
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.run(act.clone(), window, cx)),
                    )
            }))
    }

    pub(super) fn sync_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let busy = state.busy.is_some();
        let snapshot = state.snapshot.clone();
        let snapshot = snapshot.expect("a repository is open");
        let branch = snapshot.refs.local.iter().find(|branch| branch.current);
        let no_remote = snapshot.refs.remotes.is_empty();
        let track = branch.map(|branch| branch.track);
        let ahead = match track {
            Some(Track::Diverged { ahead, .. }) => ahead,
            _ => 0,
        };
        // A branch whose upstream is gone is published again.
        let follows = matches!(track, Some(Track::InSync | Track::Diverged { .. }));

        let no_upstream = match branch {
            None => Some(NO_BRANCH),
            Some(_) if !follows => Some("This branch has no upstream yet"),
            Some(_) => None,
        };
        let why_not_push = match (branch, &snapshot.publish_to) {
            (None, _) => Some("Switch to a branch with commits first"),
            _ if follows => None,
            (_, None) if no_remote => Some("This repository has no remote"),
            (_, None) => Some("There are several remotes. Choose an upstream first."),
            (_, Some(_)) => None,
        };
        let push_label = match (follows, ahead) {
            (true, 0) => "Push".to_string(),
            (true, count) => format!("Push {count}"),
            (false, _) if branch.is_none() => "Push".to_string(),
            (false, _) => "Publish".to_string(),
        };
        let push = Button::new("push")
            .icon(IconName::ArrowUp)
            .label(push_label)
            .map(
                |button| match ahead > 0 || !follows && why_not_push.is_none() {
                    true => button.primary(),
                    false => button.ghost(),
                },
            )
            .disabled(busy || why_not_push.is_some())
            .tooltip(match (why_not_push, &snapshot.publish_to) {
                (Some(why), _) => why.to_string(),
                (None, Some(remote)) if !follows => format!("Push this branch to {remote}"),
                _ => "Push this branch".to_string(),
            })
            .on_click({
                let publish = snapshot.publish_to.clone().filter(|_| !follows);
                let publish = publish.zip(branch.map(|branch| branch.name.clone()));
                cx.listener(move |this, _, _, cx| {
                    let publish = publish.clone();
                    this.state.update(cx, |state, cx| match publish {
                        Some((remote, branch)) => state.act(
                            format!("Publishing {branch}…"),
                            move |git| actions::publish(git, &remote, &branch),
                            cx,
                        ),
                        None => state.act("Pushing…", actions::push, cx),
                    });
                })
            });

        h_flex()
            .gap(px(5.))
            .child(
                ghost("refresh", IconName::RefreshCw, "Refresh")
                    .disabled(busy)
                    .tooltip("Read the repository again (Ctrl+R)")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| state.refresh(cx));
                    })),
            )
            .child(
                ghost("fetch", IconName::CloudDownload, "Fetch")
                    .disabled(busy || no_remote)
                    .tooltip(match no_remote {
                        true => "This repository has no remote",
                        false => "Get new commits without changing your branches",
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        let fetch = actions::fetch;
                        this.state
                            .update(cx, |state, cx| state.act("Fetching…", fetch, cx));
                    })),
            )
            .child(
                ghost("pull", IconName::ArrowDown, "Pull")
                    .disabled(busy || no_upstream.is_some())
                    .tooltip(no_upstream.unwrap_or("Bring the upstream's commits into this branch"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let pull = actions::pull;
                        this.state
                            .update(cx, |state, cx| state.act("Pulling…", pull, cx));
                    })),
            )
            .child(push)
    }
}
