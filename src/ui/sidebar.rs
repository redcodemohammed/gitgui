//! Branches and tags, with a filter.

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
use super::theme::{ITEM, age, icon, now, palette};
use super::window::MainWindow;
use crate::app::{Selection, Snapshot};
use crate::git::{Branch, Head, Track};

impl MainWindow {
    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
        let new_tag = head.map(|target| {
            let dialog = Dialog::NewTag { target };
            ("new-tag", "New tag", dialog)
        });

        let mut sections = Vec::new();
        let local: Vec<_> = refs.local.iter().filter(|b| matches(&b.name)).collect();
        let rows = local.iter().map(|branch| {
            let note = note(branch, &snapshot, now);
            let mut label = branch.name.clone();
            if branch.current {
                label += ", current";
            }
            label = format!("{label}, {note}");
            self.item(
                format!("branch:{}", branch.name),
                Selection::Branch(branch.name.clone()),
                IconName::GitBranch,
                match branch.current {
                    true => palette.accent,
                    false => palette.faint,
                },
                &branch.name,
                label,
                note,
                cx,
            )
        });
        let rows: Vec<_> = rows.collect();
        sections.push(self.section("Local", "local", rows, new_branch, cx));

        for remote in &refs.remotes {
            let branches = refs.remote.iter().filter(|b| &b.remote == remote);
            let rows = branches
                .filter(|branch| matches(&branch.name))
                .map(|branch| {
                    let age = age(now - branch.time);
                    self.item(
                        format!("remote:{remote}/{}", branch.name),
                        Selection::Remote(remote.clone(), branch.name.clone()),
                        IconName::Cloud,
                        palette.faint,
                        &branch.name,
                        format!("{remote}/{}, {age}", branch.name),
                        age,
                        cx,
                    )
                });
            let rows: Vec<_> = rows.collect();
            sections.push(self.section(remote, "remote", rows, None, cx));
        }

        let tags = refs.tags.iter().filter(|tag| matches(&tag.name));
        let rows = tags.map(|tag| {
            let age = age(now - tag.time);
            self.item(
                format!("tag:{}", tag.name),
                Selection::Tag(tag.name.clone()),
                IconName::Tag,
                palette.warning,
                &tag.name,
                format!("{}, {age}", tag.name),
                age,
                cx,
            )
        });
        let rows: Vec<_> = rows.collect();
        sections.push(self.section("Tags", "tags", rows, new_tag, cx));

        v_flex()
            .flex_none()
            .w(px(284.))
            .bg(palette.panel)
            .border_r_1()
            .border_color(palette.line)
            .child(
                div().p(px(8.)).pb(px(6.)).child(
                    Input::new(&self.filter)
                        .id("filter")
                        .small()
                        .aria_label("Filter branches and tags")
                        .prefix(icon(IconName::Search, palette.faint))
                        .suffix(Kbd::label("/")),
                ),
            )
            .child(
                v_flex()
                    .id("refs")
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .px(px(8.))
                            .pb(px(8.))
                            .gap(px(10.))
                            .children(sections),
                    )
                    .overflow_y_scrollbar(),
            )
    }

    fn section(
        &self,
        title: &str,
        kind: &'static str,
        rows: Vec<AnyElement>,
        add: Option<(&'static str, &'static str, Dialog)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = palette(cx);
        let busy = self.state.read(cx).busy.is_some();
        let add = add.map(|(id, label, dialog)| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(IconName::Plus)
                .accessibility_label(label)
                .tooltip(label)
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Act::Open(dialog.clone()), window, cx);
                }))
        });
        v_flex()
            .child(
                h_flex()
                    .h(px(26.))
                    .pl(px(8.))
                    .pr(px(4.))
                    .gap(px(6.))
                    .text_size(px(11.))
                    .text_color(palette.faint)
                    .child(
                        div()
                            .font_semibold()
                            .text_color(palette.muted)
                            .child(title.to_string()),
                    )
                    .child(div().flex_1().child(rows.len().to_string()))
                    .children(add),
            )
            .child(
                v_flex()
                    .id(SharedString::from(format!("{kind}-{title}")))
                    .role(Role::ListBox)
                    .aria_label(title.to_string())
                    .children(rows),
            )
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
        note: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = palette(cx);
        let state = self.state.read(cx);
        let selected = state.selection.as_ref() == Some(&target);
        let snapshot = state.snapshot.as_deref();
        let pull = snapshot.and_then(|now| pull_mark(state, now, &target));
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
            .px(px(8.))
            .gap(px(7.))
            .rounded(px(5.))
            .text_color(palette.text)
            .when(selected, |row| row.bg(palette.selected).font_medium())
            .when(!selected, |row| row.hover(|row| row.bg(palette.raised)))
            .child(icon(name, color))
            .child(div().flex_1().min_w_0().truncate().child(text.to_string()))
            .children(pull.map(|pull| pull.draw(cx)))
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .text_color(palette.muted)
                    .child(note),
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
