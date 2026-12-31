//! What the app knows, and how it gets it without blocking the window.

mod gitea;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use gpui_kit::{AppContext, Context, EventEmitter, SharedString};

use crate::git::actions::{self, Commits, left_behind, publish_remote, unique_commits};
use crate::git::command::risk;
use crate::git::conflict::{
    ConflictKind, Conflicted, Merged, Operation, conflicted, fingerprint, mark_sizes, on_disk,
    read_operation,
};
use crate::git::worktree::{self, Checkout, Loss, Worktree, read_worktrees};
use crate::git::{
    Commit, Git, GitError, Head, Log, PAGE, Refs, Status, Stopper, ahead_behind, merged_into,
    read_log_with, read_refs, read_status,
};
use crate::gitea::{Keyring, TokenStore};
use crate::graph::{self, Layout};
use crate::settings::Settings;
use crate::transcript::Transcript;

pub use gitea::{Access, GiteaState, Head as PullHead, OnServer, Publish};

/// Everything read from a repository at one moment.
#[derive(Debug)]
pub struct Snapshot {
    pub refs: Refs,
    /// The folders of this repository, the main one first if there is one.
    pub worktrees: Vec<Worktree>,
    pub status: Status,
    pub operation: Option<Operation>,
    pub conflicts: Vec<Conflict>,
    /// Whether going on would make a commit without changes.
    pub nothing_to_commit: bool,
    pub log: Log,
    pub layout: Layout,
    /// Row of each commit.
    pub rows: HashMap<String, usize>,
    /// Branches and tags on each commit.
    pub labels: HashMap<String, Vec<Label>>,
    /// Local branches that are part of the main one.
    pub merged: HashSet<String>,
    pub fetched: Option<SystemTime>,
    /// Where new branches and tags are pushed. `None` when it isn't clear.
    pub publish_to: Option<String>,
    /// The Gitea server that was connected when this was read.
    pub server: Option<String>,
    /// The repository there, if this is one of its.
    pub on_server: Option<OnServer>,
}

/// A file to fix before a merge or the like can go on.
#[derive(Clone, Debug, PartialEq)]
pub struct Conflict {
    pub file: Conflicted,
    /// What is on disk, if it can be edited.
    pub text: Option<String>,
    /// Tells whether the file on disk is another one now.
    pub disk: Option<u64>,
    /// How many characters its conflict marks have.
    mark: usize,
    /// Both whole versions, if they are needed to understand the marks.
    versions: Option<[String; 2]>,
}

