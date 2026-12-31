//! Branches and tags, with a filter.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::actions::Act;
use super::dialogs::Dialog;
use super::gitea::pull_mark;
use super::theme::{ITEM, age, icon, narrow, now, palette};
use super::window::MainWindow;
use super::worktrees::folder_name;
use crate::app::{Selection, Snapshot};
use crate::git::{Branch, Head, Track};

const TITLE: Pixels = px(32.);
const GAP: Pixels = px(14.);

/// A button that adds something to a section: its id, label and question.
type Add = Option<(&'static str, &'static str, Dialog)>;

/// A line of the sidebar. Numbers are places in the lists of the snapshot.
enum Row {
    Title {
        title: String,
        count: usize,
        first: bool,
        add: Add,
    },
    Local(usize),
    Worktree(usize),
    Remote(usize),
    Tag(usize),
}

impl Row {
    fn height(&self) -> Pixels {
        match self {
            Row::Title { first: true, .. } => TITLE,
            Row::Title { .. } => TITLE + GAP,
            _ => ITEM,
        }
    }
}

impl MainWindow {
    pub(super) fn sidebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let state = self.state.read(cx);
        let snapshot = state.snapshot.clone().expect("a repository is open");
        let wanted = self.filter.read(cx).value().trim().to_lowercase();
        let matches = |name: &str| name.to_lowercase().contains(&wanted);
        let now = now();
        let refs = &snapshot.refs;

        // New branches and tags start at what is checked out.
        let head = match &snapshot.status.head {
            Head::Branch(name) => Some(format!("refs/heads/{name}")),
            Head::Detached(sha) => Some(sha.clone()),
            Head::Unborn(_) => None,
        };
        let new_branch = head.clone().map(|start| {
            let dialog = Dialog::NewBranch { start };
            ("new-branch", "New branch", dialog)
        });
        let new_worktree = head.clone().map(|start| {
            let branch = None;
            let dialog = Dialog::NewWorktree { branch, start };
            ("new-worktree", "New worktree", dialog)
        });
        let new_tag = head.map(|target| {
            let dialog = Dialog::NewTag { target };
            ("new-tag", "New tag", dialog)
        });

        let mut rows = Vec::new();
        let mut section = |title: &str, add, found: Vec<Row>| {
            rows.push(Row::Title {
                title: title.to_string(),
                count: found.len(),
                first: rows.is_empty(),
                add,
            });
            rows.extend(found);
        };
        let local = (0..refs.local.len()).filter(|ix| matches(&refs.local[*ix].name));
        section("Local", new_branch, local.map(Row::Local).collect());
        let trees = &snapshot.worktrees;
        if trees.len() > 1 {
            let found = (0..trees.len()).filter(|ix| {
                let branch = trees[*ix].branch.as_deref();
                matches(&folder_name(&trees[*ix].path)) || branch.is_some_and(matches)
            });
            section(
                "Worktrees",
                new_worktree,
                found.map(Row::Worktree).collect(),
            );
        }
        for remote in &refs.remotes {
            let found = (0..refs.remote.len()).filter(|ix| {
                let branch = &refs.remote[*ix];
                &branch.remote == remote && matches(&branch.name)
            });
            section(remote, None, found.map(Row::Remote).collect());
        }
        let tags = (0..refs.tags.len()).filter(|ix| matches(&refs.tags[*ix].name));
        section("Tags", new_tag, tags.map(Row::Tag).collect());
        let sizes = rows.iter().map(|row| size(px(0.), row.height()));
        let sizes = Rc::new(sizes.collect());

