//! The connection to Gitea, and what the server says about this repository.

use std::collections::{HashMap, HashSet, VecDeque};

use gpui_kit::{Context, Task};

use super::{AppState, Question, Selection, Snapshot};
use crate::git::Track;
use crate::gitea::{Checks, Client, GiteaError, Pull, RepoId, StoreError, Token, pushed};

/// Results of checks are read this many at once.
const AT_ONCE: usize = 4;

/// The repository on the connected server.
#[derive(Clone, Debug, PartialEq)]
pub struct OnServer {
    pub repo: RepoId,
    pub remote: String,
    /// Commits the server has.
    pub pushed: HashSet<String>,
}

/// What the server said about the open repository.
#[derive(Debug)]
pub struct GiteaState {
    pub repo: RepoId,
    pub remote: String,
    pub pulls: Vec<Pull>,
    pub checks: HashMap<String, Option<Checks>>,
    pub problem: Option<GiteaError>,
    /// Commits whose checks were asked for since the last refresh.
    asked: HashSet<String>,
    waiting: VecDeque<String>,
}

#[derive(Debug, Default)]
pub enum Access {
    /// The keyring hasn't been asked yet.
    #[default]
    Unknown,
    Loading,
    /// There is no token, or it can't be read, for this reason.
    Missing(Option<StoreError>),
    Ready(Client),
}

/// Where the branch of a pull request is.
pub struct Head {
    /// Its name on the server.
    pub name: String,
    /// The local branch, if it has to be pushed first.
    pub publish: Option<Publish>,
    /// Commits that aren't pushed.
    pub unpushed: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Publish {
    pub branch: String,
    /// Whether it should follow the remote branch from then on.
    pub follow: bool,
}

/// Runs something that may take long on a thread of its own, so that a slow
/// server or a locked keyring can't hold up git.
pub fn elsewhere<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = Option<T>> {
    let (done, result) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = done.send_blocking(job());
    });
    async move { result.recv().await.ok() }
}

/// Finds the repository among the remotes, the one that is pushed to first.
pub(super) fn on_server(
    server: &str,
    remotes: &str,
    publish_to: Option<&str>,
    commits: &[crate::git::Commit],
    refs: &crate::git::Refs,
) -> Option<OnServer> {
    let mut found: Vec<_> = remotes
        .lines()
        .filter_map(|line| {
            // name, tab, address, and "(fetch)" with more after it in some clones
            let (name, rest) = line.split_once('\t')?;
            let (url, _) = rest.rsplit_once(" (fetch)")?;
            Some((name, crate::gitea::match_remote(server, url)?))
        })
        .collect();
    found.sort_by_key(|(name, _)| (Some(*name) != publish_to, *name != "origin"));
    let (remote, repo) = found.into_iter().next()?;
    let branches = refs.remote.iter().filter(|b| b.remote == remote);
    let tips: Vec<_> = branches.map(|branch| branch.sha.clone()).collect();
    Some(OnServer {
        repo,
        remote: remote.into(),
        pushed: pushed(commits, &tips),
    })
}

impl GiteaState {
    fn new(repo: RepoId, remote: String) -> GiteaState {
        GiteaState {
            repo,
            remote,
            pulls: Vec::new(),
            checks: HashMap::new(),
            problem: None,
            asked: HashSet::new(),
            waiting: VecDeque::new(),
        }
    }

    pub fn checks(&self, sha: &str) -> Option<Checks> {
        self.checks.get(sha).copied().flatten()
    }

    /// Open pull requests from this branch, the newest first.
    pub fn pulls_from(&self, snapshot: &Snapshot, selection: &Selection) -> Vec<&Pull> {
        let name = match selection {
            Selection::Branch(name) => match self.name_there(snapshot, name) {
                Some(name) => name.to_string(),
                None => return Vec::new(),
            },
            Selection::Remote(remote, name) if *remote == self.remote => name.clone(),
            _ => return Vec::new(),
        };
        let mut pulls: Vec<_> = self
            .pulls
            .iter()
            .filter(|pull| pull.branch.as_ref() == Some(&name))
            .collect();
        pulls.sort_by_key(|pull| std::cmp::Reverse(pull.number));
        pulls
    }

