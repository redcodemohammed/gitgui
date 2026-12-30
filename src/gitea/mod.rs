//! Pull requests and checks from a Gitea server.
//!
//! The access token is never written to a file, a log or an error message.

mod client;
mod remote;
mod token;

use std::collections::{HashMap, HashSet};

use crate::git::Commit;

pub use client::{Checks, Client, GiteaError, Pull};
pub use remote::{RepoId, match_remote, server_address};
pub use token::{Keyring, SessionOnly, StoreError, Token, TokenStore};

/// Which of the commits can be reached from a remote branch or tag.
pub fn pushed(commits: &[Commit], remote_tips: &[String]) -> HashSet<String> {
    let parents: HashMap<_, _> = commits
        .iter()
        .map(|commit| (commit.sha.as_str(), &commit.parents))
        .collect();
    let mut found = HashSet::new();
    let mut open: Vec<&str> = remote_tips.iter().map(String::as_str).collect();
    while let Some(sha) = open.pop() {
        let Some(parents) = parents.get(sha) else {
            continue;
        };
        if found.insert(sha.to_string()) {
            open.extend(parents.iter().map(String::as_str));
        }
    }
    found
}
