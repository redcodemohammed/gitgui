//! The commit list with the graph beside it.

use std::ops::Range;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::gitea::{checks_icon, checks_text};
use super::theme::{MONO, Palette, age, icon, narrow, now, palette};
use super::window::{MainWindow, short};
use crate::app::{Label, Selection, Snapshot};
use crate::graph::{self, ROW, Segment};

/// Older commits start loading this many rows before the end.
const AHEAD: usize = 100;
/// Labels shown on one commit; the rest are counted.
const LABELS: usize = 3;

#[derive(Clone, Copy)]
struct Columns {
    graph: Pixels,
    facts: bool,
    checks: bool,
}

impl MainWindow {
    pub(super) fn graph(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let snapshot = self.state.read(cx).snapshot.clone();
        let snapshot = snapshot.expect("a repository is open");
        let column = Columns {
            graph: graph_width(&snapshot),
            // The details panel shows these too.
            facts: !narrow(window),
            checks: self.state.read(cx).gitea.is_some(),
        };
        let head = |text: &'static str| {
            div()
                .flex_none()
                .text_size(px(12.))
                .font_medium()
                .text_color(palette.faint)
                .child(text)
        };
        let header = h_flex()
            .flex_none()
            .h(px(32.))
            .pr(px(16.))
            .gap(px(16.))
            .border_b_1()
            .border_color(palette.line)
            .child(head("Graph").w(column.graph).pl(px(8.)))
            .child(head("Description").flex_1())
            .when(column.facts, |row| row.child(head("Author").w(px(130.))))
            .when(column.checks, |row| {
                row.child(
                    head("CI")
                        .id("ci-column")
                        .role(Role::ColumnHeader)
                        .aria_label("CI")
                        .test_support()
                        .w(px(22.)),
                )
            })
            .when(column.facts, |row| row.child(head("Commit").w(px(72.))))
            .child(head("Age").w(px(42.)).text_right());

        let body = if snapshot.log.commits.is_empty() {
            v_flex()
                .id("no-commits")
                .role(Role::Label)
                .aria_label("No commits yet")
                .test_support()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(5.))
                .child(div().font_medium().child("No commits yet"))
                .child(
                    div()
                        .text_color(palette.muted)
                        .child("Branches and tags appear here after the first commit."),
                )
                .into_any_element()
        } else {
            let selected = self.state.read(cx).selected_sha();
            let selected = selected.and_then(|sha| snapshot.rows.get(sha).copied());
            let count = snapshot.log.commits.len();
            let shown = snapshot.clone();
            div()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list(
                        "graph",
                        count,
                        cx.processor(move |this, range: Range<usize>, _, cx| {
                            if range.end + AHEAD >= count {
                                let state = this.state.clone();
                                cx.defer(move |cx| {
                                    state.update(cx, |state, cx| state.load_more(cx))
                                });
                            }
                            let now = now();
                            let commits = &shown.log.commits[range.clone()];
                            this.want_checks(commits.iter().map(|it| it.sha.as_str()), cx);
                            range
                                .map(|row| {
                                    this.commit_row(
                                        &shown,
                                        row,
                                        selected == Some(row),
                                        column,
                                        now,
                                        cx,
                                    )
                                    .into_any_element()
                                })
                                .collect()
                        }),
                    )
                    .with_decoration(Lines {
                        snapshot,
                        selected,
                        column: column.graph,
                    })
                    .track_scroll(&self.graph_scroll)
                    .size_full()
                    .test_support(),
                )
                .vertical_scrollbar(&self.graph_scroll)
                .into_any_element()
        };
        v_flex().size_full().child(header).child(body)
    }

    fn commit_row(
        &self,
        snapshot: &Snapshot,
        row: usize,
        selected: bool,
        column: Columns,
        now: i64,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = palette(cx);
        let commit = &snapshot.log.commits[row];
        let labels = snapshot.labels.get(&commit.sha);
        let labels = labels.map(Vec::as_slice).unwrap_or_default();
        let mut name = commit.subject.clone();
        for label in labels {
            name += ", ";
            name += label.text();
        }
        let gitea = self.state.read(cx).gitea.as_ref();
        let checks = gitea.and_then(|gitea| gitea.checks(&commit.sha));
        if let Some(checks) = checks {
            name += ", ";
            name += checks_text(checks);
        }
        let sha = commit.sha.clone();
        let menu = self.menu_for(Selection::Commit(sha.clone()), cx);
        let cell = || div().flex_none().text_color(palette.muted).truncate();
        h_flex()
            .id(SharedString::from(format!("commit:{sha}")))
            .role(Role::ListBoxOption)
            .aria_label(name)
            .aria_selected(selected)
            .test_support()
            .h(px(ROW))
            .w_full()
            .pr(px(16.))
            .gap(px(16.))
            .border_b_1()
            .border_color(palette.row_line)
            .when(selected, |row| row.bg(palette.selected))
            .when(!selected, |row| row.hover(|row| row.bg(palette.panel)))
            .child(div().flex_none().w(column.graph))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .overflow_hidden()
                    .children(labels.iter().take(LABELS).map(|label| chip(label, palette)))
                    .when(labels.len() > LABELS, |cell| {
                        cell.child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(palette.muted)
                                .child(format!("+{}", labels.len() - LABELS)),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(60.))
                            .truncate()
                            .when(selected, |text| text.font_medium())
                            .child(commit.subject.clone()),
                    ),
            )
            .when(column.facts, |row| {
                row.child(cell().w(px(130.)).child(commit.author.clone()))
            })
            .when(column.checks, |row| {
                let mark = checks.map(|checks| checks_icon(checks, cx));
                row.child(cell().w(px(22.)).children(mark))
            })
            .when(column.facts, |row| {
                row.child(
                    cell()
                        .w(px(72.))
                        .font_family(MONO)
                        .text_size(px(12.5))
                        .child(short(&commit.sha).to_string()),
                )
            })
            .child(cell().w(px(42.)).text_right().child(age(now - commit.time)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select(Selection::Commit(sha.clone()), cx);
            }))
            .context_menu(menu)
    }
}