    /// What a local branch is called on the server, or would be. `None` if it
    /// belongs to another remote.
    pub fn name_there<'a>(&self, snapshot: &'a Snapshot, branch: &str) -> Option<&'a str> {
        let refs = &snapshot.refs;
        let local = refs.local.iter().find(|it| it.name == branch)?;
        let own = Some(local.name.as_str());
        let Some(upstream) = &local.upstream else {
            return own;
        };
        let on_remote = |remote: &str| upstream.strip_prefix(remote)?.strip_prefix('/');
        let Some(name) = on_remote(&self.remote) else {
            // Something of that name here would be somebody else's branch.
            let same_name = |remote: &String| on_remote(remote) == own;
            return own.filter(|_| !refs.remotes.iter().any(same_name));
        };
        // It may follow the branch it was started from, to be merged there.
        let is_main = refs
            .main
            .as_ref()
            .is_some_and(|main| [name, upstream.as_str()].contains(&main.name.as_str()));
        let taken = refs.local.iter().any(|it| it.name == name);
        let known = self.tip_there(snapshot, branch).is_some();
        match is_main || taken || known || self.tip_there(snapshot, name).is_none() {
            true => own,
            false => Some(name),
        }
    }

    /// The commit a branch is at on the server.
    fn tip_there<'a>(&self, snapshot: &'a Snapshot, name: &str) -> Option<&'a str> {
        let mut all = snapshot.refs.remote.iter();
        let found = all.find(|it| it.remote == self.remote && it.name == name)?;
        Some(&found.sha)
    }

    /// Where a local branch is on the server.
    pub fn head(&self, snapshot: &Snapshot, branch: &str) -> Option<Head> {
        let name = self.name_there(snapshot, branch)?;
        let local = snapshot.refs.local.iter().find(|it| it.name == branch)?;
        let Some(there) = self.tip_there(snapshot, name) else {
            return Some(Head {
                name: name.into(),
                publish: Some(Publish {
                    branch: branch.into(),
                    follow: matches!(local.track, Track::None | Track::Gone),
                }),
                unpushed: 0,
            });
        };
        let commits = &snapshot.log.commits;
        let [here, there] = [&local.sha, there].map(|tip| pushed(commits, &[tip.to_string()]));
        Some(Head {
            name: name.into(),
            publish: None,
            unpushed: here.difference(&there).count() as u32,
        })
    }
}

impl AppState {
    pub fn gitea_access(&self) -> &Access {
        &self.access
    }

    fn client(&self) -> Option<Client> {
        match &self.access {
            Access::Ready(client) => Some(client.clone()),
            _ => None,
        }
    }

