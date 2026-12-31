//! What the buttons do. None of these stash, force a push, or ask first.

use super::{Git, GitError, Output};

pub(super) type Done = Result<Output, GitError>;

/// Git prefers a tag over a branch of the same name; the buttons mean the branch.
/// Write `refs/tags/…` to mean the tag.
pub(super) fn prefer_branch(git: &Git, name: &str) -> String {
    let exists = |full: &str| {
        git.read(&["rev-parse", "--verify", "--quiet", full])
            .is_ok()
    };
    if exists(&format!("refs/tags/{name}")) {
        for kind in ["heads", "remotes"] {
            if exists(&format!("refs/{kind}/{name}")) {
                return format!("{kind}/{name}");
            }
        }
    }
    name.to_string()
}

pub fn create_branch(git: &Git, name: &str, start: &str, switch: bool) -> Done {
    let start = &prefer_branch(git, start);
    if switch {
        git.write(&["switch", "--no-track", "-c", name, start])
    } else {
        git.write(&["branch", "--no-track", name, start])
    }
}

pub fn switch(git: &Git, name: &str) -> Done {
    git.write(&["switch", "--no-guess", name])
}

/// Creates a local branch that follows a remote one, and switches to it.
pub fn track_remote(git: &Git, remote: &str, name: &str) -> Done {
    let start = format!("refs/remotes/{remote}/{name}");
    git.write(&["switch", "--track", "-c", name, &start])
}

pub fn rename_branch(git: &Git, old: &str, new: &str) -> Done {
    git.write(&["branch", "-m", old, new])
}

/// Deletes even an unmerged branch: check [`unique_commits`] first.
pub fn delete_branch(git: &Git, name: &str) -> Done {
    git.write(&["branch", "-D", name])
}

pub fn set_upstream(git: &Git, branch: &str, upstream: Option<&str>) -> Done {
    match upstream {
        Some(upstream) => {
            let upstream = format!("--set-upstream-to={upstream}");
            git.write(&["branch", &upstream, branch])
        }
        None => git.write(&["branch", "--unset-upstream", branch]),
    }
}

/// Short hash and subject of commits.
pub type Commits = Vec<(String, String)>;

/// The commits no other branch or tag holds.
pub fn unique_commits(git: &Git, branch: &str) -> Result<Commits, GitError> {
    let exclude = format!("--exclude={}", escape_glob(branch));
    commits_outside(git, &format!("refs/heads/{branch}"), &[&exclude])
}

/// The commits that are hard to find again after leaving a detached HEAD for
/// `next`, which isn't known as a branch yet.
pub fn left_behind(git: &Git, next: Option<&str>) -> Result<Commits, GitError> {
    if git.read(&["symbolic-ref", "--quiet", "HEAD"]).is_ok() {
        return Ok(Vec::new());
    }
    commits_outside(git, "HEAD", next.as_slice())
}

pub(super) fn commits_outside(git: &Git, tip: &str, without: &[&str]) -> Result<Commits, GitError> {
    let mut args = vec![
        "log",
        "--no-show-signature",
        "--format=%h%x1f%s",
        tip,
        "--not",
    ];
    args.extend(without);
    args.extend(["--branches", "--remotes", "--tags", "--"]);
    let text = git.read_text(&args)?;
    let commits = text.lines().filter_map(|line| line.split_once('\x1f'));
    Ok(commits
        .map(|(sha, subject)| (sha.to_string(), subject.to_string()))
        .collect())
}

/// `--exclude` takes a pattern, and a branch name may hold a `]`.
fn escape_glob(name: &str) -> String {
    name.replace(']', "\\]")
}

pub fn merge(git: &Git, name: &str) -> Done {
    git.write_with_editor(&["merge", &prefer_branch(git, name)], "true")
}

pub fn rebase(git: &Git, onto: &str) -> Done {
    git.write(&["rebase", &prefer_branch(git, onto)])
}

pub fn create_tag(git: &Git, name: &str, target: &str, message: Option<&str>) -> Done {
    let target = &prefer_branch(git, target);
    match message {
        Some(message) => git.write(&[
            "tag",
            "--annotate",
            "--cleanup=whitespace",
            "-m",
            message,
            name,
            target,
        ]),
        None => git.write(&["tag", name, target]),
    }
}

