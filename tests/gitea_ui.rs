mod common;
#[path = "support/gitea.rs"]
mod stub;
#[path = "support/ui.rs"]
mod support;

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::TestRepo;
use gitgui::app::AppState;
use gitgui::git::actions;
use gitgui::gitea::{SessionOnly, StoreError, Token, TokenStore};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt;
use serde_json::{Value, json as value};
use stub::{Answer, Request, Server, json, pull};
use support::Ui;
use tempfile::TempDir;

const SECRET: &str = "s3cr3t-t0ken";

#[derive(Clone, Default)]
struct Memory(Arc<Mutex<HashMap<String, Token>>>);

impl TokenStore for Memory {
    fn available(&self) -> bool {
        true
    }
    fn load(&self, server: &str) -> Result<Option<Token>, StoreError> {
        Ok(self.0.lock().unwrap().get(server).cloned())
    }
    fn save(&self, server: &str, token: &Token) -> Result<(), StoreError> {
        let mut all = self.0.lock().unwrap();
        all.insert(server.into(), token.clone());
        Ok(())
    }
    fn delete(&self, server: &str) -> Result<(), StoreError> {
        self.0.lock().unwrap().remove(server);
        Ok(())
    }
}

impl Memory {
    fn with(server: &str) -> Memory {
        let store = Memory::default();
        store.save(server, &Token::new(SECRET)).unwrap();
        store
    }

    fn servers(&self) -> Vec<String> {
        self.0.lock().unwrap().keys().cloned().collect()
    }
}

/// Pull requests can be added while the server runs.
type Pulls = Arc<Mutex<Vec<Value>>>;

fn gitea(pulls: &Pulls) -> Server {
    let pulls = pulls.clone();
    Server::start(move |request| answer(request, &pulls))
}

fn answer(request: &Request, pulls: &Pulls) -> Answer {
    if request.token.as_deref() != Some(&format!("token {SECRET}")) {
        return json(401, value!({"message": "invalid token"}));
    }
    let mut pulls = pulls.lock().unwrap();
    if request.method == "POST" {
        let body: Value = serde_json::from_str(&request.body).unwrap();
        if body["title"] == "refuse" {
            return json(422, value!({"message": "nothing to merge"}));
        }
        let made = pull(21, body["head"].as_str().unwrap(), "0", 1);
        pulls.push(made.clone());
        return json(201, made);
    }
    if request.path.contains("/status") {
        return json(200, value!({"state": "success", "total_count": 1}));
    }
    if request.path.contains("/pulls?") {
        return match request.path.contains("&page=1") {
            true => json(200, pulls.clone().into()),
            false => json(200, value!([])),
        };
    }
    json(200, value!({"id": 1}))
}

/// `main` and `topic` are published, and `main` has a commit that isn't.
fn repo_on(server: &str) -> (TestRepo, TempDir) {
    let (repo, bare) = TestRepo::with_remote();
    repo.git(&["switch", "-q", "-c", "topic"]);
    repo.commit("t.txt", "t\n", "Topic work");
    repo.git(&["push", "-q", "-u", "origin", "topic"]);
    repo.git(&["switch", "-q", "main"]);
    repo.commit("m.txt", "m\n", "Not pushed");
    point_at(&repo, server, bare.path().to_str().unwrap());
    (repo, bare)
}

/// The address is on the server, but pushes go to a folder here.
fn point_at(repo: &TestRepo, server: &str, folder: &str) {
    let url = format!("{server}/team/app.git");
    repo.git(&["remote", "set-url", "origin", &url]);
    repo.git(&["remote", "set-url", "--push", "origin", folder]);
}

fn settings_for(server: &str) -> TempDir {
    let config = TempDir::new().unwrap();
    let text = value!({ "gitea": server }).to_string();
    std::fs::write(config.path().join("settings.json"), text).unwrap();
    config
}

fn window(
    cx: &mut TestAppContext,
    config: TempDir,
    store: impl TokenStore + 'static,
    repo: &TestRepo,
) -> Ui {
    let ui = Ui::with_state(cx, config, |file| AppState::with_store(file, store));
    ui.open_path(cx, repo.path());
    ui
}

/// Connected, with the first answers in.
fn connected(cx: &mut TestAppContext, server: &Server, repo: &TestRepo) -> Ui {
    let store = Memory::with(&server.address);
    let ui = window(cx, settings_for(&server.address), store, repo);
    status(cx, &ui, "Gitea connected");
    ui
}

