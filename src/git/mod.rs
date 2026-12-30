//! Everything that talks to the installed `git` program.

mod runner;

pub use runner::{Git, GitError, Output, Running, Stopper};
