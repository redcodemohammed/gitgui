//! Fixing the conflicts of a merge, rebase, cherry-pick or revert.

use std::cell::RefCell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    Editor, EditorState, InputEvent, LineDecoration, LineDecorationProvider,
};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::dialogs;
use super::theme::{MONO, icon, palette};
use crate::app::{AppState, Conflict, Snapshot};
use crate::git::conflict::{
    Choice, ConflictKind, Conflicted, Merged, Operation, OperationKind, abort_operation,
    continue_operation, fingerprint, on_disk, resolve_side, resolve_text, skip_operation,
};
use crate::git::{Git, GitError};

/// Lines of one side shown before the rest are only counted.
const SHOWN: usize = 200;

pub struct Resolver {
    state: Entity<AppState>,
    /// Takes the focus when a file is replaced by another.
    focus: FocusHandle,
    snapshot: Option<Arc<Snapshot>>,
    /// The repository and step the files belong to.
    step: Option<(PathBuf, Operation)>,
    files: Vec<File>,
    current: usize,
    /// The conflict that J and K are at.
    block: usize,
    /// The conflicts of the file. Only those in view are drawn.
    list: ListState,
    /// The file the list was made for.
    listed: Option<EntityId>,
}

struct File {
    conflict: Conflicted,
    text: Option<Text>,
    /// Git no longer lists it as conflicted.
    resolved: bool,
    /// What was on disk when it was first shown, and last.
    first: Option<u64>,
    disk: Option<u64>,
}

/// A file that is fixed by choosing sides and editing.
struct Text {
    merged: Merged,
    editor: Entity<EditorState>,
    marks: Marks,
    /// What is on disk, as far as we know.
    disk: Option<u64>,
    /// The result as it was loaded or last saved.
    saved: String,
    /// What is being written now.
    saving: Option<String>,
    /// Someone else changed the file after it was edited here.
    newer: Option<Conflict>,
    _subscription: Subscription,
}

impl Text {
    fn edited(&self) -> bool {
        self.merged.text() != self.saved
    }
}

impl File {
    fn edited(&self) -> bool {
        self.text.as_ref().is_some_and(Text::edited)
    }

    fn status(&self) -> String {
        let text = self.text.as_ref();
        match text {
            Some(text) if self.resolved && text.edited() => "Not saved".into(),
            _ if self.resolved => "Resolved".into(),
            None => "Pick a side".into(),
            Some(text) => match (text.merged.unresolved(), text.merged.blocks.len()) {
                (0, _) => "Ready to mark".into(),
                (1, 1) => "1 conflict".into(),
                (left, all) if left == all => format!("{all} conflicts"),
                (left, all) => format!("{} of {all}", all - left),
            },
        }
    }
}

/// Rows of the result that belong to a conflict, and whether it is resolved.
#[derive(Clone, Default)]
struct Marks(Rc<RefCell<Vec<Mark>>>);

type Mark = (Range<usize>, bool);

impl Marks {
    fn update(&self, merged: &Merged) {
        let rows = merged.lines().into_iter().enumerate();
        let rows = rows.map(|(block, lines)| (lines, merged.is_resolved(block)));
        *self.0.borrow_mut() = rows.collect();
    }
}

impl LineDecorationProvider for Marks {
    fn line_decorations(&self, visible: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let palette = palette(cx);
        let mut decorations = Vec::new();
        for (rows, resolved) in self.0.borrow().iter() {
            let color = match resolved {
                true => palette.branch_label.0,
                false => palette.tag_label.0,
            };
            for row in rows.start.max(visible.start)..rows.end.min(visible.end) {
                decorations.push(LineDecoration::new(row).with_background(color.into()));
            }
        }
        decorations
    }
}