    /// Asks the server again. Does nothing for repositories it doesn't have.
    pub fn refresh_gitea(&mut self, cx: &mut Context<Self>) {
        // Answers from before this are out of date.
        self.gitea_round += 1;
        let on_server = self.snapshot.as_ref().and_then(|now| now.on_server.clone());
        let Some(OnServer { repo, remote, .. }) = on_server else {
            self.gitea = None;
            return;
        };
        let same = |old: &GiteaState| old.repo == repo && old.remote == remote;
        if !self.gitea.as_ref().is_some_and(same) {
            self.gitea = Some(GiteaState::new(repo.clone(), remote));
        }
        if let Some(gitea) = &mut self.gitea {
            gitea.asked.clear();
            gitea.waiting.clear();
        }
        let Some(client) = self.client() else {
            return self.load_token(cx);
        };
        let round = self.gitea_round;
        let read = elsewhere(move || client.open_pulls(&repo));
        cx.spawn(async move |this, cx| {
            let Some(pulls) = read.await else { return };
            this.update(cx, |this, cx| {
                if this.gitea_round == round {
                    this.show_pulls(pulls, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn show_pulls(&mut self, pulls: Result<Vec<Pull>, GiteaError>, cx: &mut Context<Self>) {
        let Some(gitea) = &mut self.gitea else { return };
        match pulls {
            Ok(pulls) => {
                gitea.pulls = pulls;
                gitea.problem = None;
                let refs = self.snapshot.as_ref().map(|now| &now.refs);
                let known = |pull: &&Pull| {
                    let named = |name: &String| pull.branch.as_ref() == Some(name);
                    refs.is_some_and(|refs| {
                        refs.remote.iter().any(|it| named(&it.name))
                            || refs.local.iter().any(|it| named(&it.name))
                    })
                };
                let shas = gitea.pulls.iter().filter(known).map(|it| it.sha.clone());
                let shas: Vec<_> = shas.collect();
                self.want_checks(shas, cx);
            }
            Err(problem) => {
                gitea.waiting.clear();
                gitea.problem = Some(problem);
            }
        }
        cx.notify();
    }

    /// Whether this commit's checks still have to be asked for.
    pub fn wants_checks(&self, sha: &str) -> bool {
        let on_server = self
            .snapshot
            .as_ref()
            .and_then(|now| now.on_server.as_ref());
        let asked = |gitea: &GiteaState| gitea.problem.is_some() || gitea.asked.contains(sha);
        matches!(self.access, Access::Ready(_))
            && on_server.is_some_and(|it| it.pushed.contains(sha))
            && !self.gitea.as_ref().is_none_or(asked)
    }

    /// Reads the checks of commits the server has, once per refresh.
    pub fn want_checks(&mut self, shas: Vec<String>, cx: &mut Context<Self>) {
        let Some(gitea) = &mut self.gitea else { return };
        for sha in shas {
            if gitea.asked.insert(sha.clone()) {
                gitea.waiting.push_back(sha);
            }
        }
        self.read_checks(cx);
    }

    fn read_checks(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client() else { return };
        while self.reading_checks < AT_ONCE {
            let Some(gitea) = &mut self.gitea else { return };
            let Some(sha) = gitea.waiting.pop_front() else {
                return;
            };
            self.reading_checks += 1;
            let (round, wanted) = (self.gitea_round, sha.clone());
            let (client, repo) = (client.clone(), gitea.repo.clone());
            let read = elsewhere(move || client.checks(&repo, &wanted));
            cx.spawn(async move |this, cx| {
                let checks = read.await;
                this.update(cx, |this, cx| {
                    this.reading_checks -= 1;
                    let current = this.gitea_round == round;
                    if let Some(gitea) = this.gitea.as_mut().filter(|_| current) {
                        match checks {
                            Some(Err(
                                problem @ (GiteaError::Unreachable(_) | GiteaError::TokenRefused),
                            )) => {
                                gitea.waiting.clear();
                                gitea.problem = Some(problem);
                            }
                            // Trouble with one commit says nothing about the rest.
                            other => {
                                let checks = other.and_then(Result::ok).flatten();
                                gitea.checks.insert(sha, checks);
                            }
                        }
                        cx.notify();
                    }
                    this.read_checks(cx);
                })
                .ok();
            })
            .detach();
        }
    }

    /// Reads the token from the keyring, once, and asks for it if there is none.
    fn load_token(&mut self, cx: &mut Context<Self>) {
        let Some(server) = self.settings.gitea.clone() else {
            return;
        };
        if !matches!(self.access, Access::Unknown) {
            return;
        }
        self.access = Access::Loading;
        let store = self.store.clone();
        let load = elsewhere({
            let server = server.clone();
            move || store.load(&server)
        });
        cx.spawn(async move |this, cx| {
            let Some(token) = load.await else { return };
            this.update(cx, |this, cx| {
                // They may have connected while the keyring was asking.
                if !matches!(this.access, Access::Loading) {
                    return;
                }
                match token {
                    Ok(Some(token)) => {
                        this.access = Access::Ready(Client::new(&server, token));
                        this.refresh_gitea(cx);
                    }
                    Ok(None) | Err(StoreError::Unavailable) => {
                        this.access = Access::Missing(None);
                        cx.emit(Question::ConnectGitea);
                    }
                    Err(error) => this.access = Access::Missing(Some(error)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Whether a token can be kept for the next time.
    pub fn keyring_available(&self) -> impl Future<Output = Option<bool>> + use<> {
        let store = self.store.clone();
        elsewhere(move || store.available())
    }

    /// Tries a server and token, and keeps them if they work.
    pub fn connect_gitea(
        &mut self,
        server: String,
        token: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), GiteaError>> {
        let token = Token::new(token.trim());
        let client = Client::new(&server, token.clone());
        let git = self.git.clone();
        let store = self.store.clone();
        let (address, tried) = (server.clone(), client.clone());
        let old = self.settings.gitea.clone().filter(|old| *old != server);
        let connect = elsewhere(move || {
            let remotes = git.and_then(|git| git.read_text(&["remote", "-v"]).ok());
            let refs = Default::default();
            let here = remotes.and_then(|all| on_server(&address, &all, None, &[], &refs));
            tried.check(here.map(|it| it.repo).as_ref())?;
            let saved = store.save(&address, &token);
            // One server at a time, so the old token has no more use.
            if let Some(old) = old.filter(|_| saved.is_ok()) {
                let _ = store.delete(&old);
            }
            Ok(saved)
        });
        cx.spawn(async move |this, cx| {
            let stopped = || GiteaError::Unexpected("Connecting stopped halfway.".into());
            let saved = connect.await.ok_or_else(stopped)??;
            this.update(cx, |this, cx| {
                this.settings.gitea = Some(server);
                this.save_settings(cx);
                this.access = Access::Ready(client);
                match saved {
                    // The dialog said so already.
                    Ok(()) | Err(StoreError::Unavailable) => {}
                    Err(error) => this.fail(format!(
                        "Connected, but the token couldn't be saved, so you'll be asked again \
                         next time. {error}"
                    )),
                }
                this.gitea = None;
                this.refresh(cx);
                cx.notify();
            })
            .ok();
            Ok(())
        })
    }

    /// Forgets the server and its token.
    pub fn disconnect_gitea(&mut self, cx: &mut Context<Self>) {
        let Some(server) = self.settings.gitea.take() else {
            return;
        };
        self.save_settings(cx);
        self.access = Access::Unknown;
        self.gitea = None;
        self.gitea_round += 1;
        let store = self.store.clone();
        let delete = elsewhere(move || store.delete(&server));
        cx.spawn(async move |this, cx| {
            let Some(Err(error)) = delete.await else {
                return;
            };
            if error != StoreError::Unavailable {
                this.update(cx, |this, cx| {
                    this.fail(format!(
                        "Disconnected, but the token is still in the keyring. {error}"
                    ));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        self.refresh(cx);
        cx.notify();
    }

    /// Creates a pull request on the server.
    pub fn create_pull(
        &mut self,
        head: String,
        base: String,
        title: String,
        body: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), GiteaError>> {
        let target = self
            .client()
            .zip(self.gitea.as_ref().map(|it| it.repo.clone()));
        let Some((client, repo)) = target else {
            let gone = GiteaError::Unexpected("Gitea isn't connected any more.".into());
            return Task::ready(Err(gone));
        };
        let on = repo.clone();
        let create = elsewhere(move || client.create_pull(&on, &head, &base, &title, &body));
        cx.spawn(async move |this, cx| {
            let stopped = || GiteaError::Unexpected("Creating it stopped halfway.".into());
            let made = create.await.ok_or_else(stopped)??;
            this.update(cx, |this, cx| {
                if let Some(gitea) = this.gitea.as_mut().filter(|it| it.repo == repo) {
                    gitea.pulls.push(made);
                    this.refresh_gitea(cx);
                    cx.notify();
                }
            })
            .ok();
            Ok(())
        })
    }
}
