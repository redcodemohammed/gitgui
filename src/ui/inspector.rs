//! Details of the selected commit and branch.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::*;
use gpui_kit::*;
use jiff::tz::TimeZone;

use super::actions::Act;
use super::dialogs::Dialog;
use super::gitea::checks_icon;
use super::theme::{MONO, date, narrow, now, palette};
use super::window::{MainWindow, short};
use crate::app::{Selection, Snapshot};
use crate::git::{Commit, Track};
use crate::gitea::Checks;

impl MainWindow {
    pub(super) fn inspector(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let state = self.state.read(cx);
        let snapshot = state.snapshot.clone().expect("a repository is open");
        let commit = state.selected_sha().map(str::to_string);
        let selection = state.selection.clone();

        let mut content = Vec::new();
        if let Some(sha) = commit {
            content.push(self.commit_details(&snapshot, &sha, cx).into_any_element());
        }
        match &selection {
            Some(Selection::Branch(name)) => {
                content.push(self.branch_details(&snapshot, name, cx).into_any_element())
            }
            Some(Selection::Remote(remote, name)) => {
                let title = format!("{remote}/{name}");
                let part = self.heading(title, "Remote", cx);
                let part = part.child(self.action_rows(selection.as_ref().unwrap(), cx));
                content.push(part.into_any_element())
            }
            Some(Selection::Tag(name)) => {
                let tag = snapshot.refs.tags.iter().find(|tag| &tag.name == name);
                let kind = match tag.is_some_and(|tag| tag.annotated) {
                    true => "Annotated tag",
                    false => "Tag",
                };
                let part = self.heading(name.clone(), kind, cx);
                let part = part.child(self.action_rows(selection.as_ref().unwrap(), cx));
                content.push(part.into_any_element())
            }
            Some(Selection::Worktree(path)) => content.push(
                self.worktree_details(&snapshot, path, cx)
                    .into_any_element(),
            ),
            Some(Selection::Commit(_)) | None => {}
        }
        if let Some(selection) = &selection {
            content.extend(self.pull_details(&snapshot, selection, cx));
        }
        v_flex()
            .id("details")
            .flex_none()
            .w(px(if narrow(window) { 270. } else { 320. }))
            .bg(palette.panel)
            .border_l_1()
            .border_color(palette.line)
            .child(v_flex().children(content))
            .overflow_y_scrollbar()
    }

    pub(super) fn part(&self, cx: &App) -> Div {
        v_flex()
            .p(px(16.))
            .gap(px(10.))
            .border_b_1()
            .border_color(palette(cx).line)
    }

    pub(super) fn heading(&self, title: String, note: &'static str, cx: &App) -> Div {
        let palette = palette(cx);
        self.part(cx).child(
            h_flex()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().font_semibold().child(title))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .font_medium()
                        .text_color(palette.accent)
                        .child(note),
                ),
        )
    }

    fn commit_details(&self, snapshot: &Snapshot, sha: &str, cx: &mut Context<Self>) -> Div {
        let Some(commit) = snapshot.commit(sha) else {
            return self.part(cx).child(
                div()
                    .text_color(palette(cx).muted)
                    .child("This commit is older than the ones loaded so far."),
            );
        };
        let Commit {
            parents,
            author,
            time,
            subject,
            ..
        } = commit;
        let gitea = self.state.read(cx).gitea.as_ref();
        let checks = gitea.and_then(|gitea| gitea.checks(sha));
        self.part(cx)
            .child(
                div()
                    .text_size(px(15.))
                    .line_height(px(22.))
                    .font_semibold()
                    .child(subject.clone()),
            )
            .child(
                v_flex()
                    .child(fact("Commit", mono(short(sha)), cx))
                    .children(parents.iter().enumerate().map(|(ix, parent)| {
                        let target = parent.clone();
                        let link = mono(short(parent))
                            .id(("parent", ix))
                            .role(Role::Link)
                            .aria_label(format!("Parent {}", short(parent)))
                            .cursor_pointer()
                            .text_color(palette(cx).accent)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select(Selection::Commit(target.clone()), cx);
                            }));
                        fact("Parent", link, cx)
                    }))
                    .child(fact("Author", div().child(author.clone()), cx))
                    .child(fact(
                        "Date",
                        div().child(date(*time, now(), &TimeZone::system())),
                        cx,
                    ))
                    .children(checks.map(|checks| {
                        let text = match checks {
                            Checks::Passed => "Passed",
                            Checks::Failed => "Failed",
                            Checks::Running => "Running",
                        };
                        let mark = h_flex()
                            .gap(px(6.))
                            .child(checks_icon(checks, cx))
                            .child(text);
                        fact("Checks", mark, cx)
                    })),
            )
            .child(self.commit_buttons(sha, cx))
    }

    fn commit_buttons(&self, sha: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.state.read(cx).busy.is_some();
        let sha = sha.to_string();
        let button = |id: &'static str, name, label, dialog: Dialog| {
            Button::new(id)
                .icon(name)
                .label(label)
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Act::Open(dialog.clone()), window, cx);
                }))
        };
        h_flex()
            .gap(px(8.))
            .child(button(
                "branch-here",
                IconName::GitBranch,
                "Branch here",
                Dialog::NewBranch { start: sha.clone() },
            ))
            .child(button(
                "tag-here",
                IconName::Tag,
                "Tag here",
                Dialog::NewTag { target: sha },
            ))
    }

    fn branch_details(&self, snapshot: &Snapshot, name: &str, cx: &mut Context<Self>) -> Div {
        let Some(branch) = snapshot.refs.local.iter().find(|b| b.name == name) else {
            return div();
        };
        let upstream = branch.upstream.clone().unwrap_or("None".into());
        let sync = match branch.track {
            Track::None => "Not published".to_string(),
            Track::Gone => "The upstream branch is gone".to_string(),
            Track::InSync => "Up to date".to_string(),
            Track::Diverged { ahead, behind } => format!("{ahead} to push, {behind} to pull"),
        };
        let main = snapshot.refs.main.as_ref();
        let compare = self.state.read(cx).compare.as_ref();
        let compare = compare.filter(|(branch, _)| branch == name);
        let compare = compare.zip(main).map(|((_, (ahead, behind)), main)| {
            let text = format!("{ahead} ahead, {behind} behind");
            let value = div()
                .id("compare")
                .role(Role::Label)
                .aria_label(text.clone())
                .test_support()
                .child(text);
            fact(&format!("vs {}", main.name), value, cx)
        });
        let note = if branch.current { "Current" } else { "" };
        self.heading(name.to_string(), note, cx)
            .child(
                v_flex()
                    .child(fact("Upstream", div().child(upstream), cx))
                    .child(fact("Sync", div().child(sync), cx))
                    .children(compare),
            )
            .child(self.action_rows(&Selection::Branch(name.to_string()), cx))
    }
}

fn mono(text: &str) -> Div {
    div()
        .font_family(MONO)
        .text_size(px(13.))
        .child(text.to_string())
}

pub(super) fn fact(name: &str, value: impl IntoElement, cx: &App) -> Div {
    h_flex()
        .min_h(px(28.))
        .gap(px(10.))
        .child(
            div()
                .flex_none()
                .w(px(74.))
                .truncate()
                .text_color(palette(cx).faint)
                .child(name.to_string()),
        )
        .child(div().flex_1().min_w_0().child(value))
}