impl Conflict {
    pub fn merged(&self) -> Option<Merged> {
        let text = self.text.as_ref()?;
        Some(Merged::read(text, self.mark, self.versions.as_ref()))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Label {
    /// The commit that is checked out, when no branch is.
    Head,
    Branch {
        name: String,
        current: bool,
    },
    /// The text is only the remote when its branch sits next to the local one.
    Remote(String),
    Tag(String),
}

impl Label {
    pub fn text(&self) -> &str {
        match self {
            Label::Head => "HEAD",
            Label::Branch { name, .. } | Label::Remote(name) | Label::Tag(name) => name,
        }
    }
}

impl Snapshot {
    pub fn read(git: &Git, count: usize, server: Option<String>) -> Result<Snapshot, GitError> {
        let refs = read_refs(git)?;
        let status = read_status(git)?;
        let worktrees = read_worktrees(git)?;
        // The commits of these are on no branch, so nothing else finds them.
        let loose = worktrees.iter().filter(|tree| tree.branch.is_none());
        let loose: Vec<_> = loose.map(|tree| tree.sha.as_str()).collect();
        let log = read_log_with(git, count, &loose)?;
        let main = refs.main.as_ref().map(|main| main.sha.as_str());
        let merged = match main {
            Some(sha) => merged_into(git, sha)?,
            None => HashSet::new(),
        };
        let fetched = git
            .read_text(&["rev-parse", "--git-path", "FETCH_HEAD"])
            .ok()
            .and_then(|path| git.root().join(path).metadata().ok()?.modified().ok());
        let current = match &status.head {
            Head::Branch(name) => name,
            _ => "HEAD",
        };
        let operation = read_operation(git)?;
        let conflicts = match operation {
            Some(_) => read_conflicts(git)?,
            None => Vec::new(),
        };
        let staged = || git.read(&["diff", "--cached", "--name-only"]);
        let publish_to = publish_remote(git, current)?;
        let on_server = match &server {
            Some(server) => {
                let remotes = git.read_text(&["remote", "-v"])?;
                let to = publish_to.as_deref();
                gitea::on_server(server, &remotes, to, &log.commits, &refs)
            }
            None => None,
        };
        Ok(Snapshot {
            publish_to,
            server,
            on_server,
            nothing_to_commit: operation.is_some() && conflicts.is_empty() && staged()?.is_empty(),
            operation,
            conflicts,
            layout: graph::layout(&log.commits, main),
            rows: log
                .commits
                .iter()
                .enumerate()
                .map(|(row, commit)| (commit.sha.clone(), row))
                .collect(),
            labels: labels(&refs, &status.head),
            worktrees,
            refs,
            status,
            log,
            merged,
            fetched,
        })
    }

    pub fn commit(&self, sha: &str) -> Option<&Commit> {
        self.rows.get(sha).map(|row| &self.log.commits[*row])
    }

    pub fn contains(&self, selection: &Selection) -> bool {
        match selection {
            Selection::Commit(sha) => self.rows.contains_key(sha),
            Selection::Branch(name) => self.refs.local.iter().any(|b| &b.name == name),
            Selection::Remote(remote, name) => {
                let mut all = self.refs.remote.iter();
                all.any(|b| &b.remote == remote && &b.name == name)
            }
            Selection::Tag(name) => self.refs.tags.iter().any(|tag| &tag.name == name),
            Selection::Worktree(path) => self.worktree(path).is_some(),
        }
    }

    pub fn worktree(&self, path: &Path) -> Option<&Worktree> {
        self.worktrees.iter().find(|tree| tree.path == path)
    }

    /// The other folder that has this branch checked out. Git allows only one.
    pub fn used_in(&self, branch: &str) -> Option<&Worktree> {
        let mut others = self.worktrees.iter().filter(|tree| !tree.current);
        others.find(|tree| tree.branch.as_deref() == Some(branch))
    }

    /// The folder the repository was made in, unless it is bare.
    pub fn main_folder(&self) -> Option<&Path> {
        let main = self.worktrees.iter().find(|tree| tree.main)?;
        Some(&main.path)
    }

    pub fn current_branch(&self) -> Option<&str> {
        match &self.status.head {
            Head::Branch(name) => Some(name),
            _ => None,
        }
    }
}

fn read_conflicts(git: &Git) -> Result<Vec<Conflict>, GitError> {
    let files = conflicted(git)?;
    let paths: Vec<_> = files.iter().map(|file| file.path.as_path()).collect();
    let marks = mark_sizes(git, &paths)?;
    let read = |(mut file, mark): (Conflicted, usize)| {
        let text = match file.kind {
            ConflictKind::Text => std::fs::read_to_string(git.root().join(&file.path)).ok(),
            _ => None,
        };
        if text.is_none() && file.kind == ConflictKind::Text {
            file.kind = ConflictKind::Binary;
        }
        let disk = match &text {
            Some(text) => Some(fingerprint(text.as_bytes())),
            None => on_disk(git, &file.path),
        };
        // Usually there is one divider for each conflict.
        let (open, divider) = (format!("{} ", "<".repeat(mark)), "=".repeat(mark));
        let unclear = text.as_ref().is_some_and(|text| {
            let dividers = text.lines().filter(|line| line.trim_end() == divider);
            dividers.count() > text.lines().filter(|line| line.starts_with(&open)).count()
        });
        let versions = unclear.then(|| versions(git, &file)).flatten();
        Conflict {
            file,
            text,
            disk,
            mark,
            versions,
        }
    };
    Ok(files.clone().into_iter().zip(marks).map(read).collect())
}

/// The whole versions of both sides.
fn versions(git: &Git, file: &Conflicted) -> Option<[String; 2]> {
    let read = |side: usize| {
        let (_, object) = file.sides[side].as_ref()?;
        String::from_utf8(git.read(&["cat-file", "blob", object]).ok()?).ok()
    };
    Some([read(0)?, read(1)?])
}

fn labels(refs: &Refs, head: &Head) -> HashMap<String, Vec<Label>> {
    let mut labels: HashMap<String, Vec<Label>> = HashMap::new();
    let mut add = |sha: &str, label| labels.entry(sha.to_string()).or_default().push(label);
    if let Head::Detached(sha) = head {
        add(sha, Label::Head);
    }
    // The current branch first, so it is never the one left out.
    let (current, others): (Vec<_>, Vec<_>) = refs.local.iter().partition(|branch| branch.current);
    for branch in current.into_iter().chain(others) {
        add(
            &branch.sha,
            Label::Branch {
                name: branch.name.clone(),
                current: branch.current,
            },
        );
    }
    for branch in &refs.remote {
        let mut local = refs.local.iter();
        let beside = local.any(|local| local.name == branch.name && local.sha == branch.sha);
        let text = match beside {
            true => branch.remote.clone(),
            false => format!("{}/{}", branch.remote, branch.name),
        };
        add(&branch.sha, Label::Remote(text));
    }
    for tag in &refs.tags {
        add(&tag.commit, Label::Tag(tag.name.clone()));
    }
    labels
}

#[derive(Clone, Debug, PartialEq)]
pub enum Selection {
    Commit(String),
    Branch(String),
    /// Remote, then branch.
    Remote(String, String),
    Tag(String),
    /// Its folder.
    Worktree(PathBuf),
}

/// Something that went wrong, shown until it is dismissed.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub message: SharedString,
    /// A recent repository that can't be opened any more.
    pub forget: Option<PathBuf>,
}

/// Something the window has to ask about.
#[derive(Clone, Debug)]
pub enum Question {
    /// A branch holds commits, by short hash and subject, that nothing else has.
    DeleteBranch {
        name: String,
        commits: Commits,
    },
    /// Nothing but the detached HEAD holds these commits.
    Leave {
        to: Move,
        commits: Commits,
    },
    /// A typed command can destroy work, for this reason.
    RunCommand {
        args: Vec<String>,
        reason: String,
    },
    /// There is no token for the Gitea server.
    ConnectGitea,
    /// Show this folder here, unless that loses fixes.
    OpenWorktree(PathBuf),
    /// Deleting this folder loses this, if anything.
    RemoveWorktree {
        path: PathBuf,
        loss: Loss,
    },
    ClearWorktrees(Missing),
}

impl EventEmitter<Question> for AppState {}

/// Worktrees whose folder is gone, and the commits only they still hold.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Missing {
    pub paths: Vec<PathBuf>,
    pub commits: Commits,
}

