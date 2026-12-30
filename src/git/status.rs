use super::{Git, GitError};

#[derive(Clone, Debug, PartialEq)]
pub enum Head {
    Branch(String),
    Detached(String),
    /// A branch without commits.
    Unborn(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub head: Head,
    /// Files that differ from the last commit, new ones included.
    pub changed: usize,
}

pub fn read_status(git: &Git) -> Result<Status, GitError> {
    let out = git.read(&["status", "--porcelain=v2", "--branch", "-z"])?;
    let (mut sha, mut branch, mut changed) = (String::new(), String::new(), 0);
    let mut entries = out.split(|byte| *byte == 0).map(String::from_utf8_lossy);
    while let Some(entry) = entries.next() {
        if let Some(value) = entry.strip_prefix("# branch.oid ") {
            sha = value.to_string();
        } else if let Some(value) = entry.strip_prefix("# branch.head ") {
            branch = value.to_string();
        } else if entry.starts_with("2 ") {
            changed += 1;
            // A rename is followed by its old path.
            entries.next();
        } else if entry.starts_with(['1', 'u', '?']) {
            changed += 1;
        }
    }
    let head = match (sha.as_str(), branch.as_str()) {
        ("(initial)", _) => Head::Unborn(branch),
        (_, "(detached)") => Head::Detached(sha),
        _ => Head::Branch(branch),
    };
    Ok(Status { head, changed })
}