fn status(cx: &mut TestAppContext, ui: &Ui, wanted: &str) {
    ui.wait_for(cx, wanted, |ui, cx| {
        ui.shows(cx, "gitea-status") && ui.label(cx, "gitea-status") == wanted
    });
}

fn has_label(cx: &mut TestAppContext, ui: &Ui, id: &str, part: &str) {
    ui.wait_for(cx, part, |ui, cx| {
        ui.shows(cx, id) && ui.label(cx, id).contains(part)
    });
}

fn topic_pull(repo: &TestRepo) -> Pulls {
    let sha = repo.git(&["rev-parse", "topic"]);
    Arc::new(Mutex::new(vec![pull(14, "topic", &sha, 1)]))
}

fn fill(cx: &mut TestAppContext, ui: &Ui, id: &str, text: &str) {
    ui.click(cx, id);
    ui.press(cx, "ctrl-a");
    ui.type_text(cx, text);
}

#[gpui_kit::test]
fn shows_pull_requests_and_checks(cx: &mut TestAppContext) {
    let pulls = Pulls::default();
    let server = gitea(&pulls);
    let (repo, _bare) = repo_on(&server.address);
    *pulls.lock().unwrap() = topic_pull(&repo).lock().unwrap().clone();
    let ui = connected(cx, &server, &repo);

    let row = "branch:topic";
    has_label(cx, &ui, row, "pull request 14, checks passed");
    has_label(cx, &ui, "remote:origin/topic", "pull request 14");
    assert!(!ui.label(cx, "branch:main").contains("pull request"));
    assert!(ui.shows(cx, "ci-column"));

    let topic = repo.git(&["rev-parse", "topic"]);
    let own = repo.git(&["rev-parse", "main"]);
    has_label(cx, &ui, &format!("commit:{topic}"), "checks passed");
    assert!(!ui.label(cx, &format!("commit:{own}")).contains("checks"));
    assert_eq!(server.count("GET", &own), 0);

    ui.click(cx, row);
    let details = ui.label(cx, "pull:14");
    for part in ["Pull 14", "into main", "checks passed"] {
        assert!(details.contains(part), "{details}");
    }
    // It is the last thing in the details, below what fits.
    ui.with(cx, |window, cx| {
        use gpui_kit::{ScrollDelta, point, px, test::TestWindowExt};
        window.scroll(
            "do:rename",
            ScrollDelta::Pixels(point(px(0.), px(-1000.))),
            cx,
        );
    });
    ui.click(cx, "open-pull:14");
    let opened = cx.opened_url();
    assert_eq!(
        opened.as_deref(),
        Some("https://git.example.com/team/app/pulls/14")
    );
}

#[gpui_kit::test]
fn everything_gitea_is_hidden_for_other_repositories(cx: &mut TestAppContext) {
    let server = gitea(&Pulls::default());
    let (repo, _bare) = repo_on("https://elsewhere.example.com");
    let store = Memory::with(&server.address);
    let ui = window(cx, settings_for(&server.address), store, &repo);
    ui.click(cx, "branch:topic");
    for id in ["ci-column", "gitea-status", "do:pull-request"] {
        assert!(!ui.shows(cx, id), "{id}");
    }
    assert!(server.requests().is_empty());
}

#[gpui_kit::test]
fn nothing_shows_without_a_connection(cx: &mut TestAppContext) {
    let server = gitea(&Pulls::default());
    let (repo, _bare) = repo_on(&server.address);
    let ui = window(cx, TempDir::new().unwrap(), Memory::default(), &repo);
    ui.click(cx, "branch:topic");
    for id in ["ci-column", "gitea-status", "do:pull-request"] {
        assert!(!ui.shows(cx, id), "{id}");
    }
    assert!(server.requests().is_empty());
}

