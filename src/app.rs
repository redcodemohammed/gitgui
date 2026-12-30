//! What the app knows, and how it gets it without blocking the window.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::{AppContext, Context, EventEmitter, SharedString};

use crate::git::actions::{self, publish_remote, unique_commits};
use crate::git::conflict::{Operation, read_operation};
use crate::git::{
    Commit, Git, GitError, Head, Log, PAGE, Refs, Status, ahead_behind, merged_into, read_log,
    read_refs, read_status,
};
use crate::graph::{self, Layout};
use crate::settings::Settings;

/// Everything read from a repository at one moment.
#[derive(Debug)]
pub struct Snapshot {
    pub refs: Refs,
    pub status: Status,
    pub operation: Option<Operation>,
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
    pub fn read(git: &Git, count: usize) -> Result<Snapshot, GitError> {
        let refs = read_refs(git)?;
        let status = read_status(git)?;
        let log = read_log(git, count)?;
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
        Ok(Snapshot {
            publish_to: publish_remote(git, current)?,
            operation: read_operation(git)?,
            layout: graph::layout(&log.commits, main),
            rows: log
                .commits
                .iter()
                .enumerate()
                .map(|(row, commit)| (commit.sha.clone(), row))
                .collect(),
            labels: labels(&refs, &status.head),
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
        }
    }

    pub fn current_branch(&self) -> Option<&str> {
        match &self.status.head {
            Head::Branch(name) => Some(name),
            _ => None,
        }
    }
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
        commits: Vec<(String, String)>,
    },
}

impl EventEmitter<Question> for AppState {}

pub struct AppState {
    pub git: Option<Git>,
    pub snapshot: Option<Arc<Snapshot>>,
    pub selection: Option<Selection>,
    /// The selected branch, and its commits ahead of and behind the main one.
    pub compare: Option<(String, (u32, u32))>,
    /// The change that is running now.
    pub busy: Option<SharedString>,
    pub error: Option<Problem>,
    pub settings: Settings,
    settings_file: PathBuf,
    /// Commits to load.
    count: usize,
    loading_more: bool,
    /// Goes up with every read, so late answers can be told apart.
    generation: u64,
}

impl AppState {
    pub fn new(settings_file: PathBuf) -> AppState {
        AppState {
            git: None,
            snapshot: None,
            selection: None,
            compare: None,
            busy: None,
            error: None,
            settings: Settings::load(&settings_file),
            settings_file,
            count: PAGE,
            loading_more: false,
            generation: 0,
        }
    }

    pub fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.generation += 1;
        let generation = self.generation;
        let folder = path.clone();
        let read = cx.background_spawn(async move {
            let git = Git::open(&folder)?;
            let snapshot = Snapshot::read(&git, PAGE)?;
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
                        this.settings.opened(git.root());
                        this.save_settings(cx);
                        this.git = Some(git);
                        this.count = PAGE;
                        this.selection = None;
                        this.error = None;
                        this.show(snapshot, cx);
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
        let read = cx.background_spawn(async move { Snapshot::read(&git, count) });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.loading_more = false;
                    this.show_result(result, cx);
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
        let count = self.count;
        let run = cx.background_spawn(async move {
            let result = job(&git);
            (result, Snapshot::read(&git, count))
        });
        cx.spawn(async move |this, cx| {
            let (result, snapshot) = run.await;
            this.update(cx, |this, cx| {
                this.busy = None;
                let stopped_before = this.stopped();
                this.show_result(snapshot, cx);
                let result = match result {
                    Ok(value) => Some(value),
                    // The resolver opens by itself and says what to do.
                    Err(_) if this.stopped() && !stopped_before => None,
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

    /// Deletes a branch, or asks first if that would lose commits.
    pub fn delete_branch(&mut self, name: String, cx: &mut Context<Self>) {
        let target = name.clone();
        self.act_then(
            format!("Deleting {name}…"),
            move |git| {
                let commits = unique_commits(git, &target)?;
                if commits.is_empty() {
                    actions::delete_branch(git, &target)?;
                }
                Ok(commits)
            },
            move |_, commits, cx| {
                if let Some(commits) = commits.filter(|commits| !commits.is_empty()) {
                    cx.emit(Question::DeleteBranch { name, commits });
                }
            },
            cx,
        );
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
            move |this, _, cx| {
                // Creating can work and publishing after it fail.
                let snapshot = this.snapshot.as_ref();
                if snapshot.is_some_and(|now| now.contains(&selection)) {
                    this.select(selection, cx);
                }
            },
            cx,
        );
    }

    /// Whether a merge or the like stopped halfway.
    pub fn stopped(&self) -> bool {
        let snapshot = self.snapshot.as_ref();
        snapshot.is_some_and(|now| now.operation.is_some())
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
        self.snapshot = Some(Arc::new(snapshot));
        self.compare(cx);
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
        let refs = &self.snapshot.as_ref()?.refs;
        Some(match self.selection.as_ref()? {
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
