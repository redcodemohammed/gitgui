use super::{Git, GitError};

/// Commits loaded at a time.
pub const PAGE: usize = 1000;

#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    pub sha: String,
    pub parents: Vec<String>,
    pub author: String,
    pub time: i64,
    pub subject: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Log {
    pub commits: Vec<Commit>,
    /// Older commits were left out.
    pub more: bool,
}

/// The newest `count` commits of all branches and tags.
pub fn read_log(git: &Git, count: usize) -> Result<Log, GitError> {
    read_log_with(git, count, &[])
}

/// Like [`read_log`], and also starts from these commits if they exist.
pub fn read_log_with(git: &Git, count: usize, also: &[&str]) -> Result<Log, GitError> {
    let limit = format!("--max-count={}", count + 1);
    let mut args = vec![
        "log",
        "--date-order",
        "-z",
        "--no-show-signature",
        "--format=%H%x1f%P%x1f%an%x1f%at%x1f%s",
        &limit,
        "--branches",
        "--remotes",
        "--tags",
    ];
    // Git refuses a HEAD that has no commit yet.
    if git
        .read(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
        .is_ok()
    {
        args.push("HEAD");
    }
    args.push("--ignore-missing");
    args.extend(also);
    args.push("--");
    let out = git.read(&args)?;
    let mut commits: Vec<Commit> = out
        .split(|byte| *byte == 0)
        .filter_map(|record| parse(&String::from_utf8_lossy(record)))
        .collect();
    let more = commits.len() > count;
    commits.truncate(count);
    Ok(Log { commits, more })
}

fn parse(record: &str) -> Option<Commit> {
    let mut fields = record.splitn(5, '\x1f');
    Some(Commit {
        sha: fields.next().filter(|sha| !sha.is_empty())?.to_string(),
        parents: fields
            .next()?
            .split_whitespace()
            .map(str::to_string)
            .collect(),
        author: fields.next()?.to_string(),
        time: fields.next()?.parse().ok()?,
        subject: fields.next()?.to_string(),
    })
}