/// Deletes a tag if it still is the one with this hash.
pub fn delete_tag(git: &Git, name: &str, sha: &str) -> Done {
    if git.read_text(&["rev-parse", "--verify", &format!("refs/tags/{name}")])? != sha {
        return Err(refused(format!(
            "{name} changed after you were asked, so it was not deleted."
        )));
    }
    git.write(&["tag", "-d", name])
}

pub fn push_tag(git: &Git, remote: &str, name: &str) -> Done {
    let tag = format!("refs/tags/{name}");
    git.write(&["push", remote, &format!("{tag}:{tag}")])
}

/// Deletes a tag on the remote if it is the one with this hash.
pub fn delete_remote_tag(git: &Git, remote: &str, name: &str, sha: &str) -> Done {
    delete_on(git, remote, &format!("refs/tags/{name}"), name, sha)
}

pub fn fetch(git: &Git) -> Done {
    git.write(&["fetch", "--all", "--prune"])
}

pub fn pull(git: &Git) -> Done {
    git.write_with_editor(&["pull"], "true")
}

pub fn push(git: &Git) -> Done {
    git.write(&["push"])
}

/// Pushes a branch for the first time and follows it from then on.
pub fn publish(git: &Git, remote: &str, branch: &str) -> Done {
    let branch = format!("refs/heads/{branch}");
    git.write(&["push", "-u", remote, &format!("{branch}:{branch}")])
}

/// Pushes a branch that follows another one.
pub fn push_branch(git: &Git, remote: &str, branch: &str) -> Done {
    let branch = format!("refs/heads/{branch}");
    git.write(&["push", remote, &format!("{branch}:{branch}")])
}

/// Deletes a branch on the remote if it still is at this commit.
pub fn delete_remote_branch(git: &Git, remote: &str, name: &str, sha: &str) -> Done {
    delete_on(git, remote, &format!("refs/heads/{name}"), name, sha)
}

fn delete_on(git: &Git, remote: &str, full: &str, name: &str, sha: &str) -> Done {
    // The remote compares by itself, so nothing can come in between.
    let lease = format!("--force-with-lease={full}:{sha}");
    git.write(&["push", &lease, remote, "--delete", full])
        .map_err(|error| {
            let there = git.read_text(&["ls-remote", remote, full]);
            let there = there.unwrap_or_default();
            if there.is_empty() || there.starts_with(sha) {
                return error;
            }
            refused(format!(
                "{name} changed on {remote} and isn't what is shown here any more, so it was not \
                 deleted. Fetch to see what is there now."
            ))
        })
}

pub(super) fn refused(message: String) -> GitError {
    GitError::Failed {
        args: Vec::new(),
        code: 1,
        message,
    }
}

/// Where a branch without an upstream would go. `None` when it isn't clear.
pub fn publish_remote(git: &Git, branch: &str) -> Result<Option<String>, GitError> {
    let remotes = git.read_text(&["remote"])?;
    let known = |name: &String| remotes.lines().any(|remote| remote == name);
    for key in [
        &format!("branch.{branch}.pushRemote") as &str,
        "remote.pushDefault",
    ] {
        let set = git.read_text(&["config", "--get", key]).ok().filter(known);
        if set.is_some() {
            return Ok(set);
        }
    }
    if remotes.lines().count() == 1 {
        return Ok(Some(remotes));
    }
    Ok(Some("origin".to_string()).filter(known))
}

pub fn valid_branch_name(git: &Git, name: &str) -> bool {
    // `check-ref-format` expands `@{-1}` to the previous branch.
    let checked = git.read_text(&["check-ref-format", "--branch", name]);
    name != "HEAD" && checked.is_ok_and(|checked| checked == name)
}

pub fn valid_tag_name(git: &Git, name: &str) -> bool {
    let full = format!("refs/tags/{name}");
    !name.starts_with('-') && git.read(&["check-ref-format", &full]).is_ok()
}
