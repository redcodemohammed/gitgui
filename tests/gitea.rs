mod common;
#[path = "support/gitea.rs"]
mod stub;

use std::collections::HashSet;

use gitgui::git::Commit;
use gitgui::gitea::*;
use serde_json::json as value;
use stub::{Answer, Request, Server, json, pull};

const SECRET: &str = "s3cr3t-t0ken";

fn repo() -> RepoId {
    RepoId {
        owner: "team".into(),
        name: "app".into(),
    }
}

fn client(address: &str) -> Client {
    common::isolate();
    Client::new(address, Token::new(SECRET))
}

fn query(request: &Request, name: &str) -> Option<usize> {
    let (_, query) = request.path.split_once('?')?;
    let mut parts = query.split('&').filter_map(|part| part.split_once('='));
    parts.find(|(key, _)| *key == name)?.1.parse().ok()
}

#[test]
fn matches_https_ssh_and_scp_remotes() {
    let server = "https://git.example.com";
    for url in [
        "https://git.example.com/team/app.git",
        "https://git.example.com/team/app/",
        "https://ana:pass@Git.Example.com:443/team/app",
        "ssh://git@git.example.com:2222/team/app.git",
        "git@git.example.com:team/app",
        "git@git.example.com:/team/app.git",
        "git.example.com:team/app",
    ] {
        assert_eq!(match_remote(server, url), Some(repo()), "{url}");
        assert_eq!(
            match_remote("https://git.example.com/", url),
            Some(repo()),
            "{url}"
        );
    }
    for url in [
        "https://git.example.com.evil.test/team/app.git",
        "https://evil.test/git.example.com/team/app.git",
        "https://git.example.com@evil.test/team/app",
        "https://git.example.com:8443/team/app",
        "git@github.com:team/app",
        "https://git.example.com/app",
        "https://git.example.com/a/team/app",
        "https://git.example.com/team/..",
        "/srv/git/team/app",
        "./team/app",
        "file:///team/app",
        "",
    ] {
        assert_eq!(match_remote(server, url), None, "{url}");
    }
    let nested = "https://example.com/gitea/";
    assert_eq!(
        match_remote(nested, "https://example.com/gitea/team/app.git"),
        Some(repo())
    );
    assert_eq!(
        match_remote(nested, "git@example.com:team/app.git"),
        Some(repo())
    );
    assert_eq!(match_remote(nested, "https://example.com/team/app"), None);
    assert_eq!(
        match_remote("http://localhost:3000", "http://localhost:3000/team/app"),
        Some(repo())
    );
    assert_eq!(match_remote("", "git@git.example.com:team/app"), None);
}

#[test]
fn addresses_are_tidied() {
    for (typed, expected) in [
        (
            " https://git.example.com/ ",
            Some("https://git.example.com"),
        ),
        ("git.example.com", Some("https://git.example.com")),
        ("HTTP://Localhost:3000", Some("http://localhost:3000")),
        (
            "https://example.com/gitea//",
            Some("https://example.com/gitea"),
        ),
        ("ftp://example.com", None),
        ("https://ana:pass@example.com", None),
        ("https://example.com/?a=b", None),
        ("two words", None),
        ("https://", None),
        ("", None),
    ] {
        assert_eq!(server_address(typed).as_deref(), expected, "{typed}");
    }
}

#[test]
fn lists_every_page_of_pull_requests() {
    // This server gives at most 30 at a time, whatever is asked.
    let server = Server::start(|request| {
        assert!(request.path.starts_with("/api/v1/repos/team/app/pulls?"));
        assert!(request.path.contains("state=open"));
        let page = query(request, "page").unwrap();
        let all: Vec<_> = (1..=70).map(|n| pull(n, "b", "1", 1)).collect();
        let page = all.chunks(30).nth(page - 1).unwrap_or_default();
        json(200, page.into())
    });
    let pulls = client(&server.address).open_pulls(&repo()).unwrap();
    let numbers: Vec<_> = pulls.iter().map(|pull| pull.number).collect();
    assert_eq!(numbers, (1..=70).collect::<Vec<_>>());
    let token = server.requests()[0].token.clone();
    assert_eq!(token, Some(format!("token {SECRET}")));
}

