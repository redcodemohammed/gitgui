//! More folders of one repository, each with its own branch checked out.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::actions::{Commits, Done, commits_outside, prefer_branch, refused};
use super::runner::path_from;
use super::{Git, GitError};

#[derive(Clone, Debug, PartialEq)]
pub struct Worktree {
    pub path: PathBuf,
    /// Empty while its branch has no commit.
    pub sha: String,
    /// `None` when no branch is checked out.
    pub branch: Option<String>,
    /// The folder the repository was made in.
    pub main: bool,
    /// The one that is open here.
    pub current: bool,
    /// Why it is locked, or nothing if nobody said.
    pub locked: Option<String>,
    /// Its folder isn't there any more.
    pub gone: bool,
}

/// What a new worktree has checked out.
#[derive(Clone, Debug, PartialEq)]
pub enum Checkout {
    Branch(String),
    New { name: String, start: String },
}

/// What is only in a worktree and nowhere else.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loss {
    pub files: Vec<String>,
    pub commits: Commits,
}

/// The main folder comes first, unless the repository is bare.
pub fn read_worktrees(git: &Git) -> Result<Vec<Worktree>, GitError> {
    // `-z` would need git 2.36.
    let out = git.read(&[
        "-c",
        "core.quotePath=false",
        "worktree",
        "list",
        "--porcelain",
    ])?;
    let dirs = git.read_text(&[
        "rev-parse",
        "--path-format=absolute",
        "--git-dir",
        "--git-common-dir",
    ])?;
    let in_main = dirs.lines().next() == dirs.lines().nth(1);
    let here = real(git.root());
    let mut all: Vec<Worktree> = Vec::new();
    let mut bare = false;
    for line in out.split(|byte| *byte == b'\n') {
        if let Some(path) = line.strip_prefix(b"worktree ") {
            all.push(Worktree {
                path: path_from(path),
                sha: String::new(),
                branch: None,
                main: all.is_empty(),
                current: false,
                locked: None,
                gone: false,
            });
        }
        let Some(tree) = all.last_mut() else { continue };
        let line = String::from_utf8_lossy(line);
        let (key, value) = line.split_once(' ').unwrap_or((&line, ""));
        match key {
            "HEAD" if value.contains(|digit| digit != '0') => tree.sha = value.into(),
            "branch" => {
                let name = value.strip_prefix("refs/heads/").unwrap_or(value);
                tree.branch = Some(name.into());
            }
            "locked" => tree.locked = Some(unquote(value)),
            "prunable" => tree.gone = true,
            "bare" => bare = true,
            _ => {}
        }
    }
    if let Some(main) = all.first_mut() {
        if in_main {
            // Git may name a folder that only holds its own files.
            main.path = git.root().to_path_buf();
        } else if bare || !main.path.join(".git").exists() {
            all.remove(0);
        }
    }
    // Git lists them in no particular order.
    all.sort_by(|a, b| (!a.main, &a.path).cmp(&(!b.main, &b.path)));
    for tree in &mut all {
        tree.current = match in_main {
            true => tree.main,
            false => !tree.main && real(&tree.path) == here,
        };
        tree.gone |= !tree.path.exists();
    }
    Ok(all)
}

fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Undoes the quotes git puts around a reason with special characters.
fn unquote(text: &str) -> String {
    let inner = text.strip_prefix('"').and_then(|it| it.strip_suffix('"'));
    let Some(inner) = inner else {
        return text.to_string();
    };
    let mut plain = String::new();
    let mut rest = inner.chars();
    while let Some(next) = rest.next() {
        plain.push(match next {
            '\\' => match rest.next() {
                Some('n' | 't' | 'r') => ' ',
                Some(other) => other,
                None => break,
            },
            other => other,
        });
    }
    plain
}

/// What would be gone for good without this worktree. Ignored files don't count.
pub fn loss(git: &Git, tree: &Worktree) -> Result<Loss, GitError> {
    let commits = match tree.branch {
        None if !tree.sha.is_empty() => commits_outside(git, &tree.sha, &[])?,
        _ => Vec::new(),
    };
    if tree.gone {
        let files = Vec::new();
        return Ok(Loss { files, commits });
    }
    let status = ["status", "--porcelain", "-z", "--untracked-files=normal"];
    let mut args = vec![OsStr::new("-C"), tree.path.as_os_str()];
    args.extend(status.iter().map(OsStr::new));
    let out = git.read(&args)?;
    let mut entries = out.split(|byte| *byte == 0).map(String::from_utf8_lossy);
    let mut files = Vec::new();
    while let Some(entry) = entries.next() {
        let Some((kind, path)) = entry.split_at_checked(3) else {
            continue;
        };
        files.push(path.to_string());
        if kind.contains(['R', 'C']) {
            // It is followed by its old path.
            entries.next();
        }
    }
    Ok(Loss { files, commits })
}

fn on(git: &Git, action: &[&str], path: &Path) -> Done {
    let mut args = vec![OsStr::new("worktree")];
    args.extend(action.iter().map(OsStr::new));
    args.push(path.as_os_str());
    git.write(&args)
}

pub fn add(git: &Git, path: &Path, what: &Checkout) -> Done {
    let path = path.as_os_str();
    match what {
        Checkout::Branch(name) => git.write(&[
            OsStr::new("worktree"),
            OsStr::new("add"),
            path,
            OsStr::new(name),
        ]),
        Checkout::New { name, start } => {
            let start = prefer_branch(git, start);
            let options = ["worktree", "add", "--no-track", "-b", name];
            let mut args: Vec<_> = options.iter().map(OsStr::new).collect();
            args.extend([path, OsStr::new(&start)]);
            git.write(&args)
        }
    }
}

/// Deletes the folder. Without `force`, git refuses if files would be lost.
pub fn remove(git: &Git, path: &Path, force: bool) -> Done {
    match force {
        true => on(git, &["remove", "--force"], path),
        false => on(git, &["remove"], path),
    }
}

pub fn lock(git: &Git, path: &Path) -> Done {
    on(git, &["lock"], path)
}

pub fn unlock(git: &Git, path: &Path) -> Done {
    on(git, &["unlock"], path)
}

pub fn move_to(git: &Git, from: &Path, to: &Path) -> Done {
    // Git would put it inside a folder that exists.
    if let Some(problem) = folder_problem(to, true) {
        return Err(refused(problem.into()));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let args = [OsStr::new("worktree"), OsStr::new("move"), from.as_os_str()];
    git.write(&[&args[..], &[to.as_os_str()]].concat())
}

/// Drops every entry whose folder is gone, unless it is locked.
pub fn prune(git: &Git) -> Done {
    git.write(&["worktree", "prune"])
}

/// A folder for this branch beside the repository's own.
pub fn suggested_folder(repository: &Path, branch: &str) -> PathBuf {
    let name = repository.file_name().unwrap_or_default().to_string_lossy();
    repository.with_file_name(format!("{name}-{}", branch.replace('/', "-")))
}

/// Why a worktree can't be put there.
pub fn folder_problem(path: &Path, moving: bool) -> Option<&'static str> {
    if !path.is_absolute() {
        return Some("Type the whole path, starting with / or ~/.");
    }
    let empty = || {
        path.read_dir()
            .is_ok_and(|mut files| files.next().is_none())
    };
    match path.exists() {
        true if moving => Some("This folder already exists."),
        true if !empty() => Some("There is already something in this folder."),
        _ => None,
    }
}
