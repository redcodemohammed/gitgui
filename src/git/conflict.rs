//! Merges, rebases, cherry-picks and reverts that stopped, and the files to fix.

use std::ffi::OsStr;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::runner::path_from;
use super::{Git, GitError, Head, Output, read_status};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OperationKind {
    Merge,
    Rebase,
    CherryPick,
    Revert,
    /// Conflicts with nothing to continue afterwards, such as from `stash pop`.
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Operation {
    pub kind: OperationKind,
    /// What each side of a conflict is called.
    pub ours: String,
    pub theirs: String,
    /// Which commit of how many a rebase is at.
    pub step: Option<(u32, u32)>,
    /// Subject of the commit being applied.
    pub subject: String,
}

pub fn read_operation(git: &Git) -> Result<Option<Operation>, GitError> {
    let paths = git.read(&[
        "rev-parse",
        "--git-path",
        "MERGE_HEAD",
        "--git-path",
        "rebase-merge",
        "--git-path",
        "rebase-apply",
        "--git-path",
        "CHERRY_PICK_HEAD",
        "--git-path",
        "REVERT_HEAD",
        "--git-path",
        "sequencer",
    ])?;
    let paths: Vec<PathBuf> = paths
        .split(|byte| *byte == b'\n')
        .map(|path| git.root().join(path_from(path)))
        .collect();
    let [merge, rebase, apply, pick, revert, sequencer, ..] = paths.as_slice() else {
        return Ok(None);
    };
    let read = |path: &Path| {
        let text = fs::read_to_string(path).ok()?;
        Some(text.lines().next().unwrap_or_default().to_string())
    };
    let ours = || -> Result<String, GitError> {
        Ok(match read_status(git)?.head {
            Head::Branch(name) | Head::Unborn(name) => name,
            Head::Detached(sha) => short(git, &sha),
        })
    };

    for (dir, now, last) in [(rebase, "msgnum", "end"), (apply, "next", "last")] {
        let Some(onto) = read(&dir.join("onto")) else {
            continue;
        };
        let number = |name| read(&dir.join(name))?.parse().ok();
        let head = read(&dir.join("head-name")).unwrap_or_default();
        let theirs = match head.strip_prefix("refs/heads/") {
            Some(branch) => branch.to_string(),
            None => read(&dir.join("orig-head")).map_or(head, |sha| short(git, &sha)),
        };
        return Ok(Some(Operation {
            kind: OperationKind::Rebase,
            ours: name_of(git, &onto, None),
            theirs,
            step: number(now).zip(number(last)),
            subject: subject(git, "REBASE_HEAD"),
        }));
    }
    let simple = |kind, theirs, subject| {
        Ok(Some(Operation {
            kind,
            ours: ours()?,
            theirs,
            step: None,
            subject,
        }))
    };
    if let Some(sha) = read(merge) {
        let theirs = name_of(git, &sha, Some(&ours()?));
        return simple(OperationKind::Merge, theirs, subject(git, &sha));
    }
    if let Some(sha) = read(pick) {
        let theirs = short(git, &sha);
        return simple(OperationKind::CherryPick, theirs, subject(git, &sha));
    }
    if let Some(sha) = read(revert) {
        let theirs = format!("before {}", short(git, &sha));
        return simple(OperationKind::Revert, theirs, subject(git, &sha));
    }
    // Between two commits of a longer cherry-pick or revert.
    if let Some(next) = read(&sequencer.join("todo")) {
        let kind = match next.starts_with("revert") {
            true => OperationKind::Revert,
            false => OperationKind::CherryPick,
        };
        return simple(kind, "next commit".into(), String::new());
    }
    if git.read(&["ls-files", "--unmerged", "-z"])?.is_empty() {
        return Ok(None);
    }
    simple(
        OperationKind::Other,
        "incoming changes".into(),
        String::new(),
    )
}

fn short(git: &Git, sha: &str) -> String {
    let short = git.read_text(&["rev-parse", "--short", sha]);
    short.unwrap_or_else(|_| sha.chars().take(7).collect())
}

fn subject(git: &Git, commit: &str) -> String {
    let args = ["log", "-1", "--no-show-signature", "--format=%s", commit];
    git.read_text(&args).unwrap_or_default()
}

/// A branch or tag at `sha`, other than `not`, or its short hash.
fn name_of(git: &Git, sha: &str, not: Option<&str>) -> String {
    let refs = git
        .read_text(&[
            "for-each-ref",
            &format!("--points-at={sha}"),
            "--format=%(refname)",
        ])
        .unwrap_or_default();
    for kind in ["refs/heads/", "refs/remotes/", "refs/tags/"] {
        let mut names = refs.lines().filter_map(|name| name.strip_prefix(kind));
        let found = names.find(|name| Some(*name) != not && !name.ends_with("/HEAD"));
        if let Some(name) = found {
            return name.to_string();
        }
    }
    short(git, sha)
}

fn step(git: &Git, action: &str) -> Result<Output, GitError> {
    let command = match read_operation(git)?.map(|operation| operation.kind) {
        Some(OperationKind::Merge) => "merge",
        Some(OperationKind::Rebase) => "rebase",
        Some(OperationKind::CherryPick) => "cherry-pick",
        Some(OperationKind::Revert) => "revert",
        Some(OperationKind::Other) | None => return Ok(Output::default()),
    };
    // Accepts the message git prepared.
    git.write_with_editor(&[command, action], "true")
}

pub fn continue_operation(git: &Git) -> Result<Output, GitError> {
    step(git, "--continue")
}

/// Leaves out the commit being applied. A merge can't skip.
pub fn skip_operation(git: &Git) -> Result<Output, GitError> {
    step(git, "--skip")
}

pub fn abort_operation(git: &Git) -> Result<Output, GitError> {
    step(git, "--abort")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Conflicted {
    pub path: PathBuf,
    pub kind: ConflictKind,
    /// Mode and object of our side and their side, where the file exists.
    sides: [Option<(String, String)>; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ConflictKind {
    /// Has conflict blocks to resolve, or had them.
    Text,
    /// Can only be resolved by keeping one side.
    Binary,
    DeletedByUs,
    DeletedByThem,
    DeletedByBoth,
}

pub fn conflicted(git: &Git) -> Result<Vec<Conflicted>, GitError> {
    let out = git.read(&["ls-files", "--unmerged", "-z"])?;
    let mut files: Vec<Conflicted> = Vec::new();
    for entry in out.split(|byte| *byte == 0) {
        let Some(tab) = entry.iter().position(|byte| *byte == b'\t') else {
            continue;
        };
        let path = path_from(&entry[tab + 1..]);
        let info = String::from_utf8_lossy(&entry[..tab]);
        let fields: Vec<&str> = info.split(' ').collect();
        let &[mode, object, stage] = fields.as_slice() else {
            continue;
        };
        if files.last().is_none_or(|file| file.path != path) {
            files.push(Conflicted {
                path,
                kind: ConflictKind::DeletedByBoth,
                sides: [None, None],
            });
        }
        let side = match stage {
            "2" => 0,
            "3" => 1,
            _ => continue,
        };
        if let Some(file) = files.last_mut() {
            file.sides[side] = Some((mode.to_string(), object.to_string()));
        }
    }
    for file in &mut files {
        file.kind = match &file.sides {
            [None, None] => ConflictKind::DeletedByBoth,
            [None, Some(_)] => ConflictKind::DeletedByUs,
            [Some(_), None] => ConflictKind::DeletedByThem,
            [Some(ours), Some(theirs)] if is_text(git, &file.path, ours, theirs) => {
                ConflictKind::Text
            }
            _ => ConflictKind::Binary,
        };
    }
    Ok(files)
}

fn is_text(git: &Git, path: &Path, ours: &(String, String), theirs: &(String, String)) -> bool {
    if !ours.0.starts_with("100") || !theirs.0.starts_with("100") {
        return false;
    }
    let full = git.root().join(path);
    if !full.is_file() || full.is_symlink() {
        return false;
    }
    let Ok(content) = fs::read(&full) else {
        return false;
    };
    if content.contains(&0) || std::str::from_utf8(&content).is_err() {
        return false;
    }
    // Git leaves our version in place, without marks, when told not to merge a file.
    let args = [
        OsStr::new("hash-object"),
        OsStr::new("--"),
        path.as_os_str(),
    ];
    let untouched = git
        .read(&args)
        .is_ok_and(|hash| hash.trim_ascii_end() == ours.1.as_bytes());
    !untouched
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Choice {
    Ours,
    Theirs,
    Both,
}

/// Writes the finished text and marks the file resolved.
pub fn resolve_text(git: &Git, path: &Path, text: &str) -> Result<(), GitError> {
    fs::write(git.root().join(path), text)?;
    on_path(git, &["add"], path)
}

/// Keeps one side as it is, which can mean deleting the file.
pub fn resolve_side(git: &Git, file: &Conflicted, choice: Choice) -> Result<(), GitError> {
    let (side, flag) = match choice {
        Choice::Ours => (0, "--ours"),
        Choice::Theirs => (1, "--theirs"),
        Choice::Both => {
            return Err(GitError::Failed {
                args: Vec::new(),
                code: 1,
                message: "Only one side of this file can be kept.".into(),
            });
        }
    };
    match &file.sides[side] {
        None => on_path(git, &["rm", "--quiet", "--force"], &file.path),
        // A submodule has no content here, only the commit it points at.
        Some((mode, object)) if mode == "160000" => {
            let info = format!("{mode},{object}");
            on_path(git, &["update-index", "--cacheinfo", &info], &file.path)
        }
        Some(_) => {
            on_path(git, &["checkout", flag], &file.path)?;
            on_path(git, &["add"], &file.path)
        }
    }
}

fn on_path(git: &Git, command: &[&str], path: &Path) -> Result<(), GitError> {
    let mut args = vec![OsStr::new("--literal-pathspecs")];
    args.extend(command.iter().map(OsStr::new));
    if command[0] != "update-index" {
        args.push(OsStr::new("--"));
    }
    args.push(path.as_os_str());
    git.write(&args).map(drop)
}

/// The two versions of one conflict.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub ours: String,
    pub theirs: String,
}

/// A conflicted file while it is being fixed: its text, and where each
/// conflict went as the text changes.
#[derive(Clone, Debug, PartialEq)]
pub struct Merged {
    pub blocks: Vec<Block>,
    text: String,
    regions: Vec<Range<usize>>,
    line_end: &'static str,
}

impl Merged {
    pub fn parse(text: &str) -> Merged {
        let mut merged = Merged {
            blocks: Vec::new(),
            text: String::new(),
            regions: Vec::new(),
            line_end: if text.contains("\r\n") { "\r\n" } else { "\n" },
        };
        // Plain text, then a block, and so on. The placeholders need the total.
        let mut plain = vec![String::new()];
        let mut rest = text;
        while let Some(line) = rest.split_inclusive('\n').next() {
            let parsed = is_mark(line, '<').then(|| read_block(&rest[line.len()..]));
            if let Some(Some((block, length))) = parsed {
                merged.blocks.push(block);
                plain.push(String::new());
                rest = &rest[line.len() + length..];
            } else {
                if let Some(last) = plain.last_mut() {
                    last.push_str(line);
                }
                rest = &rest[line.len()..];
            }
        }
        for (index, part) in plain.iter().enumerate() {
            if index > 0 {
                let start = merged.text.len();
                merged.text += &merged.placeholder(index - 1);
                merged.regions.push(start..merged.text.len());
            }
            merged.text += part;
        }
        merged
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Where a conflict is in the text now.
    pub fn range(&self, block: usize) -> Range<usize> {
        self.regions[block].clone()
    }

    /// The line a conflict starts on now, counted from 0.
    pub fn line(&self, block: usize) -> usize {
        self.text[..self.regions[block].start].matches('\n').count()
    }

    fn mark(&self, block: usize) -> String {
        format!("<<<<<<< Conflict {} of {}", block + 1, self.blocks.len())
    }

    fn placeholder(&self, block: usize) -> String {
        let mark = self.mark(block);
        format!(
            "{mark}: choose a side above, or type here >>>>>>>{}",
            self.line_end
        )
    }

    fn version(&self, block: usize, choice: Choice) -> String {
        let Block { ours, theirs } = &self.blocks[block];
        match choice {
            Choice::Ours => ours.clone(),
            Choice::Theirs => theirs.clone(),
            Choice::Both => format!("{ours}{theirs}"),
        }
    }

    /// The side that is in the text now, unless it was edited or not chosen yet.
    pub fn chosen(&self, block: usize) -> Option<Choice> {
        let now = &self.text[self.range(block)];
        [Choice::Ours, Choice::Theirs, Choice::Both]
            .into_iter()
            .find(|choice| self.version(block, *choice) == now)
    }

    /// Whether choosing a side would throw away something typed by hand.
    pub fn edited(&self, block: usize) -> bool {
        self.text[self.range(block)] != self.placeholder(block) && self.chosen(block).is_none()
    }

    pub fn choose(&mut self, block: usize, choice: Choice) {
        let text = self.version(block, choice);
        let old = self.range(block);
        self.text.replace_range(old.clone(), &text);
        self.regions[block].end = old.start + text.len();
        for region in &mut self.regions[block + 1..] {
            region.start = region.start - old.len() + text.len();
            region.end = region.end - old.len() + text.len();
        }
    }

    pub fn unresolved(&self) -> usize {
        (0..self.blocks.len())
            .filter(|block| !self.is_resolved(*block))
            .count()
    }

    pub fn is_resolved(&self, block: usize) -> bool {
        !self.text.contains(&format!("{}:", self.mark(block)))
    }

    /// Takes over a text edited by hand, and moves the conflicts along.
    pub fn set_text(&mut self, text: &str) {
        let common = |a: &mut dyn Iterator<Item = char>, b: &mut dyn Iterator<Item = char>| {
            let same = a.zip(b).take_while(|(a, b)| a == b);
            same.map(|(a, _)| a.len_utf8()).sum::<usize>()
        };
        let start = common(&mut self.text.chars(), &mut text.chars());
        let tail = common(
            &mut self.text[start..].chars().rev(),
            &mut text[start..].chars().rev(),
        );
        // `start..old_end` became `start..new_end`.
        let (old_end, new_end) = (self.text.len() - tail, text.len() - tail);
        let mut floor = 0;
        for region in &mut self.regions {
            let moved = |at: usize| at - old_end + new_end;
            *region = if region.end <= start {
                region.clone()
            } else if region.start >= old_end {
                moved(region.start)..moved(region.end)
            } else {
                let end = match region.end > old_end {
                    true => moved(region.end),
                    false => new_end,
                };
                region.start.min(start)..end
            };
            region.start = region.start.max(floor);
            region.end = region.end.max(region.start);
            floor = region.end;
        }
        self.text = text.to_string();
    }
}

/// Seven of `mark`, then a blank or the end of the line.
fn is_mark(line: &str, mark: char) -> bool {
    let line = line.trim_end_matches(['\r', '\n']);
    let rest = line.trim_start_matches(mark);
    line.len() - rest.len() == 7 && (rest.is_empty() || rest.starts_with(' '))
}

/// Reads up to the closing mark, and returns how long that was.
fn read_block(text: &str) -> Option<(Block, usize)> {
    let (mut ours, mut theirs) = (String::new(), String::new());
    let mut length = 0;
    let mut part = '<';
    for line in text.split_inclusive('\n') {
        length += line.len();
        let is_divider = is_mark(line, '=') && line.trim_end().len() == 7;
        match part {
            '<' if is_mark(line, '|') => part = '|',
            '<' | '|' if is_divider => part = '=',
            '<' => ours.push_str(line),
            '|' => {}
            _ if is_mark(line, '>') => return Some((Block { ours, theirs }, length)),
            _ => theirs.push_str(line),
        }
    }
    None
}