#[test]
fn a_fork_pull_request_has_no_local_branch() {
    let server = Server::start(|request| {
        let mut gone = pull(3, "gone", "c", 1);
        gone["head"]["repo"] = value!(null);
        let mut odd = pull(4, "odd", "d", 1);
        odd["html_url"] = value!("javascript:alert(1)");
        let all = value!([pull(1, "main", "a", 9), pull(2, "topic", "b", 1), gone, odd]);
        match query(request, "page") {
            Some(1) => json(200, all),
            _ => json(200, value!([])),
        }
    });
    let pulls = client(&server.address).open_pulls(&repo()).unwrap();
    assert_eq!(pulls[0].branch, None);
    assert_eq!(pulls[2].branch, None);
    assert_eq!(
        pulls[1],
        Pull {
            number: 2,
            title: "Pull 2".into(),
            branch: Some("topic".into()),
            base: "main".into(),
            sha: "b".into(),
            url: "https://git.example.com/team/app/pulls/2".into(),
        }
    );
    // Only web addresses are ever opened.
    assert_eq!(pulls[3].url, "");
}

#[test]
fn maps_check_states() {
    let server = Server::start(|request| {
        let sha = request.path.split('/').nth(7).unwrap();
        match sha {
            "none" => json(
                200,
                value!({"state": "", "total_count": 0, "statuses": null}),
            ),
            "missing" => json(404, value!({"message": "not found"})),
            state => json(200, value!({"state": state, "total_count": 2})),
        }
    });
    let client = client(&server.address);
    for (state, expected) in [
        ("success", Some(Checks::Passed)),
        ("warning", Some(Checks::Passed)),
        ("skipped", Some(Checks::Passed)),
        ("failure", Some(Checks::Failed)),
        ("error", Some(Checks::Failed)),
        ("pending", Some(Checks::Running)),
        ("running", Some(Checks::Running)),
        ("none", None),
        ("missing", None),
        ("something-new", None),
    ] {
        assert_eq!(client.checks(&repo(), state), Ok(expected), "{state}");
    }
    let path = &server.requests()[0].path;
    assert_eq!(path, "/api/v1/repos/team/app/commits/success/status");
}

#[test]
fn creates_a_pull_request() {
    let server = Server::start(|request| {
        let body: serde_json::Value = serde_json::from_str(&request.body).unwrap();
        match body["title"].as_str().unwrap() {
            "again" => json(409, value!({"message": "pull request already exists"})),
            "bad" => json(422, value!({"message": "nothing to merge"})),
            _ => json(201, pull(7, "topic", "a", 1)),
        }
    });
    let client = client(&server.address);
    let made = client.create_pull(&repo(), "topic", "main", "Add \"it\"", "Because\nyes");
    assert_eq!(made.unwrap().number, 7);
    let request = &server.requests()[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/api/v1/repos/team/app/pulls");
    let body: serde_json::Value = serde_json::from_str(&request.body).unwrap();
    assert_eq!(
        body,
        value!({"head": "topic", "base": "main", "title": "Add \"it\"", "body": "Because\nyes"})
    );
    for (title, message) in [
        ("again", "pull request already exists"),
        ("bad", "nothing to merge"),
    ] {
        assert_eq!(
            client.create_pull(&repo(), "topic", "main", title, ""),
            Err(GiteaError::Rejected(message.into()))
        );
    }
}

#[test]
fn checking_reads_the_open_repository() {
    let server = Server::start(|_| json(200, value!({"id": 1, "ok": true, "data": []})));
    let client = client(&server.address);
    client.check(Some(&repo())).unwrap();
    client.check(None).unwrap();
    let paths: Vec<_> = server.requests().into_iter().map(|it| it.path).collect();
    assert_eq!(
        paths,
        ["/api/v1/repos/team/app", "/api/v1/repos/search?limit=1"]
    );
}

#[test]
fn a_401_and_a_403_mean_the_token_is_refused() {
    for status in [401, 403] {
        let server = Server::start(move |_| json(status, value!({"message": "no"})));
        let client = client(&server.address);
        assert_eq!(client.check(None), Err(GiteaError::TokenRefused));
        assert_eq!(client.open_pulls(&repo()), Err(GiteaError::TokenRefused));
        assert_eq!(client.checks(&repo(), "a"), Err(GiteaError::TokenRefused));
    }
    let server = Server::start(|_| json(404, value!({"message": "no"})));
    let missing = client(&server.address).open_pulls(&repo());
    assert_eq!(missing, Err(GiteaError::NotFound));
}

#[test]
fn a_closed_port_is_unreachable() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let result = client(&address).check(None);
    assert!(
        matches!(result, Err(GiteaError::Unreachable(_))),
        "{result:?}"
    );
}

