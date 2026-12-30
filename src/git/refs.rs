use std::collections::HashSet;

use super::{Git, GitError};

#[derive(Clone, Debug, PartialEq)]
pub struct Branch {
    pub name: String,
    pub sha: String,
    /// Short name, such as `origin/main`.
    pub upstream: Option<String>,
    pub track: Track,
    pub time: i64,
    pub current: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Track {
    None,
    InSync,
    Diverged {
        ahead: u32,
        behind: u32,
    },
    /// The upstream was deleted.
    Gone,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RemoteBranch {
    pub remote: String,
    pub name: String,
    pub sha: String,
    pub time: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub name: String,
    /// What the tag itself is: its own object if it is annotated.
    pub sha: String,
    pub commit: String,
    pub annotated: bool,
    pub time: i64,
}

/// The branch others are compared with.
#[derive(Clone, Debug, PartialEq)]
pub struct Main {
    pub name: String,
    pub sha: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Refs {
    pub local: Vec<Branch>,
    pub remote: Vec<RemoteBranch>,
    pub tags: Vec<Tag>,
    pub remotes: Vec<String>,
    pub main: Option<Main>,
}

const FORMAT: &str = "--format=%(refname)%1f%(objectname)%1f%(*objectname)%1f%(upstream)%1f%(upstream:track,nobracket)%1f%(creatordate:unix)%1f%(HEAD)%1f%(symref)";

pub fn read_refs(git: &Git) -> Result<Refs, GitError> {
    let remotes = git.read_text(&["remote"])?;
    let mut refs = Refs {
        remotes: remotes.lines().map(str::to_string).collect(),
        ..Refs::default()
    };
    let list = git.read_text(&[
        "for-each-ref",
        FORMAT,
        "refs/heads",
        "refs/remotes",
        "refs/tags",
    ])?;
    let mut default_branch = None;
    for line in list.lines() {
        let fields: Vec<&str> = line.split('\x1f').collect();
        let &[full, sha, peeled, upstream, track, time, head, symbolic] = fields.as_slice() else {
            continue;
        };
        let time = time.parse().unwrap_or(0);
        if let Some(name) = full.strip_prefix("refs/heads/") {
            refs.local.push(Branch {
                name: name.to_string(),
                sha: sha.to_string(),
                upstream: (!upstream.is_empty()).then(|| short(upstream)),
                track: parse_track(upstream, track),
                time,
                current: head == "*",
            });
        } else if let Some(rest) = full.strip_prefix("refs/remotes/") {
            let (remote, name) = split_remote(rest, &refs.remotes);
            if name == "HEAD" && !symbolic.is_empty() {
                if remote == "origin" {
                    let target = symbolic.strip_prefix("refs/remotes/origin/");
                    default_branch = target.map(str::to_string);
                }
                continue;
            }
            refs.remote.push(RemoteBranch {
                remote: remote.to_string(),
                name: name.to_string(),
                sha: sha.to_string(),
                time,
            });
        } else if let Some(name) = full.strip_prefix("refs/tags/") {
            refs.tags.push(Tag {
                name: name.to_string(),
                sha: sha.to_string(),
                commit: if peeled.is_empty() { sha } else { peeled }.to_string(),
                annotated: !peeled.is_empty(),
                time,
            });
        }
    }
    refs.tags.sort_by_key(|tag| std::cmp::Reverse(tag.time));
    refs.main = find_main(&refs, default_branch.as_deref());
    Ok(refs)
}

fn find_main(refs: &Refs, default_branch: Option<&str>) -> Option<Main> {
    let local = |name: &str| {
        let branch = refs.local.iter().find(|branch| branch.name == name)?;
        Some(Main {
            name: branch.name.clone(),
            sha: branch.sha.clone(),
        })
    };
    let remote = |name: &str| {
        let mut all = refs.remote.iter();
        let branch = all.find(|branch| branch.remote == "origin" && branch.name == name)?;
        Some(Main {
            name: format!("origin/{name}"),
            sha: branch.sha.clone(),
        })
    };
    default_branch
        .and_then(|name| local(name).or_else(|| remote(name)))
        .or_else(|| local("main"))
        .or_else(|| local("master"))
}

/// Remote names may hold slashes, so the longest known one wins.
fn split_remote<'a>(rest: &'a str, remotes: &[String]) -> (&'a str, &'a str) {
    remotes
        .iter()
        .filter(|remote| {
            rest.strip_prefix(remote.as_str())
                .is_some_and(|tail| tail.starts_with('/'))
        })
        .max_by_key(|remote| remote.len())
        .map(|remote| (&rest[..remote.len()], &rest[remote.len() + 1..]))
        .or_else(|| rest.split_once('/'))
        .unwrap_or((rest, ""))
}

fn short(full: &str) -> String {
    full.strip_prefix("refs/remotes/")
        .or_else(|| full.strip_prefix("refs/heads/"))
        .unwrap_or(full)
        .to_string()
}

fn parse_track(upstream: &str, text: &str) -> Track {
    if upstream.is_empty() {
        return Track::None;
    }
    if text == "gone" {
        return Track::Gone;
    }
    let count = |word: &str| {
        text.split(", ")
            .find_map(|part| part.strip_prefix(word)?.trim().parse().ok())
            .unwrap_or(0)
    };
    match (count("ahead"), count("behind")) {
        (0, 0) => Track::InSync,
        (ahead, behind) => Track::Diverged { ahead, behind },
    }
}

/// Commits only on `branch`, and only on `base`.
pub fn ahead_behind(git: &Git, branch: &str, base: &str) -> Result<(u32, u32), GitError> {
    let range = format!("{branch}...{base}");
    let text = git.read_text(&["rev-list", "--left-right", "--count", &range, "--"])?;
    let mut counts = text.split_whitespace().map(|n| n.parse().unwrap_or(0));
    Ok((counts.next().unwrap_or(0), counts.next().unwrap_or(0)))
}

/// Local branches whose commits are all in `base`.
pub fn merged_into(git: &Git, base: &str) -> Result<HashSet<String>, GitError> {
    let merged = format!("--merged={base}");
    let format = "--format=%(refname:lstrip=2)";
    let text = git.read_text(&["for-each-ref", &merged, format, "refs/heads"])?;
    Ok(text.lines().map(str::to_string).collect())
}