impl Resolver {
    pub(super) fn new(
        state: Entity<AppState>,
        focus: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Resolver {
        cx.observe_in(&state, window, |this, _, window, cx| this.sync(window, cx))
            .detach();
        Resolver {
            state,
            focus,
            snapshot: None,
            step: None,
            files: Vec::new(),
            current: 0,
            block: 0,
            list: ListState::new(0, ListAlignment::Top, px(200.)),
            listed: None,
        }
    }

    /// Whether leaving now loses something.
    pub(super) fn unsaved(&self) -> bool {
        self.files.iter().any(File::edited)
    }

    /// Takes over what was read, and keeps what was edited here.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let state = self.state.read(cx);
        let same = match (&state.snapshot, &self.snapshot) {
            (Some(now), Some(then)) => Arc::ptr_eq(now, then),
            (now, then) => now.is_none() && then.is_none(),
        };
        if same || state.busy.is_some() {
            return;
        }
        self.snapshot = state.snapshot.clone();
        let failed = state.error.is_some();
        let step = state.git.as_ref().map(|git| git.root().to_path_buf());
        let snapshot = state.snapshot.clone();
        let step = step.zip(snapshot.as_ref().and_then(|now| now.operation.clone()));
        let same_step = match (&step, &self.step) {
            (Some((root, now)), Some((old_root, then))) => {
                root == old_root && now.is_same_step(then)
            }
            (now, then) => now.is_none() && then.is_none(),
        };
        // Its branches may be called something else now.
        self.step = step;
        if !same_step {
            self.files.clear();
            self.show_file(0, cx);
        }
        let (Some(snapshot), Some(_)) = (snapshot, &self.step) else {
            return;
        };

        let was_open = self.files.get(self.current).is_some_and(|it| !it.resolved);
        for file in &mut self.files {
            let conflicts = &snapshot.conflicts;
            if conflicts
                .iter()
                .any(|it| it.file.path == file.conflict.path)
            {
                continue;
            }
            if let Some(text) = &mut file.text {
                match text.saving.take() {
                    Some(saved) if !failed => {
                        text.disk = Some(fingerprint(saved.as_bytes()));
                        text.saved = saved;
                        text.newer = None;
                    }
                    // Saving an already resolved file again didn't work.
                    Some(_) => {}
                    // Resolved in a terminal, so what we show is out of date.
                    None if !file.resolved && !text.edited() => file.text = None,
                    None => {}
                }
            }
            file.resolved = true;
        }
        for conflict in &snapshot.conflicts {
            self.take(conflict, window, cx);
        }

        let done = self.files.get(self.current).is_some_and(|it| it.resolved);
        if was_open && done {
            let next = self.files.iter().position(|file| !file.resolved);
            if let Some(next) = next {
                self.show_file(next, cx);
            }
        }
        // Buttons that had the focus may be gone.
        if window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
    }

    fn take(&mut self, conflict: &Conflict, window: &mut Window, cx: &mut Context<Self>) {
        let path = &conflict.file.path;
        let known = self.files.iter().position(|it| &it.conflict.path == path);
        if let Some(file) = known.map(|at| &mut self.files[at]) {
            if let Some(text) = &mut file.text {
                text.saving = None;
                let same = text.disk == conflict.disk;
                if same || text.edited() {
                    text.newer = (!same).then(|| conflict.clone());
                    file.resolved = false;
                    return;
                }
            } else if !file.resolved && file.conflict == conflict.file {
                file.disk = conflict.disk;
                return;
            }
        }
        let file = self.load_file(conflict, window, cx);
        match known {
            Some(at) => self.files[at] = file,
            None => self.files.push(file),
        }
    }

    fn load_file(&self, conflict: &Conflict, window: &mut Window, cx: &mut Context<Self>) -> File {
        let merged = conflict.merged();
        File {
            conflict: conflict.file.clone(),
            text: merged.map(|merged| self.load(merged, conflict.disk, window, cx)),
            resolved: false,
            first: conflict.disk,
            disk: conflict.disk,
        }
    }