impl Missing {
    fn read(git: &Git) -> Result<Missing, GitError> {
        let mut missing = Missing::default();
        let all = read_worktrees(git)?.into_iter();
        for tree in all.filter(|tree| tree.gone && tree.locked.is_none()) {
            missing.commits.extend(worktree::loss(git, &tree)?.commits);
            missing.paths.push(tree.path);
        }
        Ok(missing)
    }
}

/// Checking out something else.
#[derive(Clone, Debug, PartialEq)]
pub enum Move {
    Switch(String),
    /// Follows a branch of a remote.
    Track {
        remote: String,
        name: String,
    },
    Create {
        name: String,
        start: String,
        /// The remote to publish to right away.
        publish: Option<String>,
    },
}

impl Move {
    pub fn branch(&self) -> &str {
        match self {
            Move::Switch(name) | Move::Track { name, .. } | Move::Create { name, .. } => name,
        }
    }

    fn run(&self, git: &Git) -> Result<(), GitError> {
        match self {
            Move::Switch(name) => actions::switch(git, name)?,
            Move::Track { remote, name } => actions::track_remote(git, remote, name)?,
            Move::Create {
                name,
                start,
                publish,
            } => {
                let made = actions::create_branch(git, name, start, true)?;
                match publish {
                    Some(remote) => actions::publish(git, remote, name)?,
                    None => made,
                }
            }
        };
        Ok(())
    }
}

