//! Everything that talks to the installed `git` program.

mod runner;

pub use runner::{Git, GitError, Output, Running, Stopper};
pub mod actions;
pub mod command;
pub mod conflict;
mod log;
mod refs;
mod status;
pub mod worktree;

pub use log::{Commit, Log, PAGE, read_log, read_log_with};
pub use refs::{
    Branch, Main, Refs, RemoteBranch, Tag, Track, ahead_behind, merged_into, read_refs,
};
pub use status::{Head, Status, read_status};