#[gpui_kit::test]
fn publishes_then_creates(cx: &mut TestAppContext) {
    let pulls = Pulls::default();
    let server = gitea(&pulls);
    let (repo, bare) = repo_on(&server.address);
    repo.git(&["switch", "-q", "-c", "fresh", "topic"]);
    repo.commit("f.txt", "f\n", "Fresh work");
    let ui = connected(cx, &server, &repo);
    ui.press(cx, "p");
    has_label(cx, &ui, "dialog-count", "2 commits");
    assert_eq!(ui.label(cx, "submit"), "Publish and create");
    let title = ui.with(cx, |window, _| {
        window.find("title").value().map(String::from)
    });
    assert_eq!(title.as_deref(), Some("Fresh work"));

    // Nothing is asked of the server while the branch isn't there.
    point_at(&repo, &server.address, "/nowhere/at/all");
    ui.click(cx, "submit");
    has_label(cx, &ui, "dialog-problem", "nowhere");
    assert_eq!(server.count("POST", ""), 0);
    assert!(!ui.shows(cx, "error"));

    point_at(&repo, &server.address, bare.path().to_str().unwrap());
    ui.click(cx, "submit");
    ui.wait_for(cx, "the dialog closes", |ui, cx| !ui.shows(cx, "submit"));
    common::run(bare.path(), &["rev-parse", "refs/heads/fresh"]);
    let posted = server.requests();
    let posted = posted.iter().find(|it| it.method == "POST").unwrap();
    let body: Value = serde_json::from_str(&posted.body).unwrap();
    assert_eq!(
        body,
        value!({"head": "fresh", "base": "main", "title": "Fresh work", "body": ""})
    );
    has_label(cx, &ui, "branch:fresh", "pull request 21");
}

#[gpui_kit::test]
fn a_failed_create_keeps_what_was_typed(cx: &mut TestAppContext) {
    let server = gitea(&Pulls::default());
    let (repo, _bare) = repo_on(&server.address);
    let ui = connected(cx, &server, &repo);
    ui.click(cx, "branch:topic");
    ui.click(cx, "do:pull-request");
    has_label(cx, &ui, "dialog-count", "1 commit");
    assert_eq!(ui.label(cx, "submit"), "Create pull request");
    fill(cx, &ui, "title", "refuse");
    ui.click(cx, "submit");
    has_label(cx, &ui, "dialog-problem", "nothing to merge");
    let title = ui.with(cx, |window, _| {
        window.find("title").value().map(String::from)
    });
    assert_eq!(title.as_deref(), Some("refuse"));
    assert!(!ui.disabled(cx, "submit"));
    ui.click(cx, "title");
    ui.press(cx, "ctrl-a");
    ui.press(cx, "backspace");
    assert!(ui.disabled(cx, "submit"));
}

#[gpui_kit::test]
fn an_unreachable_server_keeps_git_working(cx: &mut TestAppContext) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let (repo, _bare) = repo_on(&address);
    let ui = window(cx, settings_for(&address), Memory::with(&address), &repo);
    status(cx, &ui, "Gitea unreachable");
    assert!(!ui.shows(cx, "error"));
    ui.state.update(cx, |state, cx| {
        state.act("…", |git| actions::switch(git, "topic"), cx);
    });
    ui.settle(cx);
    assert_eq!(repo.git(&["branch", "--show-current"]), "topic");
    assert!(ui.label(cx, "branch:topic").contains("current"));
}

#[gpui_kit::test]
fn a_refused_token_leads_to_the_connection(cx: &mut TestAppContext) {
    let server = gitea(&Pulls::default());
    let (repo, _bare) = repo_on(&server.address);
    let store = Memory::default();
    store.save(&server.address, &Token::new("old")).unwrap();
    let ui = window(cx, settings_for(&server.address), store.clone(), &repo);
    status(cx, &ui, "Gitea token refused");
    ui.click(cx, "gitea-status");
    let address = ui.with(cx, |window, _| {
        window.find("address").value().map(String::from)
    });
    assert_eq!(address, Some(server.address.clone()));
    fill(cx, &ui, "token", SECRET);
    ui.click(cx, "submit");
    status(cx, &ui, "Gitea connected");
    assert!(!ui.shows(cx, "submit"));
    let saved = store.load(&server.address).unwrap();
    assert!(saved == Some(Token::new(SECRET)));
}