/// The column fits its lines up to a limit, then cuts them off.
fn graph_width(snapshot: &Snapshot) -> Pixels {
    px(graph::x(snapshot.layout.width).clamp(92., 270.))
}

fn chip(label: &Label, palette: &Palette) -> impl IntoElement {
    let (name, colors) = match label {
        Label::Head => (IconName::GitCommitHorizontal, Some(palette.current_label)),
        Label::Branch { current: true, .. } => (IconName::GitBranch, Some(palette.current_label)),
        Label::Branch { .. } => (IconName::GitBranch, Some(palette.branch_label)),
        Label::Remote(_) => (IconName::Cloud, None),
        Label::Tag(_) => (IconName::Tag, Some(palette.tag_label)),
    };
    let text = colors.map_or(palette.muted, |(_, text)| text);
    h_flex()
        .flex_none()
        .max_w(px(240.))
        .h(px(22.))
        .px(px(8.))
        .gap(px(5.))
        .rounded(px(5.))
        .text_size(px(12.))
        .font_medium()
        .text_color(text)
        .map(|chip| match colors {
            Some((background, _)) => chip.bg(background),
            None => chip.border_1().border_color(palette.line),
        })
        .child(icon(name, text).size(px(12.)))
        .child(div().min_w_0().truncate().child(label.text().to_string()))
}

/// Draws the lines and dots over the whole list at once, so nothing shows
/// where one row meets the next.
struct Lines {
    snapshot: Arc<Snapshot>,
    selected: Option<usize>,
    column: Pixels,
}

impl UniformListDecoration for Lines {
    fn compute(
        &self,
        visible: Range<usize>,
        bounds: Bounds<Pixels>,
        scroll: Point<Pixels>,
        _: Pixels,
        _: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let palette = palette(cx);
        let (snapshot, selected) = (self.snapshot.clone(), self.selected);
        // The list's first row is at `bounds`, which scrolls away; the window
        // onto it stays put.
        let origin = bounds.origin;
        let window_onto = Bounds::new(origin - scroll, size(self.column, bounds.size.height));
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                window.with_content_mask(
                    Some(ContentMask {
                        bounds: window_onto,
                    }),
                    |window| paint(&snapshot, visible, selected, origin, palette, window),
                );
            },
        )
        .size_full()
        .into_any_element()
    }
}

fn paint(
    snapshot: &Snapshot,
    visible: Range<usize>,
    selected: Option<usize>,
    origin: Point<Pixels>,
    palette: &Palette,
    window: &mut Window,
) {
    let layout = &snapshot.layout;
    let rows = snapshot.log.commits.len();
    let at = |p: graph::Point| origin + point(px(p.x), px(p.y));
    // Only what is near the window: a line can be thousands of rows long.
    let top = graph::y(visible.start) - ROW * 2.;
    let bottom = graph::y(visible.end) + ROW * 2.;

    let mut edges: Vec<u32> = layout.by_row[visible.clone()]
        .iter()
        .flatten()
        .copied()
        .collect();
    edges.sort_unstable();
    edges.dedup();
    for edge in edges {
        let edge = &layout.edges[edge as usize];
        let mut path = PathBuilder::stroke(px(2.));
        let mut drawing = false;
        for segment in edge.segments(rows) {
            let (from, to) = match segment {
                Segment::Line(from, to) | Segment::Curve(from, _, _, to) => (from, to),
            };
            if to.y < top || from.y > bottom {
                continue;
            }
            let clip = |p: graph::Point| match segment {
                Segment::Line(..) => graph::Point {
                    y: p.y.clamp(top, bottom),
                    ..p
                },
                Segment::Curve(..) => p,
            };
            if !drawing {
                path.move_to(at(clip(from)));
                drawing = true;
            }
            match segment {
                Segment::Line(_, to) => path.line_to(at(clip(to))),
                Segment::Curve(_, a, b, to) => path.cubic_bezier_to(at(to), at(a), at(b)),
            }
        }
        if let Some(path) = drawing.then(|| path.build().ok()).flatten() {
            window.paint_path(path, palette.lanes[edge.color]);
        }
    }

    for row in visible {
        let lane = layout.lanes[row];
        let color = palette.lanes[graph::lane_color(lane)];
        let is_selected = selected == Some(row);
        let radius = px(if is_selected { 6. } else { 5. });
        let center = at(graph::Point {
            x: graph::x(lane),
            y: graph::y(row),
        });
        let bounds = Bounds::centered_at(center, size(radius * 2., radius * 2.));
        let inside = match (snapshot.log.commits[row].parents.len() > 1, is_selected) {
            (false, _) => color,
            (true, true) => palette.selected,
            (true, false) => palette.background,
        };
        window.paint_quad(quad(
            bounds,
            radius,
            inside,
            px(2.),
            color,
            BorderStyle::default(),
        ));
    }
}