#[test]
fn html_instead_of_json_is_unexpected() {
    for (status, body) in [(200, "<html>Sign in</html>"), (500, "oops"), (200, "")] {
        let server = Server::start(move |_| Answer {
            status,
            body: body.into(),
            header: None,
        });
        let result = client(&server.address).check(None);
        assert!(
            matches!(result, Err(GiteaError::Unexpected(_))),
            "{result:?}"
        );
    }
}

#[test]
fn the_token_never_leaks() {
    let token = Token::new(SECRET);
    assert_eq!(format!("{token:?}"), "Token(hidden)");

    // A server that repeats the token in every message.
    for status in [200, 400, 401, 404, 409, 422, 500] {
        let echo = Server::start(move |request| {
            let token = request.token.clone().unwrap();
            json(status, value!({ "message": token }))
        });
        let client = client(&echo.address);
        for error in [
            client.open_pulls(&repo()).unwrap_err(),
            client.create_pull(&repo(), "a", "b", "c", "d").unwrap_err(),
        ] {
            let text = format!("{error} {error:?} {client:?}");
            assert!(!text.contains(SECRET), "{status}: {text}");
        }
    }

    let other = Server::start(|_| json(200, value!({})));
    let target = other.address.clone();
    let server = Server::start(move |_| Answer {
        status: 302,
        body: String::new(),
        header: Some(format!("Location: {target}/api/v1/x?secret=1")),
    });
    let error = client(&server.address).check(None).unwrap_err();
    assert!(other.requests().is_empty());
    let host = other.address.trim_start_matches("http://");
    assert!(error.to_string().contains(host), "{error}");
}

#[test]
fn a_token_that_cannot_be_sent_is_refused() {
    let server = Server::start(|_| json(200, value!({})));
    common::isolate();
    for bad in ["", "two\nlines", "naïve"] {
        let client = Client::new(&server.address, Token::new(bad));
        assert_eq!(client.check(None), Err(GiteaError::TokenRefused), "{bad}");
    }
    assert!(server.requests().is_empty());
}

#[test]
fn only_reachable_commits_count_as_pushed() {
    let commit = |sha: &str, parents: &[&str]| Commit {
        sha: sha.into(),
        parents: parents.iter().map(|it| it.to_string()).collect(),
        author: String::new(),
        time: 0,
        subject: String::new(),
    };
    // d is a merge of c and b on top of a, and e is only here.
    let commits = [
        commit("e", &["d"]),
        commit("d", &["c", "b"]),
        commit("x", &["a"]),
        commit("c", &["a"]),
        commit("b", &["a"]),
        commit("a", &["older"]),
    ];
    let set = |all: &[&str]| all.iter().map(|it| it.to_string()).collect::<HashSet<_>>();
    let tips = |all: &[&str]| all.iter().map(|it| it.to_string()).collect::<Vec<_>>();
    assert_eq!(
        pushed(&commits, &tips(&["d", "elsewhere"])),
        set(&["a", "b", "c", "d"])
    );
    assert_eq!(pushed(&commits, &tips(&["b"])), set(&["a", "b"]));
    assert_eq!(pushed(&commits, &[]), set(&[]));
}

#[test]
fn without_a_keyring_nothing_is_stored() {
    let store = SessionOnly;
    let token = Token::new(SECRET);
    assert!(matches!(
        store.save("https://a", &token),
        Err(StoreError::Unavailable)
    ));
    assert!(matches!(
        store.load("https://a"),
        Err(StoreError::Unavailable)
    ));
}

/// Needs a running keyring. Run with `cargo test --test gitea -- --ignored`.
#[test]
#[ignore = "changes the real keyring"]
fn the_keyring_keeps_one_token_per_server() {
    let (server, other) = ("https://gitgui.test", "https://other.gitgui.test");
    let store = Keyring;
    store.save(server, &Token::new("one")).unwrap();
    store.save(server, &Token::new(SECRET)).unwrap();
    assert!(store.load(other).unwrap().is_none());
    assert!(store.load(server).unwrap() == Some(Token::new(SECRET)));
    store.delete(server).unwrap();
    assert!(store.load(server).unwrap().is_none());
    store.delete(server).unwrap();
}