    fn load(
        &self,
        merged: Merged,
        disk: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Text {
        let marks = Marks::default();
        marks.update(&merged);
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .line_number(true)
                .soft_wrap(false)
                .default_value(merged.text().to_string());
            editor.create_line_decorations_collection(Rc::new(marks.clone()), cx);
            editor
        });
        let subscription = cx.subscribe(&editor, |this, editor, event, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let value = editor.read(cx).value();
            let mut texts = this.files.iter_mut().filter_map(|file| file.text.as_mut());
            if let Some(text) = texts.find(|text| text.editor == editor) {
                text.merged.set_text(&value);
                text.marks.update(&text.merged);
            }
            cx.notify();
        });
        Text {
            saved: merged.text().to_string(),
            merged,
            editor,
            marks,
            disk,
            saving: None,
            newer: None,
            _subscription: subscription,
        }
    }

    fn show_file(&mut self, file: usize, cx: &mut Context<Self>) {
        self.current = file;
        self.block = 0;
        self.listed = None;
        cx.notify();
    }

    fn text(&self) -> Option<&Text> {
        self.files.get(self.current)?.text.as_ref()
    }

    /// Goes to the next or previous conflict of the file.
    pub(super) fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(count) = self.text().map(|text| text.merged.blocks.len()) else {
            return;
        };
        let next = match forward {
            true => (self.block + 1).min(count.saturating_sub(1)),
            false => self.block.saturating_sub(1),
        };
        self.go_to(next, cx);
        self.list.scroll_to(ListOffset {
            item_ix: next,
            offset_in_item: px(0.),
        });
    }

    /// Shows a conflict in the result too.
    fn go_to(&mut self, block: usize, cx: &mut Context<Self>) {
        self.block = block;
        if let Some(text) = self.text().filter(|text| !text.merged.blocks.is_empty()) {
            let line = text.merged.line(block).saturating_sub(2);
            text.editor.clone().update(cx, |editor, cx| {
                if let Some(height) = editor.line_height() {
                    editor.set_scroll_offset(point(px(0.), -height * line as f32), cx);
                }
            });
        }
        cx.notify();
    }

    fn choose(
        &mut self,
        block: usize,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(text) = self.text() else { return };
        if !text.merged.edited(block) {
            return self.replace(block, choice, window, cx);
        }
        // The file could be another one by the time of the answer.
        let (this, editor) = (cx.entity(), text.editor.clone());
        dialogs::confirm(
            "Replace your edits?",
            "You changed this conflict by hand. Choosing a side replaces that text.",
            "Replace",
            move |window, cx| {
                this.update(cx, |this, cx| {
                    if this.text().is_some_and(|text| text.editor == editor) {
                        this.replace(block, choice, window, cx);
                    }
                });
            },
            window,
            cx,
        );
    }

    fn replace(
        &mut self,
        block: usize,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = self.files.get_mut(self.current);
        let Some(text) = file.and_then(|file| file.text.as_mut()) else {
            return;
        };
        let old = text.merged.range(block);
        text.merged.choose(block, choice);
        text.marks.update(&text.merged);
        let new = text.merged.text()[text.merged.range(block)].to_string();
        text.editor.clone().update(cx, |editor, cx| {
            editor.replace_ranges([(old, new)], window, cx);
        });
        self.go_to(block, cx);
    }

    fn mark_resolved(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.files.get_mut(self.current) else {
            return;
        };
        let (path, Some(text)) = (file.conflict.path.clone(), &mut file.text) else {
            return;
        };
        let (disk, new) = (text.disk, text.merged.text().to_string());
        text.saving = Some(new.clone());
        self.state.update(cx, |state, cx| {
            state.act(
                format!("Saving {}…", path.display()),
                move |git| {
                    unchanged(git, &path, disk)?;
                    resolve_text(git, &path, &new)
                },
                cx,
            );
        });
    }

    /// Settles which version to go on with after both changed.
    fn settle(&mut self, keep_mine: bool, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.files.get_mut(self.current);
        let Some(text) = file.and_then(|file| file.text.as_mut()) else {
            return;
        };
        let Some(newer) = text.newer.take() else {
            return;
        };
        text.disk = newer.disk;
        if !keep_mine {
            self.files[self.current] = self.load_file(&newer, window, cx);
            self.show_file(self.current, cx);
        }
        cx.notify();
    }

    /// Keeps one version, unless that would overwrite something else.
    fn keep(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.files.get(self.current) else {
            return;
        };
        let (conflict, disk) = (file.conflict.clone(), file.disk);
        let path = conflict.path.display().to_string();
        let changed = file.disk != file.first;
        let state = self.state.clone();
        let label = format!("Resolving {path}…");
        let go = move |_: &mut Window, cx: &mut App| {
            let conflict = conflict.clone();
            state.update(cx, |state, cx| {
                state.act(
                    label.clone(),
                    move |git| {
                        unchanged(git, &conflict.path, disk)?;
                        resolve_side(git, &conflict, choice)
                    },
                    cx,
                );
            });
        };
        if !changed {
            return go(window, cx);
        }
        dialogs::confirm(
            "Replace the file on disk?",
            &format!("{path} was changed outside this window. This throws those changes away."),
            "Replace",
            go,
            window,
            cx,
        );
    }

    /// Leaves out the commit, which puts every file back during a rebase.
    fn skip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let resets = matches!(&self.step, Some((_, it)) if it.kind == OperationKind::Rebase);
        let changed = self.snapshot.as_ref().map_or(0, |now| now.status.changed);
        let state = self.state.clone();
        let go = move |_: &mut Window, cx: &mut App| {
            state.update(cx, |state, cx| {
                state.act("Skipping…", skip_operation, cx);
            });
        };
        if !resets || changed == 0 {
            return go(window, cx);
        }
        dialogs::confirm(
            "Skip and lose uncommitted changes?",
            "Some files have changes that aren't committed. Skipping puts every file back to the \
             last commit.",
            "Skip anyway",
            go,
            window,
            cx,
        );
    }

    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.clone();
        let go = move |_: &mut Window, cx: &mut App| {
            state.update(cx, |state, cx| {
                state.act("Continuing…", continue_operation, cx);
            });
        };
        let Some(file) = self.files.iter().find(|file| file.edited()) else {
            return go(window, cx);
        };
        let text = format!(
            "Your last changes to {} aren't saved. Continuing leaves them out.",
            file.conflict.path.display()
        );
        dialogs::confirm(
            "Continue without your last changes?",
            &text,
            "Continue anyway",
            go,
            window,
            cx,
        );
    }

    fn abort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, operation)) = &self.step else {
            return;
        };
        let state = self.state.clone();
        let go = move |_: &mut Window, cx: &mut App| {
            state.update(cx, |state, cx| state.act("Aborting…", abort_operation, cx));
        };
        let name = name(operation.kind);
        dialogs::confirm(
            &format!("Abort the {name}?"),
            &format!(
                "What you fixed or changed since it started is thrown away. Everything goes back to how it \
                 was before the {name}."
            ),
            &format!("Abort {name}"),
            go,
            window,
            cx,
        );
    }

    /// What is going on, and how to end it. Goes into the window's top bar.
    pub(super) fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let state = self.state.read(cx);
        let busy = state.busy.is_some();
        let snapshot = state.snapshot.as_deref();
        let operation = snapshot.and_then(|now| now.operation.clone());
        let waiting = snapshot.is_some_and(|now| !now.conflicts.is_empty());
        let empty = snapshot.is_some_and(|now| now.nothing_to_commit);
        let kind = operation
            .as_ref()
            .map_or(OperationKind::Other, |operation| operation.kind);
        let had_conflicts = !self.files.is_empty();
        // Between two steps there is nothing to skip.
        let applying = operation.as_ref().is_some_and(|it| !it.id.is_empty());
        let skip = empty
            && applying
            && match kind {
                OperationKind::CherryPick | OperationKind::Revert => true,
                OperationKind::Rebase => had_conflicts,
                OperationKind::Merge | OperationKind::Other => false,
            };
        let title = operation.as_ref().map(title).unwrap_or_default();
        let step = operation.as_ref().map(step_text).unwrap_or_default();
        let step = match skip {
            true => "These changes are already here, so there is nothing left to commit.".into(),
            false => step,
        };
        h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(8.))
            .child(icon(
                match kind {
                    OperationKind::Rebase => IconName::GitPullRequestArrow,
                    _ => IconName::GitMerge,
                },
                palette.warning,
            ))
            .child(
                div()
                    .flex_none()
                    .font_semibold()
                    .text_size(px(13.))
                    .child(title),
            )
            .child(
                div()
                    .id("step")
                    .role(Role::Label)
                    .aria_label(step.clone())
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(palette.muted)
                    .child(step),
            )
            .when(skip, |bar| {
                bar.child(
                    Button::new("skip")
                        .small()
                        .label("Skip this commit")
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| this.skip(window, cx))),
                )
            })
            .when(kind != OperationKind::Other, |bar| {
                bar.child(
                    Button::new("abort")
                        .small()
                        .label(format!("Abort {}", name(kind)))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| this.abort(window, cx))),
                )
                .child(
                    Button::new("continue")
                        .small()
                        .primary()
                        .label("Continue")
                        .disabled(busy || waiting)
                        .when(waiting, |button| {
                            button.tooltip("Mark every file as resolved first")
                        })
                        .on_click(cx.listener(|this, _, window, cx| this.go_on(window, cx))),
                )
            })
    }

    fn file_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let resolved = self.files.iter().filter(|file| file.resolved).count();
        let rows = self.files.iter().enumerate().map(|(ix, file)| {
            let path = file.conflict.path.display().to_string();
            let name = file.conflict.path.file_name().unwrap_or_default();
            let folder = file.conflict.path.parent();
            let folder = folder.map(|it| it.display().to_string());
            let status = file.status();
            let done = file.resolved && !file.edited();
            let current = ix == self.current;
            h_flex()
                .id(SharedString::from(format!("file:{path}")))
                .role(Role::ListBoxOption)
                .aria_label(format!("{path}, {status}"))
                .aria_selected(current)
                .test_support()
                .min_h(px(40.))
                .px(px(8.))
                .gap(px(8.))
                .rounded(px(5.))
                .map(|row| match current {
                    true => row.bg(palette.selected),
                    false => row.hover(|row| row.bg(palette.raised)),
                })
                .child(match done {
                    true => icon(IconName::Check, palette.passed),
                    false => icon(IconName::File, palette.muted),
                })
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .line_height(px(16.))
                        .child(
                            div()
                                .truncate()
                                .when(current, |name| name.font_medium())
                                .child(name.to_string_lossy().into_owned()),
                        )
                        .children(folder.filter(|it| !it.is_empty()).map(|folder| {
                            div()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(palette.muted)
                                .child(folder)
                        })),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(match done {
                            true => palette.passed,
                            false => palette.warning,
                        })
                        .child(status),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.show_file(ix, cx);
                }))
        });
        let rows: Vec<_> = rows.collect();
        v_flex()
            .flex_none()
            .w(px(270.))
            .bg(palette.panel)
            .border_r_1()
            .border_color(palette.line)
            .child(
                h_flex()
                    .h(px(30.))
                    .px(px(16.))
                    .text_size(px(11.))
                    .text_color(palette.muted)
                    .child(div().flex_1().font_semibold().child("Conflicted files"))
                    .child(format!("{resolved} of {} resolved", rows.len())),
            )
            .child(
                div().flex_1().min_h_0().child(
                    v_flex()
                        .size_full()
                        .px(px(8.))
                        .gap(px(2.))
                        .children(rows)
                        .overflow_y_scrollbar(),
                ),
            )
    }

    fn block_at(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.state.read(cx).busy.is_some();
        match (self.text(), &self.step) {
            (Some(text), Some((_, operation))) if ix < text.merged.blocks.len() => {
                self.block_view(ix, text, operation, busy, cx)
            }
            _ => div().into_any_element(),
        }
    }

    fn block_view(
        &self,
        ix: usize,
        text: &Text,
        operation: &Operation,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = palette(cx);
        let (ours, theirs) = (&operation.ours, &operation.theirs);
        let count = text.merged.blocks.len();
        let chosen = text.merged.chosen(ix);
        let resolved = text.merged.is_resolved(ix);
        let status = match chosen {
            _ if !resolved => "Not resolved".to_string(),
            Some(Choice::Ours) => format!("Using {ours}"),
            Some(Choice::Theirs) => format!("Using {theirs}"),
            Some(Choice::Both) => "Using both".into(),
            None => "Edited by hand".into(),
        };
        let title = format!("Conflict {} of {count}", ix + 1);
        let button = |id: &'static str, label, choice| {
            let on = resolved && chosen == Some(choice);
            Button::new(SharedString::from(format!("{id}:{ix}")))
                .small()
                .label(label)
                .when(on, |button| button.primary().icon(IconName::Check))
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose(ix, choice, window, cx);
                }))
        };
        let side = |id: &str, label: &'static str, name: &str, content: &str, tint, button| {
            let lines = content.lines().count();
            let mut shown: String = content
                .split_inclusive('\n')
                .take(SHOWN)
                .collect::<String>()
                .replace('\r', "");
            if lines > SHOWN {
                shown += &format!("… and {} more lines", lines - SHOWN);
            }
            let shown = shown.trim_end_matches('\n').to_string();
            v_flex()
                .id(SharedString::from(format!("{id}:{ix}")))
                .role(Role::Group)
                .aria_label(format!("{label} {name}\n{shown}"))
                .test_support()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .h(px(34.))
                        .pl(px(12.))
                        .pr(px(6.))
                        .gap(px(8.))
                        .border_b_1()
                        .border_color(palette.line)
                        .child(div().text_color(palette.muted).child(label))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_medium()
                                .child(name.to_string()),
                        )
                        .child(button),
                )
                .child(match content.is_empty() {
                    true => div()
                        .px(px(12.))
                        .py(px(8.))
                        .text_color(palette.muted)
                        .child("These lines don't exist on this side.")
                        .into_any_element(),
                    false => div()
                        .id(SharedString::from(format!("{id}-text:{ix}")))
                        .bg(tint)
                        .max_h(px(200.))
                        .overflow_scroll()
                        .px(px(12.))
                        .py(px(6.))
                        .font_family(MONO)
                        .text_size(px(12.))
                        .line_height(px(19.))
                        .whitespace_nowrap()
                        .child(shown)
                        .into_any_element(),
                })
        };
        let block = &text.merged.blocks[ix];
        let ours_side = side(
            "ours",
            "Ours",
            ours,
            &block.ours,
            palette.branch_label.0,
            button("use-ours", "Use ours", Choice::Ours),
        );
        let theirs_side = side(
            "theirs",
            "Theirs",
            theirs,
            &block.theirs,
            palette.tag_label.0,
            button("use-theirs", "Use theirs", Choice::Theirs),
        );
        v_flex()
            .flex_none()
            .border_b_1()
            .border_color(palette.line)
            .child(
                h_flex()
                    .id(SharedString::from(format!("conflict:{ix}")))
                    .role(Role::ListBoxOption)
                    .aria_label(format!("{title}, {status}"))
                    .aria_selected(ix == self.block)
                    .test_support()
                    .h(px(32.))
                    .pl(px(10.))
                    .pr(px(6.))
                    .gap(px(8.))
                    .bg(palette.panel)
                    .border_b_1()
                    .border_color(palette.line)
                    .border_l_2()
                    .when(ix == self.block, |bar| bar.bg(palette.selected))
                    .child(div().font_semibold().child(title))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(match resolved {
                                true => palette.passed,
                                false => palette.warning,
                            })
                            .child(status),
                    )
                    .child(button("use-both", "Use both", Choice::Both))
                    .on_click(cx.listener(move |this, _, _, cx| this.go_to(ix, cx))),
            )
            .child(
                h_flex()
                    .items_stretch()
                    .child(ours_side)
                    .child(div().w(px(1.)).bg(palette.line))
                    .child(theirs_side),
            )
            .into_any_element()
    }

    fn result_view(
        &self,
        file: &File,
        text: &Text,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = palette(cx);
        let left = text.merged.unresolved();
        let done = file.resolved && !text.edited();
        let note = match left {
            _ if done => "Saved. You can still change it.".to_string(),
            0 => "Editable. No conflicts left in this file".to_string(),
            1 => "Editable. 1 conflict left in this file".to_string(),
            left => format!("Editable. {left} conflicts left in this file"),
        };
        v_flex()
            .size_full()
            .border_t_1()
            .border_color(palette.line)
            .child(
                h_flex()
                    .flex_none()
                    .h(px(34.))
                    .pl(px(12.))
                    .pr(px(6.))
                    .gap(px(8.))
                    .bg(palette.panel)
                    .border_b_1()
                    .border_color(palette.line)
                    .child(div().font_semibold().child("Result"))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(palette.muted)
                            .child(note),
                    )
                    .child(
                        Button::new("mark-resolved")
                            .small()
                            .primary()
                            .label(match file.resolved {
                                true => "Save changes",
                                false => "Mark resolved",
                            })
                            .disabled(busy || done || left > 0 || text.newer.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.mark_resolved(cx))),
                    ),
            )
            .children(text.newer.as_ref().map(|_| {
                h_flex()
                    .id("changed-on-disk")
                    .role(Role::Alert)
                    .aria_label("This file changed on disk while you were editing it.")
                    .test_support()
                    .flex_none()
                    .px(px(12.))
                    .py(px(6.))
                    .gap(px(8.))
                    .bg(palette.raised)
                    .border_b_1()
                    .border_color(palette.line)
                    .child(icon(IconName::TriangleAlert, palette.warning))
                    .child(
                        div()
                            .flex_1()
                            .child("This file changed on disk while you were editing it."),
                    )
                    .child(
                        Button::new("keep-mine")
                            .small()
                            .label("Keep my edits")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.settle(true, window, cx);
                            })),
                    )
                    .child(
                        Button::new("use-disk")
                            .small()
                            .label("Use the file on disk")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.settle(false, window, cx);
                            })),
                    )
            }))
            .child(
                div().flex_1().min_h_0().child(
                    Editor::new(&text.editor)
                        .aria_label("Result")
                        .appearance(false)
                        .disabled(busy)
                        .h_full()
                        .font_family(MONO)
                        .text_size(px(12.)),
                ),
            )
            .into_any_element()
    }

    /// For files that can't be edited: keep one version, or none.
    fn sides_view(
        &self,
        file: &File,
        operation: &Operation,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = palette(cx);
        let (ours, theirs) = (&operation.ours, &operation.theirs);
        let (about, choices): (String, Vec<(&'static str, String, Choice)>) =
            match file.conflict.kind {
                _ if file.resolved => ("This file is resolved.".into(), Vec::new()),
                ConflictKind::Text | ConflictKind::Binary => (
                    "This file can't be merged line by line. Keep one whole version.".into(),
                    vec![
                        ("keep-ours", format!("Use ours ({ours})"), Choice::Ours),
                        (
                            "keep-theirs",
                            format!("Use theirs ({theirs})"),
                            Choice::Theirs,
                        ),
                    ],
                ),
                ConflictKind::DeletedByUs => (
                    format!("{ours} deleted this file and {theirs} changed it."),
                    vec![
                        ("keep-file", "Keep file".into(), Choice::Theirs),
                        ("delete-file", "Delete file".into(), Choice::Ours),
                    ],
                ),
                ConflictKind::DeletedByThem => (
                    format!("{theirs} deleted this file and {ours} changed it."),
                    vec![
                        ("keep-file", "Keep file".into(), Choice::Ours),
                        ("delete-file", "Delete file".into(), Choice::Theirs),
                    ],
                ),
                ConflictKind::DeletedByBoth => (
                    "Both sides deleted or renamed this file.".into(),
                    vec![("delete-file", "Delete file".into(), Choice::Ours)],
                ),
            };
        v_flex()
            .p(px(16.))
            .gap(px(12.))
            .child(
                div()
                    .id("about-file")
                    .role(Role::Label)
                    .aria_label(about.clone())
                    .test_support()
                    .text_color(palette.muted)
                    .child(about),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .children(choices.into_iter().map(|(id, label, choice)| {
                        Button::new(id)
                            .small()
                            .label(label)
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.keep(choice, window, cx);
                            }))
                    })),
            )
    }

    fn file_view(&self, file: &File, operation: &Operation, cx: &mut Context<Self>) -> AnyElement {
        let palette = palette(cx);
        let busy = self.state.read(cx).busy.is_some();
        let count = file.text.as_ref().map(|text| text.merged.blocks.len());
        let count = count.unwrap_or(0);
        let step = |id: &'static str, label, key, forward: bool| {
            Button::new(id)
                .ghost()
                .small()
                .label(label)
                .child(Kbd::label(key))
                .on_click(cx.listener(move |this, _, _, cx| this.step(forward, cx)))
        };
        let bar = h_flex()
            .flex_none()
            .h(px(36.))
            .pl(px(12.))
            .pr(px(8.))
            .gap(px(8.))
            .border_b_1()
            .border_color(palette.line)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(MONO)
                    .text_size(px(12.))
                    .child(file.conflict.path.display().to_string()),
            )
            .when(count > 1, |bar| {
                bar.child(step("previous-conflict", "Previous", "K", false))
                    .child(step("next-conflict", "Next", "J", true))
            });
        let view = v_flex().size_full().child(bar);
        let Some(text) = &file.text else {
            return view
                .child(self.sides_view(file, operation, busy, cx))
                .into_any_element();
        };
        let result = self.result_view(file, text, busy, cx);
        if count == 0 {
            return view
                .child(div().flex_1().min_h_0().child(result))
                .into_any_element();
        }
        view.child(
            div().flex_1().min_h_0().child(
                v_resizable("file")
                    .child(
                        resizable_panel().size_range(px(110.)..Pixels::MAX).child(
                            div()
                                .relative()
                                .size_full()
                                .child(
                                    list(
                                        self.list.clone(),
                                        cx.processor(|this, ix, _, cx| this.block_at(ix, cx)),
                                    )
                                    .size_full(),
                                )
                                .vertical_scrollbar(&self.list),
                        ),
                    )
                    .child(
                        resizable_panel()
                            .size(px(300.))
                            .size_range(px(110.)..Pixels::MAX)
                            .child(result),
                    ),
            ),
        )
        .into_any_element()
    }
}