/// What a running command and the window tell each other.
#[derive(Default)]
struct Pipe {
    output: Vec<u8>,
    stopper: Option<Stopper>,
    stop: bool,
    /// How it ended.
    result: Option<Result<i32, String>>,
}

/// Output waiting to be shown. The command waits while there is more.
const WAITING: usize = 1 << 20;
/// How often new output is shown.
const TICK: Duration = Duration::from_millis(50);

pub struct AppState {
    pub git: Option<Git>,
    pub snapshot: Option<Arc<Snapshot>>,
    pub selection: Option<Selection>,
    /// The selected branch, and its commits ahead of and behind the main one.
    pub compare: Option<(String, (u32, u32))>,
    /// The change that is running now.
    pub busy: Option<SharedString>,
    /// Ends it, unless it is a typed command.
    stopper: Option<Stopper>,
    pub error: Option<Problem>,
    pub settings: Settings,
    /// What the command panel shows.
    pub transcript: Transcript,
    /// Set when the open repository is on the connected Gitea server.
    pub gitea: Option<GiteaState>,
    access: Access,
    store: Arc<dyn TokenStore>,
    /// Goes up with every refresh, so late answers can be told apart.
    gitea_round: u64,
    reading_checks: usize,
    /// The typed command that is running.
    command: Option<Arc<Mutex<Pipe>>>,
    settings_file: PathBuf,
    /// Commits to load.
    count: usize,
    loading_more: bool,
    /// Goes up with every read, so late answers can be told apart.
    generation: u64,
}

impl AppState {
    pub fn new(settings_file: PathBuf) -> AppState {
        AppState::with_store(settings_file, Keyring)
    }

    pub fn with_store(settings_file: PathBuf, store: impl TokenStore + 'static) -> AppState {
        AppState {
            git: None,
            snapshot: None,
            selection: None,
            compare: None,
            busy: None,
            stopper: None,
            error: None,
            settings: Settings::load(&settings_file),
            transcript: Transcript::default(),
            gitea: None,
            access: Access::default(),
            store: Arc::new(store),
            gitea_round: 0,
            reading_checks: 0,
            command: None,
            settings_file,
            count: PAGE,
            loading_more: false,
            generation: 0,
        }
    }