#[gpui_kit::test]
fn a_connection_that_fails_changes_nothing(cx: &mut TestAppContext) {
    let server = gitea(&Pulls::default());
    let (repo, _bare) = repo_on(&server.address);
    let store = Memory::default();
    let ui = window(cx, TempDir::new().unwrap(), store.clone(), &repo);
    ui.click(cx, "repository");
    ui.click_label(cx, "Connect to Gitea…");
    assert!(ui.disabled(cx, "submit"));
    fill(cx, &ui, "address", "git.example.com");
    assert!(!ui.shows(cx, "not-encrypted"));
    fill(cx, &ui, "address", &server.address);
    assert_eq!(
        ui.label(cx, "not-encrypted"),
        "This address isn't encrypted. Your token could be read on the network."
    );
    fill(cx, &ui, "token", "wrong");
    ui.click(cx, "submit");
    has_label(cx, &ui, "dialog-problem", "Gitea refused the token");
    assert!(store.servers().is_empty());
    assert_eq!(
        ui.state.read_with(cx, |it, _| it.settings.gitea.clone()),
        None
    );
    assert!(!ui.shows(cx, "gitea-status"));
}

#[gpui_kit::test]
fn without_a_keyring_the_token_lasts_for_the_session(cx: &mut TestAppContext) {
    let server = gitea(&Pulls::default());
    let (repo, _bare) = repo_on(&server.address);
    let ui = window(cx, TempDir::new().unwrap(), SessionOnly, &repo);
    ui.click(cx, "repository");
    ui.click_label(cx, "Connect to Gitea…");
    let note = "No keyring is running, so you'll be asked again next time.";
    has_label(cx, &ui, "token-note", note);
    fill(cx, &ui, "address", &server.address);
    fill(cx, &ui, "token", SECRET);
    // The field hides it from screen readers too.
    let said = ui.with(cx, |window, _| {
        format!("{:?}", window.find("token").value())
    });
    assert!(!said.contains(SECRET), "{said}");
    ui.click(cx, "submit");
    status(cx, &ui, "Gitea connected");
    assert!(!ui.shows(cx, "error"));
    for file in std::fs::read_dir(ui.config.path()).unwrap() {
        let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
        assert!(text.contains(&server.address) && !text.contains(SECRET));
    }

    // The next session asks by itself, once.
    let next = window(cx, settings_for(&server.address), SessionOnly, &repo);
    next.wait_for(cx, "it asks", |ui, cx| ui.shows(cx, "token"));
    next.click(cx, "cancel");
    status(cx, &next, "Gitea needs a token");
    next.state.update(cx, |state, cx| state.refresh(cx));
    next.settle(cx);
    assert!(!next.shows(cx, "token"));
}

#[gpui_kit::test]
fn p_opens_the_pull_request(cx: &mut TestAppContext) {
    let pulls = Pulls::default();
    let server = gitea(&pulls);
    let (repo, _bare) = repo_on(&server.address);
    *pulls.lock().unwrap() = topic_pull(&repo).lock().unwrap().clone();
    let ui = connected(cx, &server, &repo);
    ui.click(cx, "branch:topic");
    assert_eq!(ui.label(cx, "do:pull-request"), "Open pull request 14");
    ui.press(cx, "p");
    let opened = cx.opened_url();
    assert_eq!(
        opened.as_deref(),
        Some("https://git.example.com/team/app/pulls/14")
    );
    ui.click(cx, "branch:main");
    assert_eq!(ui.label(cx, "do:pull-request"), "New pull request…");
    ui.press(cx, "p");
    assert!(ui.shows(cx, "title"));
}

#[gpui_kit::test]
fn disconnect_removes_the_token(cx: &mut TestAppContext) {
    let server = gitea(&Pulls::default());
    let (repo, _bare) = repo_on(&server.address);
    let store = Memory::with(&server.address);
    let config = settings_for(&server.address);
    let ui = window(cx, config, store.clone(), &repo);
    status(cx, &ui, "Gitea connected");
    ui.click(cx, "gitea-status");
    ui.click(cx, "disconnect");
    ui.wait_for(cx, "the token is gone", |_, _| store.servers().is_empty());
    assert!(!ui.shows(cx, "gitea-status") && !ui.shows(cx, "ci-column"));
    let saved = std::fs::read_to_string(ui.config.path().join("settings.json")).unwrap();
    assert!(!saved.contains(&server.address));
}

#[gpui_kit::test]
fn a_refresh_asks_again(cx: &mut TestAppContext) {
    let pulls = Pulls::default();
    let server = gitea(&pulls);
    let (repo, _bare) = repo_on(&server.address);
    let ui = connected(cx, &server, &repo);
    let topic = repo.git(&["rev-parse", "topic"]);
    has_label(cx, &ui, &format!("commit:{topic}"), "checks passed");
    assert_eq!(server.count("GET", &topic), 1);
    *pulls.lock().unwrap() = topic_pull(&repo).lock().unwrap().clone();
    ui.click(cx, "refresh");
    has_label(cx, &ui, "branch:topic", "pull request 14");
    ui.wait_for(cx, "checks are read again", |_, _| {
        server.count("GET", &topic) == 2
    });
}