impl Render for Resolver {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let shown = self
            .text()
            .map(|text| (text.editor.entity_id(), text.merged.blocks.len()));
        if shown.map(|(id, _)| id) != self.listed {
            self.listed = shown.map(|(id, _)| id);
            self.list.reset(shown.map_or(0, |(_, count)| count));
        }
        let operation = self.step.as_ref().map(|(_, operation)| operation);
        let label = operation.map(title).unwrap_or_default();
        let main = match (self.files.get(self.current), operation) {
            (Some(file), Some(operation)) => self.file_view(file, operation, cx),
            _ => div()
                .p(px(16.))
                .text_color(palette.muted)
                .child("There are no conflicts left. Continue to finish, or use the command box.")
                .into_any_element(),
        };
        h_flex()
            .id("resolver")
            .role(Role::Group)
            .aria_label(label)
            .test_support()
            .size_full()
            .items_stretch()
            .bg(palette.background)
            .child(self.file_list(cx))
            .child(div().flex_1().min_w_0().h_full().child(main))
    }
}

fn unchanged(git: &Git, path: &Path, disk: Option<u64>) -> Result<(), GitError> {
    if on_disk(git, path) == disk {
        return Ok(());
    }
    Err(GitError::Failed {
        args: Vec::new(),
        code: 1,
        message: format!(
            "{} changed on disk, so it was not overwritten.",
            path.display()
        ),
    })
}

