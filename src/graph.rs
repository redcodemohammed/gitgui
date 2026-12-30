//! Places commits on lanes and decides how the lines between them run.

use std::collections::{HashMap, HashSet};

use crate::git::Commit;

/// Height of a row in pixels.
pub const ROW: f32 = 27.0;
const LANE: f32 = 16.0;
const LEFT: f32 = 12.0;
const BEND: f32 = 44.0;
/// Closest a line may come to a commit it doesn't belong to.
const CLEAR: f32 = 7.0;
const COLORS: usize = 5;

/// A line from a commit down to one of its parents: an optional bend into
/// `lane`, a straight run, and an optional bend out of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub from: usize,
    /// `None` when the parent isn't loaded; the line runs off the bottom.
    pub to: Option<usize>,
    pub from_lane: usize,
    pub lane: usize,
    pub to_lane: usize,
    /// Heights of the two bends in pixels, 0 for none.
    pub start: f32,
    pub end: f32,
    pub color: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    Line(Point, Point),
    /// Start, two control points, end.
    Curve(Point, Point, Point, Point),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// The lane of each commit.
    pub lanes: Vec<usize>,
    pub edges: Vec<Edge>,
    /// For each row, the edges that cross or touch it.
    pub by_row: Vec<Vec<u32>>,
    /// Number of lanes used.
    pub width: usize,
}

/// Centre of a lane.
pub fn x(lane: usize) -> f32 {
    LEFT + LANE * lane as f32
}

/// Centre of a row.
pub fn y(row: usize) -> f32 {
    ROW * (row as f32 + 0.5)
}

pub fn lane_color(lane: usize) -> usize {
    lane % COLORS
}

impl Segment {
    fn bend(from: Point, to: Point) -> Segment {
        let reach = (to.y - from.y) * 0.55;
        Segment::Curve(
            from,
            Point {
                y: from.y + reach,
                ..from
            },
            Point {
                y: to.y - reach,
                ..to
            },
            to,
        )
    }

    /// The point at `t`, from 0 at the start to 1 at the end.
    pub fn at(&self, t: f32) -> Point {
        let u = 1.0 - t;
        match *self {
            Segment::Line(a, b) => Point {
                x: u * a.x + t * b.x,
                y: u * a.y + t * b.y,
            },
            Segment::Curve(a, b, c, d) => {
                let mix = |a: f32, b: f32, c: f32, d: f32| {
                    u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
                };
                Point {
                    x: mix(a.x, b.x, c.x, d.x),
                    y: mix(a.y, b.y, c.y, d.y),
                }
            }
        }
    }
}

impl Edge {
    /// What to draw, from top to bottom, in a graph of `rows` rows.
    pub fn segments(&self, rows: usize) -> Vec<Segment> {
        let (first, middle, last) = (x(self.from_lane), x(self.lane), x(self.to_lane));
        let top = y(self.from);
        let bottom = self.to.map_or(ROW * rows as f32, y);
        let point = |x, y| Point { x, y };
        let mut segments = Vec::with_capacity(3);
        if self.start > 0.0 {
            segments.push(Segment::bend(
                point(first, top),
                point(middle, top + self.start),
            ));
        }
        if bottom - self.end > top + self.start {
            segments.push(Segment::Line(
                point(middle, top + self.start),
                point(middle, bottom - self.end),
            ));
        }
        if self.end > 0.0 {
            segments.push(Segment::bend(
                point(middle, bottom - self.end),
                point(last, bottom),
            ));
        }
        segments
    }
}

/// `commits` must list children before their parents. Lane 0 follows the first
/// parents of `main_tip`, or of the newest commit when that isn't loaded.
pub fn layout(commits: &[Commit], main_tip: Option<&str>) -> Layout {
    let rows: HashMap<&str, usize> = commits
        .iter()
        .enumerate()
        .map(|(row, commit)| (commit.sha.as_str(), row))
        .collect();
    let main_row = main_tip.and_then(|sha| rows.get(sha).copied()).unwrap_or(0);
    let mut main = HashSet::new();
    let mut next = commits.get(main_row);
    while let Some(commit) = next {
        main.insert(commit.sha.as_str());
        let parent = commit.parents.first();
        next = parent.and_then(|sha| Some(&commits[*rows.get(sha.as_str())?]));
    }

    // The commit each lane is waiting for.
    let mut waiting: Vec<Option<&str>> = vec![None];
    let mut lanes = Vec::with_capacity(commits.len());
    // Each line, with its place among the parents and the lane it runs in.
    let mut lines: Vec<(usize, usize, &str, usize)> = Vec::new();
    for (row, commit) in commits.iter().enumerate() {
        let sha = commit.sha.as_str();
        let lane = if main.contains(sha) {
            0
        } else {
            let mine = waiting.iter().position(|waits| *waits == Some(sha));
            mine.unwrap_or_else(|| free_lane(&mut waiting))
        };
        lanes.push(lane);
        for waits in &mut waiting {
            if *waits == Some(sha) {
                *waits = None;
            }
        }
        for (place, parent) in commit.parents.iter().map(String::as_str).enumerate() {
            let run = if place == 0 {
                lane
            } else if let Some(shared) = waiting.iter().position(|waits| *waits == Some(parent)) {
                shared
            } else if rows.get(parent) == Some(&main_row) {
                0
            } else {
                free_lane(&mut waiting)
            };
            waiting[run] = Some(parent);
            lines.push((row, place, parent, run));
        }
    }

    let mut by_row = vec![Vec::new(); commits.len()];
    let mut edges = Vec::with_capacity(lines.len());
    for (from, place, parent, run) in lines {
        let to = rows.get(parent).copied().filter(|to| *to > from);
        let edge = connect(from, to, run, place == 0, &lanes);
        for row in &mut by_row[from..=to.unwrap_or(commits.len() - 1)] {
            row.push(edges.len() as u32);
        }
        edges.push(edge);
    }
    Layout {
        lanes,
        edges,
        by_row,
        width: if commits.is_empty() { 0 } else { waiting.len() },
    }
}