        v_flex()
            .flex_none()
            .w(px(if narrow(window) { 250. } else { 310. }))
            .bg(palette.panel)
            .border_r_1()
            .border_color(palette.line)
            .child(
                div().p(px(10.)).pb(px(8.)).child(
                    Input::new(&self.filter)
                        .id("filter")
                        .aria_label("Filter branches and tags")
                        .prefix(icon(IconName::Search, palette.faint))
                        .suffix(Kbd::label("/")),
                ),
            )
            .child(
                div()
                    .id("refs")
                    .role(Role::ListBox)
                    .aria_label("Branches and tags")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        // Only what is in view is drawn: there can be thousands.
                        v_virtual_list(cx.entity(), "ref-rows", sizes, {
                            move |this, range, _, cx| {
                                let shown = rows[range].iter();
                                shown.map(|row| this.row(row, &snapshot, now, cx)).collect()
                            }
                        })
                        .track_scroll(&self.sidebar_scroll),
                    )
                    .vertical_scrollbar(&self.sidebar_scroll),
            )
    }

    fn row(&self, row: &Row, snapshot: &Snapshot, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let palette = palette(cx);
        let refs = &snapshot.refs;
        let row = match row {
            Row::Title {
                title,
                count,
                first,
                add,
            } => self.title(title, *count, *first, add.clone(), cx),
            Row::Local(ix) => {
                let branch = &refs.local[*ix];
                let note = note(branch, snapshot, now);
                let current = if branch.current { ", current" } else { "" };
                let used = snapshot.used_in(&branch.name);
                let place = used.map(|tree| format!(", in {}", folder_name(&tree.path)));
                let place = place.unwrap_or_default();
                self.item(
                    format!("branch:{}", branch.name),
                    Selection::Branch(branch.name.clone()),
                    IconName::GitBranch,
                    match branch.current {
                        true => palette.accent,
                        false => palette.faint,
                    },
                    &branch.name,
                    format!("{}{current}, {note}{place}", branch.name),
                    (note, None),
                    cx,
                )
            }
            Row::Worktree(ix) => {
                let tree = &snapshot.worktrees[*ix];
                let name = folder_name(&tree.path);
                let note = tree.branch.clone().unwrap_or("no branch".into());
                let states = [
                    (tree.current, "open"),
                    (tree.locked.is_some(), "locked"),
                    (tree.gone, "folder missing"),
                ];
                let states = states.iter().filter(|(is, _)| *is);
                let states: Vec<_> = states.map(|(_, text)| *text).collect();
                let label = [&[&*name, &*note], &states[..]].concat().join(", ");
                let state = (!states.is_empty()).then(|| format!("({})", states.join(", ")));
                self.item(
                    format!("worktree:{}", tree.path.display()),
                    Selection::Worktree(tree.path.clone()),
                    IconName::Folder,
                    match (tree.current, tree.gone) {
                        (true, _) => palette.accent,
                        (_, true) => palette.warning,
                        _ => palette.faint,
                    },
                    &name,
                    label,
                    (note, state),
                    cx,
                )
            }
            Row::Remote(ix) => {
                let branch = &refs.remote[*ix];
                let (remote, name) = (&branch.remote, &branch.name);
                let age = age(now - branch.time);
                self.item(
                    format!("remote:{remote}/{name}"),
                    Selection::Remote(remote.clone(), name.clone()),
                    IconName::Cloud,
                    palette.faint,
                    name,
                    format!("{remote}/{name}, {age}"),
                    (age, None),
                    cx,
                )
            }
            Row::Tag(ix) => {
                let tag = &refs.tags[*ix];
                let age = age(now - tag.time);
                self.item(
                    format!("tag:{}", tag.name),
                    Selection::Tag(tag.name.clone()),
                    IconName::Tag,
                    palette.warning,
                    &tag.name,
                    format!("{}, {age}", tag.name),
                    (age, None),
                    cx,
                )
            }
        };
        div().w_full().px(px(10.)).child(row).into_any_element()
    }

    fn title(
        &self,
        title: &str,
        count: usize,
        first: bool,
        add: Add,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = palette(cx);
        let busy = self.state.read(cx).busy.is_some();
        let add = add.map(|(id, label, dialog)| {
            Button::new(id)
                .ghost()
                .small()
                .icon(IconName::Plus)
                .accessibility_label(label)
                .tooltip(label)
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Act::Open(dialog.clone()), window, cx);
                }))
        });
        h_flex()
            .when(!first, |row| row.mt(GAP))
            .h(TITLE)
            .pl(px(10.))
            .pr(px(6.))
            .gap(px(8.))
            .text_size(px(12.))
            .text_color(palette.faint)
            .child(
                div()
                    .font_semibold()
                    .text_color(palette.muted)
                    .child(title.to_string()),
            )
            .child(div().flex_1().child(count.to_string()))
            .children(add)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn item(
        &self,
        id: String,
        target: Selection,
        name: IconName,
        color: Rgba,
        text: &str,
        label: String,
        // The second part is never cut off.
        (note, mark): (String, Option<String>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = palette(cx);
        let state = self.state.read(cx);
        let selected = state.selection.as_ref() == Some(&target);
        let snapshot = state.snapshot.as_deref();
        let pull = snapshot.and_then(|now| pull_mark(state, now, &target));
        let used = match &target {
            Selection::Branch(name) => snapshot.is_some_and(|now| now.used_in(name).is_some()),
            _ => false,
        };
        let label = match &pull {
            Some(pull) => format!("{label}, {}", pull.text()),
            None => label,
        };
        let menu = self.menu_for(target.clone(), cx);
        h_flex()
            .id(SharedString::from(id))
            .role(Role::ListBoxOption)
            .aria_label(label)
            .aria_selected(selected)
            .test_support()
            .h(ITEM)
            .px(px(10.))
            .gap(px(9.))
            .rounded(px(6.))
            .text_color(palette.text)
            .when(selected, |row| row.bg(palette.selected).font_medium())
            .when(!selected, |row| row.hover(|row| row.bg(palette.raised)))
            .child(icon(name, color))
            .child(div().flex_1().min_w_0().truncate().child(text.to_string()))
            .children(pull.map(|pull| pull.draw(cx)))
            .children(used.then(|| icon(IconName::Folder, palette.muted)))
            .child(
                h_flex()
                    .flex_none()
                    .max_w(relative(0.6))
                    .gap(px(4.))
                    .text_size(px(12.))
                    .text_color(palette.muted)
                    .child(div().min_w_0().truncate().child(note))
                    .children(mark.map(|mark| div().flex_none().child(mark))),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.select(target.clone(), cx)))
            .context_menu(menu)
            .into_any_element()
    }
}

/// What matters most about a branch, in a word or two.
fn note(branch: &Branch, snapshot: &Snapshot, now: i64) -> String {
    let is_main = snapshot.refs.main.as_ref().map(|main| &main.name) == Some(&branch.name);
    match branch.track {
        Track::Diverged { ahead, behind: 0 } => format!("↑{ahead}"),
        Track::Diverged { ahead: 0, behind } => format!("↓{behind}"),
        Track::Diverged { ahead, behind } => format!("↑{ahead} ↓{behind}"),
        _ if !is_main && snapshot.merged.contains(&branch.name) => "merged".into(),
        Track::Gone => "upstream gone".into(),
        Track::None if !snapshot.refs.remotes.is_empty() => "local only".into(),
        _ => age(now - branch.time),
    }
}