#[gpui_kit::test]
fn asks_for_four_results_at_once_at_most(cx: &mut TestAppContext) {
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let seen = most.clone();
    let server = Server::start(move |request| {
        if request.path.contains("/status") {
            let running = now.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(running, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(30));
            now.fetch_sub(1, Ordering::SeqCst);
        }
        answer(request, &Pulls::default())
    });
    let (repo, _bare) = TestRepo::with_remote();
    for n in 0..12 {
        repo.git(&["commit", "-q", "--allow-empty", "-m", &n.to_string()]);
    }
    repo.git(&["push", "-q"]);
    let bare = _bare.path().to_str().unwrap().to_string();
    point_at(&repo, &server.address, &bare);
    let ui = connected(cx, &server, &repo);
    ui.wait_for(cx, "all are in", |_, _| {
        server.count("GET", "/status") == 13
    });
    assert_eq!(seen.load(Ordering::SeqCst), 4);
}

/// The body of the only pull request that was created.
fn created(server: &Server) -> Value {
    let requests = server.requests();
    let posted = requests.iter().find(|it| it.method == "POST").unwrap();
    serde_json::from_str(&posted.body).unwrap()
}

#[gpui_kit::test]
fn a_branch_started_from_the_remote_main_keeps_its_own_name(cx: &mut TestAppContext) {
    for published in [true, false] {
        let pulls = Pulls::default();
        let server = gitea(&pulls);
        let (repo, _bare) = repo_on(&server.address);
        repo.git(&["switch", "-q", "-c", "work", "--track", "origin/main"]);
        repo.commit("w", "1", "Work one");
        if published {
            repo.git(&["push", "-q", "origin", "work"]);
            repo.commit("w", "2", "Work two");
        }
        let ui = connected(cx, &server, &repo);
        ui.press(cx, "p");
        if published {
            has_label(cx, &ui, "dialog-text", "1 commit isn't pushed yet");
        }
        has_label(cx, &ui, "dialog-count", "commit");
        ui.click(cx, "submit");
        ui.wait_for(cx, "the dialog closes", |ui, cx| !ui.shows(cx, "submit"));
        let body = created(&server);
        assert_eq!(
            (&body["head"], &body["base"]),
            (&"work".into(), &"main".into())
        );
        has_label(cx, &ui, "branch:work", "pull request 21");
        assert!(!ui.label(cx, "branch:main").contains("pull request"));
    }
}

#[gpui_kit::test]
fn a_branch_that_follows_a_fork_does_not_show_our_pull_request(cx: &mut TestAppContext) {
    let pulls = Pulls::default();
    let server = gitea(&pulls);
    let (repo, _bare) = repo_on(&server.address);
    *pulls.lock().unwrap() = topic_pull(&repo).lock().unwrap().clone();
    let (_other, fork) = TestRepo::with_remote();
    repo.git(&["remote", "add", "fork", fork.path().to_str().unwrap()]);
    repo.git(&["config", "remote.pushDefault", "origin"]);
    repo.git(&["push", "-q", "fork", "topic"]);
    repo.git(&["branch", "-q", "-u", "fork/topic", "topic"]);
    let ui = connected(cx, &server, &repo);
    has_label(cx, &ui, "remote:origin/topic", "pull request 14");
    assert!(!ui.label(cx, "branch:topic").contains("pull request"));
    ui.click(cx, "branch:topic");
    assert!(!ui.shows(cx, "do:pull-request"));
}

#[gpui_kit::test]
fn a_renamed_branch_keeps_its_pull_request(cx: &mut TestAppContext) {
    let pulls = Pulls::default();
    let server = gitea(&pulls);
    let (repo, _bare) = repo_on(&server.address);
    *pulls.lock().unwrap() = topic_pull(&repo).lock().unwrap().clone();
    repo.git(&["branch", "-m", "topic", "better-name"]);
    let ui = connected(cx, &server, &repo);
    has_label(cx, &ui, "branch:better-name", "pull request 14");
}