/// Lane 0 is kept for the main branch.
fn free_lane(waiting: &mut Vec<Option<&str>>) -> usize {
    let free = waiting.iter().skip(1).position(Option::is_none);
    free.map_or_else(
        || {
            waiting.push(None);
            waiting.len() - 1
        },
        |lane| lane + 1,
    )
}

fn connect(from: usize, to: Option<usize>, run: usize, first: bool, lanes: &[usize]) -> Edge {
    let from_lane = lanes[from];
    let to_lane = to.map_or(run, |to| lanes[to]);
    let mut edge = Edge {
        from,
        to,
        from_lane,
        lane: run,
        to_lane,
        start: 0.0,
        end: 0.0,
        color: lane_color(run),
    };
    if to == Some(from + 1) {
        // No row in between to run through.
        if from_lane != to_lane {
            edge.lane = to_lane;
            edge.start = ROW;
        } else {
            edge.lane = from_lane;
        }
        if !first {
            edge.color = lane_color(edge.lane);
        }
        return edge;
    }
    let below = to.map_or(lanes.len(), |to| to) - from;
    let both = from_lane != run && run != to_lane;
    let room = ROW * below as f32 / if both { 2.0 } else { 1.0 };
    let bend = |top: f32, height: f32, left: usize, right: usize, row: usize| {
        let a = Point { x: x(left), y: top };
        let b = Point {
            x: x(right),
            y: top + height,
        };
        let curve = Segment::bend(a, b);
        let Some(lane) = lanes.get(row) else {
            return height;
        };
        let clear = (0..=50).all(|step| {
            let point = curve.at(step as f32 / 50.0);
            (point.x - x(*lane)).hypot(point.y - y(row)) >= CLEAR
        });
        if clear { height } else { ROW }
    };
    let height = room.min(BEND);
    if from_lane != run {
        edge.start = bend(y(from), height, from_lane, run, from + 1);
    }
    if let Some(to) = to.filter(|_| run != to_lane) {
        edge.end = bend(y(to) - height, height, run, to_lane, to - 1);
    }
    edge
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOCKUP: &str = "e91c4d7:b27f0a3 4ad08e2:77c1b90 b27f0a3:c6e5512 90f3ab1:d5518ce,3fe7a64 77c1b90:d5518ce 3fe7a64:8b20c9d
        c6e5512:d5518ce 8b20c9d:1c9e4b8 d5518ce:1c9e4b8 5e6f3d0:41b7da9 1c9e4b8:a7710fe a7710fe:41b7da9,62d0e1f
        62d0e1f:9c3b5a4 41b7da9:e08a7f6 9c3b5a4:e08a7f6 e08a7f6:27d4c1b 27d4c1b:b3f9e62 b3f9e62:6a1d8c0,f4407be
        f4407be:0d72e95 6a1d8c0:0d72e95 0d72e95:58ae3c2 58ae3c2:";

    fn commits(text: &str) -> Vec<Commit> {
        text.split_whitespace()
            .map(|item| {
                let (sha, parents) = item.split_once(':').unwrap();
                Commit {
                    sha: sha.into(),
                    parents: parents
                        .split(',')
                        .filter(|p| !p.is_empty())
                        .map(String::from)
                        .collect(),
                    author: String::new(),
                    time: 0,
                    subject: String::new(),
                }
            })
            .collect()
    }

    #[test]
    fn matches_the_mockup() {
        let layout = layout(&commits(MOCKUP), Some("90f3ab1"));
        assert_eq!(
            layout.lanes,
            [
                1, 2, 1, 0, 2, 3, 1, 3, 0, 1, 0, 0, 2, 0, 2, 0, 0, 0, 1, 0, 0, 0
            ]
        );
        assert_eq!(layout.width, 4);
    }

    /// Points along everything an edge draws.
    fn points(edge: &Edge, rows: usize) -> Vec<Point> {
        let mut all = Vec::new();
        for segment in edge.segments(rows) {
            for step in 0..=100 {
                all.push(segment.at(step as f32 / 100.0));
            }
        }
        all
    }

    fn assert_clear(layout: &Layout) {
        for edge in &layout.edges {
            for point in points(edge, layout.lanes.len()) {
                for (row, lane) in layout.lanes.iter().enumerate() {
                    if row == edge.from || Some(row) == edge.to {
                        continue;
                    }
                    let distance = (point.x - x(*lane)).hypot(point.y - y(row));
                    assert!(distance >= 7.0, "{edge:?} passes row {row}");
                }
            }
        }
    }

    #[test]
    fn a_line_never_touches_another_commit() {
        let layout = layout(&commits(MOCKUP), Some("90f3ab1"));
        assert_clear(&layout);
        let bent = layout.edges.iter().filter(|e| e.start + e.end > 0.0);
        assert_eq!(bent.count(), 9);
        let merge = layout.edges.iter().find(|e| e.from == 3 && e.to == Some(5));
        assert_eq!(merge.unwrap().start, ROW);
    }

    #[test]
    fn every_edge_is_one_unbroken_line_between_its_commits() {
        let layout = layout(&commits(MOCKUP), Some("90f3ab1"));
        for edge in &layout.edges {
            let segments = edge.segments(layout.lanes.len());
            let first = segments.first().unwrap().at(0.0);
            let last = segments.last().unwrap().at(1.0);
            assert_eq!((first.x, first.y), (x(edge.from_lane), y(edge.from)));
            assert_eq!((last.x, last.y), (x(edge.to_lane), y(edge.to.unwrap())));
            for pair in segments.windows(2) {
                let (end, start) = (pair[0].at(1.0), pair[1].at(0.0));
                assert!((end.x - start.x).hypot(end.y - start.y) < 0.01);
            }
        }
    }

    #[test]
    fn merging_an_older_main_commit_goes_around_newer_ones() {
        // f merges m1 while m3 and m2 are drawn between them on lane 0.
        let layout = layout(&commits("f:e,m1 m3:m2 m2:m1 e:m1 m1:m0 m0:"), Some("m3"));
        assert_eq!(layout.lanes, [1, 0, 0, 1, 0, 0]);
        assert_clear(&layout);
        let merge = layout.edges.iter().find(|e| e.from == 0 && e.to == Some(4));
        let merge = merge.unwrap();
        assert_eq!((merge.lane, merge.to_lane), (2, 0));
        assert!(merge.start > 0.0 && merge.end > 0.0);
    }

    #[test]
    fn unloaded_parents_run_off_the_bottom() {
        let layout = layout(&commits("c:b b:a"), Some("c"));
        assert_eq!(layout.edges[1].to, None);
        assert_eq!(layout.by_row[1].len(), 2);
    }

    #[test]
    fn an_octopus_merge_has_one_edge_per_parent() {
        let layout = layout(&commits("m:a,b,c a:r b:r c:r r:"), Some("m"));
        let from_merge = layout.edges.iter().filter(|e| e.from == 0);
        assert_eq!(from_merge.map(|e| e.to_lane).collect::<Vec<_>>(), [0, 1, 2]);
    }

    #[test]
    fn a_second_merge_of_a_branch_reuses_its_lane() {
        let layout = layout(&commits("n:m,b m:a,b b:a a:"), Some("n"));
        assert_eq!(layout.width, 2);
        assert_eq!(layout.lanes, [0, 0, 1, 0]);
    }

    #[test]
    fn two_unrelated_roots_do_not_connect() {
        let layout = layout(&commits("a: b:"), Some("a"));
        assert!(layout.edges.is_empty());
        assert_eq!(layout.lanes, [0, 1]);
    }

    #[test]
    fn lane_zero_is_used_when_main_is_not_loaded() {
        assert_eq!(layout(&commits("b:a a:"), None).lanes, [0, 0]);
        assert_eq!(layout(&commits("b:a a:"), Some("old")).lanes, [0, 0]);
    }

    #[test]
    fn ten_thousand_commits_lay_out_quickly() {
        let text: String = (0..10_000).map(|n| format!("c{n}:c{} ", n + 20)).collect();
        let commits = commits(&text);
        let start = std::time::Instant::now();
        let layout = layout(&commits, Some("c0"));
        assert_eq!(layout.width, 20);
        assert!(start.elapsed().as_secs_f32() < 1.0);
    }
}