    pub fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            self.fail(
                "Another change is still running here. Stop it or wait until it ends, then open \
                 the repository again.",
            );
            return cx.notify();
        }
        self.generation += 1;
        self.loading_more = false;
        let generation = self.generation;
        let folder = path.clone();
        let server = self.settings.gitea.clone();
        let read = cx.background_spawn(async move {
            let git = Git::open(&folder)?;
            let snapshot = Snapshot::read(&git, PAGE, server)?;
            Ok::<_, GitError>((git, snapshot))
        });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match result {
                    Ok((git, snapshot)) => {
                        let main = snapshot.main_folder().unwrap_or(git.root());
                        this.settings.opened(main);
                        this.save_settings(cx);
                        this.git = Some(git);
                        this.count = PAGE;
                        this.selection = None;
                        this.error = None;
                        this.show(snapshot, cx);
                        this.refresh_gitea(cx);
                    }
                    Err(error) => {
                        let known = this.settings.recent.contains(&path);
                        this.error = Some(Problem {
                            message: error.to_string().into(),
                            forget: known.then_some(path),
                        });
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reads the repository again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(git) = self.git.clone().filter(|_| self.busy.is_none()) else {
            return;
        };
        self.generation += 1;
        let (generation, count) = (self.generation, self.count);
        let server = self.settings.gitea.clone();
        let read = cx.background_spawn(async move { Snapshot::read(&git, count, server) });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                let only_more = std::mem::take(&mut this.loading_more);
                this.show_result(result, cx);
                if !only_more {
                    this.refresh_gitea(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Loads older commits, if there are any.
    pub fn load_more(&mut self, cx: &mut Context<Self>) {
        let more = self.snapshot.as_ref().is_some_and(|now| now.log.more);
        if more && !self.loading_more && self.busy.is_none() {
            self.loading_more = true;
            self.count += PAGE;
            self.refresh(cx);
        }
    }

    /// Runs one change, then reads the repository again whether it worked or not.
    /// Does nothing while another change is running.
    pub fn act<T: Send + 'static>(
        &mut self,
        label: impl Into<SharedString>,
        job: impl FnOnce(&Git) -> Result<T, GitError> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.act_then(label, job, |_, _, _| (), cx);
    }

    /// Like [`AppState::act`], and passes on what came out of it.
    pub fn act_then<T: Send + 'static>(
        &mut self,
        label: impl Into<SharedString>,
        job: impl FnOnce(&Git) -> Result<T, GitError> + Send + 'static,
        then: impl FnOnce(&mut Self, Option<T>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(git) = self.git.clone().filter(|_| self.busy.is_none()) else {
            return;
        };
        self.busy = Some(label.into());
        self.error = None;
        // A read that started before the change would show the old state.
        self.generation += 1;
        self.loading_more = false;
        let (count, server) = (self.count, self.settings.gitea.clone());
        let (worker, stopper) = git.stoppable();
        self.stopper = Some(stopper);
        // A remote can take forever to answer.
        let run = gitea::elsewhere(move || {
            let result = job(&worker);
            (result, Snapshot::read(&git, count, server))
        });
        cx.spawn(async move |this, cx| {
            let done = run.await;
            this.update(cx, |this, cx| {
                this.busy = None;
                this.stopper = None;
                let Some((result, snapshot)) = done else {
                    this.fail("Something went wrong in this app. Refresh to see what was done.");
                    return cx.notify();
                };
                let before = this.snapshot.clone();
                this.show_result(snapshot, cx);
                this.refresh_gitea(cx);
                let result = match result {
                    Ok(value) => Some(value),
                    // The resolver opens by itself and says what to do.
                    Err(_) if this.newly_conflicted(before.as_deref()) => None,
                    Err(error) => {
                        this.fail(error.to_string());
                        None
                    }
                };
                then(this, result, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Deletes a branch, or asks first if that would lose commits other than
    /// these.
    pub fn delete_branch(&mut self, name: String, accepted: Commits, cx: &mut Context<Self>) {
        let target = name.clone();
        self.act_then(
            format!("Deleting {name}…"),
            move |git| {
                let commits = unique_commits(git, &target)?;
                if commits.is_empty() || commits == accepted {
                    actions::delete_branch(git, &target)?;
                    return Ok(None);
                }
                Ok(Some(commits))
            },
            move |_, commits, cx| {
                if let Some(commits) = commits.flatten() {
                    cx.emit(Question::DeleteBranch { name, commits });
                }
            },
            cx,
        );
    }

    /// Checks out something else, or asks first if that would leave commits
    /// other than these on no branch.
    pub fn go_to(&mut self, to: Move, accepted: Commits, cx: &mut Context<Self>) {
        let (label, target) = match &to {
            Move::Create { name, .. } => (format!("Creating {name}…"), to.clone()),
            _ => (format!("Switching to {}…", to.branch()), to.clone()),
        };
        self.act_then(
            label,
            move |git| {
                let next = match &target {
                    Move::Create { start, .. } => Some(start.as_str()),
                    _ => None,
                };
                let commits = left_behind(git, next)?;
                if commits.is_empty() || commits == accepted {
                    target.run(git)?;
                    return Ok(None);
                }
                Ok(Some(commits))
            },
            move |this, commits, cx| {
                let selection = Selection::Branch(to.branch().to_string());
                match commits.flatten() {
                    Some(commits) => cx.emit(Question::Leave { to, commits }),
                    None => this.select_made(selection, cx),
                }
            },
            cx,
        );
    }

    /// Makes a folder for a branch, and opens it if wanted.
    pub fn add_worktree(
        &mut self,
        path: PathBuf,
        what: Checkout,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        self.act_then(
            "Creating the worktree…",
            move |git| {
                worktree::add(git, &path, &what)?;
                Ok(path.canonicalize()?)
            },
            move |this, made, cx| match made {
                Some(path) if open => cx.emit(Question::OpenWorktree(path)),
                Some(path) => this.select_made(Selection::Worktree(path), cx),
                None => {}
            },
            cx,
        );
    }

    /// Deletes a worktree's folder once they accepted exactly what is lost.
    pub fn remove_worktree(
        &mut self,
        path: PathBuf,
        accepted: Option<Loss>,
        cx: &mut Context<Self>,
    ) {
        let target = path.clone();
        self.act_then(
            match accepted {
                Some(_) => "Removing the worktree…",
                None => "Looking for changes…",
            },
            move |git| {
                let all = read_worktrees(git)?;
                let Some(tree) = all.iter().find(|tree| tree.path == target) else {
                    // Somebody else was faster.
                    return Ok(None);
                };
                let loss = worktree::loss(git, tree)?;
                if accepted.as_ref() == Some(&loss) {
                    worktree::remove(git, &target, !loss.files.is_empty())?;
                    return Ok(None);
                }
                Ok(Some(loss))
            },
            move |_, loss, cx| {
                if let Some(loss) = loss.flatten() {
                    cx.emit(Question::RemoveWorktree { path, loss });
                }
            },
            cx,
        );
    }

    /// Makes git forget worktrees without a folder, once they accepted which.
    pub fn clear_worktrees(&mut self, accepted: Option<Missing>, cx: &mut Context<Self>) {
        self.act_then(
            "Clearing missing worktrees…",
            move |git| {
                let missing = Missing::read(git)?;
                if missing.paths.is_empty() || accepted.as_ref() == Some(&missing) {
                    worktree::prune(git)?;
                    return Ok(None);
                }
                Ok(Some(missing))
            },
            |_, missing, cx| {
                if let Some(missing) = missing.flatten() {
                    cx.emit(Question::ClearWorktrees(missing));
                }
            },
            cx,
        );
    }

    /// Selects something new. Creating can work and publishing after it fail.
    fn select_made(&mut self, selection: Selection, cx: &mut Context<Self>) {
        let snapshot = self.snapshot.as_ref();
        if snapshot.is_some_and(|now| now.contains(&selection)) {
            self.select(selection, cx);
        }
    }

    /// Runs a change, and selects what it made.
    pub fn act_and_select<T: Send + 'static>(
        &mut self,
        label: impl Into<SharedString>,
        job: impl FnOnce(&Git) -> Result<T, GitError> + Send + 'static,
        selection: Selection,
        cx: &mut Context<Self>,
    ) {
        self.act_then(
            label,
            job,
            move |this, _, cx| this.select_made(selection, cx),
            cx,
        );
    }

    /// Runs a typed command, or asks first if it can destroy work.
    pub fn check_and_run(&mut self, args: Vec<String>, cx: &mut Context<Self>) {
        let Some(git) = self.git.clone().filter(|_| self.busy.is_none()) else {
            return;
        };
        let check = cx.background_spawn(async move {
            let reason = risk(&git, &args);
            (args, reason)
        });
        cx.spawn(async move |this, cx| {
            let (args, reason) = check.await;
            this.update(cx, |this, cx| match reason {
                Some(reason) => cx.emit(Question::RunCommand { args, reason }),
                None => this.run_command(args, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Runs any git command and shows its output as it comes.
    pub fn run_command(&mut self, args: Vec<String>, cx: &mut Context<Self>) {
        let Some(git) = self.git.clone().filter(|_| self.busy.is_none()) else {
            return;
        };
        let name = args.first().cloned().unwrap_or_default();
        self.busy = Some(format!("Running git {name}…").into());
        self.error = None;
        self.generation += 1;
        self.loading_more = false;
        self.transcript.start(&args);
        let pipe = Arc::new(Mutex::new(Pipe::default()));
        self.command = Some(pipe.clone());
        // It can take hours, so it gets its own thread.
        let shared = pipe.clone();
        std::thread::spawn(move || {
            let result = follow(&git, &args, &shared);
            lock(&shared).result = Some(result.map_err(|error| error.to_string()));
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let (output, result, stopped) = {
                    let mut pipe = lock(&pipe);
                    (
                        std::mem::take(&mut pipe.output),
                        pipe.result.take(),
                        pipe.stop,
                    )
                };
                let finished = result.is_some();
                let updated = this.update(cx, |this, cx| {
                    if !output.is_empty() {
                        this.transcript.push(&output);
                        cx.notify();
                    }
                    if let Some(result) = result {
                        this.command_ended(result, stopped, cx);
                    }
                });
                if finished || updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn command_ended(
        &mut self,
        result: Result<i32, String>,
        stopped: bool,
        cx: &mut Context<Self>,
    ) {
        let remark = match result {
            _ if stopped => Some("Stopped".to_string()),
            Ok(0) => None,
            Ok(code) => Some(format!("Exited with code {code}")),
            Err(error) => Some(error),
        };
        self.transcript.end(remark.as_deref());
        self.command = None;
        self.busy = None;
        self.refresh(cx);
        cx.notify();
    }

    pub fn command_running(&self) -> bool {
        self.command.is_some()
    }

    /// Ends what is running, whether it was typed or not.
    pub fn stop(&mut self) {
        if let Some(stopper) = &self.stopper {
            stopper.stop();
        }
        if let Some(pipe) = &self.command {
            let mut pipe = lock(pipe);
            pipe.stop = true;
            if let Some(stopper) = &pipe.stopper {
                stopper.stop();
            }
        }
    }

    /// Whether a merge or the like stopped halfway.
    pub fn stopped(&self) -> bool {
        let snapshot = self.snapshot.as_ref();
        snapshot.is_some_and(|now| now.operation.is_some())
    }

    /// Whether there are files to fix that weren't there before.
    fn newly_conflicted(&self, before: Option<&Snapshot>) -> bool {
        let Some(now) = self.snapshot.as_deref() else {
            return false;
        };
        let same = before.is_some_and(|old| {
            let operations = old.operation.as_ref().zip(now.operation.as_ref());
            !old.conflicts.is_empty() && operations.is_some_and(|(old, now)| old.is_same_step(now))
        });
        !now.conflicts.is_empty() && !same
    }

    pub fn fail(&mut self, message: impl Into<SharedString>) {
        self.error = Some(Problem {
            message: message.into(),
            forget: None,
        });
    }

    pub fn dismiss_error(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        cx.notify();
    }

    /// Drops a repository from the recent ones.
    pub fn forget(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.settings.recent.retain(|recent| recent != path);
        self.error = None;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn save_settings(&self, cx: &mut Context<Self>) {
        let (settings, file) = (self.settings.clone(), self.settings_file.clone());
        let save = cx.background_spawn(async move { settings.save(&file) });
        cx.spawn(async move |this, cx| {
            if let Err(error) = save.await {
                this.update(cx, |this, cx| {
                    this.fail(format!("Couldn't save the settings: {error}"));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn show_result(&mut self, result: Result<Snapshot, GitError>, cx: &mut Context<Self>) {
        match result {
            Ok(snapshot) => self.show(snapshot, cx),
            Err(error) => self.fail(error.to_string()),
        }
        cx.notify();
    }

    fn show(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        let still_there = self.selection.as_ref();
        let still_there = still_there.is_some_and(|selection| snapshot.contains(selection));
        if !still_there {
            self.selection = match &snapshot.status.head {
                Head::Branch(name) => Some(Selection::Branch(name.clone())),
                Head::Detached(sha) => Some(Selection::Commit(sha.clone())),
                Head::Unborn(_) => None,
            };
        }
        // They connected or disconnected while this was being read.
        let outdated = snapshot.server != self.settings.gitea;
        self.snapshot = Some(Arc::new(snapshot));
        self.compare(cx);
        if outdated {
            self.refresh(cx);
        }
    }

    pub fn select(&mut self, selection: Selection, cx: &mut Context<Self>) {
        if self.selection.as_ref() != Some(&selection) {
            self.selection = Some(selection);
            self.compare(cx);
            cx.notify();
        }
    }

    /// The commit that is selected, or that the selected branch or tag is on.
    pub fn selected_sha(&self) -> Option<&str> {
        let snapshot = self.snapshot.as_ref()?;
        let refs = &snapshot.refs;
        Some(match self.selection.as_ref()? {
            Selection::Worktree(path) => &snapshot.worktree(path)?.sha,
            Selection::Commit(sha) => sha,
            Selection::Branch(name) => &refs.local.iter().find(|branch| &branch.name == name)?.sha,
            Selection::Remote(remote, name) => {
                let mut all = refs.remote.iter();
                &all.find(|b| &b.remote == remote && &b.name == name)?.sha
            }
            Selection::Tag(name) => &refs.tags.iter().find(|tag| &tag.name == name)?.commit,
        })
    }

    /// Compares the selected branch with the main one.
    fn compare(&mut self, cx: &mut Context<Self>) {
        let wanted = || {
            let Some(Selection::Branch(name)) = &self.selection else {
                return None;
            };
            let refs = &self.snapshot.as_ref()?.refs;
            let main = refs.main.as_ref().filter(|main| &main.name != name)?;
            let sha = self.selected_sha()?.to_string();
            Some((self.git.clone()?, name.clone(), sha, main.sha.clone()))
        };
        let Some((git, name, sha, main)) = wanted() else {
            self.compare = None;
            return;
        };
        if self.compare.as_ref().is_some_and(|(old, _)| *old != name) {
            self.compare = None;
        }
        let snapshot = self.snapshot.clone();
        let count = cx.background_spawn(async move { ahead_behind(&git, &sha, &main) });
        cx.spawn(async move |this, cx| {
            let Ok(counts) = count.await else { return };
            this.update(cx, |this, cx| {
                let same_read = match (&this.snapshot, &snapshot) {
                    (Some(now), Some(then)) => Arc::ptr_eq(now, then),
                    _ => false,
                };
                if same_read && this.selection == Some(Selection::Branch(name.clone())) {
                    this.compare = Some((name, counts));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

/// Runs a command to its end, handing over output on the way.
fn follow(git: &Git, args: &[String], pipe: &Mutex<Pipe>) -> Result<i32, GitError> {
    let mut running = git.spawn(args)?;
    {
        let mut pipe = lock(pipe);
        let stopper = running.stopper();
        if pipe.stop {
            stopper.stop();
        }
        pipe.stopper = Some(stopper);
    }
    for chunk in running.chunks() {
        while lock(pipe).output.len() > WAITING {
            std::thread::sleep(TICK / 10);
        }
        lock(pipe).output.extend_from_slice(&chunk);
    }
    Ok(running.wait())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