fn name(kind: OperationKind) -> &'static str {
    match kind {
        OperationKind::Merge => "merge",
        OperationKind::Rebase => "rebase",
        OperationKind::CherryPick => "cherry-pick",
        OperationKind::Revert => "revert",
        OperationKind::Other => "change",
    }
}

fn title(operation: &Operation) -> String {
    let Operation { ours, theirs, .. } = operation;
    match operation.kind {
        OperationKind::Merge => format!("Merging {theirs} into {ours}"),
        OperationKind::Rebase => format!("Rebasing {theirs} onto {ours}"),
        OperationKind::CherryPick => format!("Cherry-picking {theirs} onto {ours}"),
        OperationKind::Revert => {
            let commit = theirs.strip_prefix("before ").unwrap_or(theirs);
            format!("Reverting {commit} on {ours}")
        }
        OperationKind::Other => format!("Conflicts on {ours}"),
    }
}

fn step_text(operation: &Operation) -> String {
    let subject = &operation.subject;
    match (operation.kind, operation.step) {
        (OperationKind::Merge | OperationKind::Other, _) => String::new(),
        (_, Some((now, last))) if subject.is_empty() => format!("Commit {now} of {last}"),
        (_, Some((now, last))) => format!("Commit {now} of {last}: {subject}"),
        (_, None) => subject.clone(),
    }
}
