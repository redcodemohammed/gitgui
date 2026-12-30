mod common;
use common::TestRepo;
use gitgui::git::read_log;

fn subjects(repo: &TestRepo) -> Vec<String> {
    let log = read_log(&repo.open(), 1000).unwrap();
    log.commits.into_iter().map(|c| c.subject).collect()
}

#[test]
fn newest_first_with_parents_after_children() {
    let repo = TestRepo::new();
    let base = repo.commit("a", "1", "base");
    repo.git(&["switch", "-q", "-c", "x"]);
    let side = repo.commit("b", "1", "side");
    repo.git(&["switch", "-q", "main"]);
    let main = repo.commit("c", "1", "main work");
    repo.git(&["merge", "-q", "--no-ff", "-m", "join", "x"]);
    let log = read_log(&repo.open(), 1000).unwrap();
    assert_eq!(log.commits.len(), 4);
    assert_eq!(log.commits[0].subject, "join");
    assert_eq!(log.commits[0].parents, [main, side]);
    assert_eq!(log.commits[0].author, "Ana Ruiz");
    assert_eq!(log.commits[3].sha, base);
    assert!(log.commits[3].parents.is_empty());
    for (row, commit) in log.commits.iter().enumerate() {
        for parent in &commit.parents {
            assert!(log.commits[row + 1..].iter().any(|c| &c.sha == parent));
        }
    }
}

#[test]
fn includes_commits_reachable_only_from_a_tag() {
    let repo = TestRepo::new();
    repo.commit("a", "1", "one");
    repo.git(&["switch", "-q", "--detach"]);
    repo.commit("a", "2", "tagged");
    repo.git(&["tag", "t"]);
    repo.git(&["switch", "-q", "main"]);
    assert!(subjects(&repo).contains(&"tagged".to_string()));
}

#[test]
fn includes_a_detached_head() {
    let repo = TestRepo::new();
    repo.commit("a", "1", "one");
    repo.git(&["switch", "-q", "--detach"]);
    repo.commit("a", "2", "floating");
    assert!(subjects(&repo).contains(&"floating".to_string()));
}

#[test]
fn more_is_true_only_when_commits_remain() {
    let repo = TestRepo::new();
    for n in 0..5 {
        repo.commit("a", n.to_string(), &format!("c{n}"));
    }
    let three = read_log(&repo.open(), 3).unwrap();
    assert_eq!((three.commits.len(), three.more), (3, true));
    assert_eq!(three.commits[0].subject, "c4");
    let five = read_log(&repo.open(), 5).unwrap();
    assert_eq!((five.commits.len(), five.more), (5, false));
}

#[test]
fn an_empty_repository_has_no_commits() {
    let repo = TestRepo::new();
    let log = read_log(&repo.open(), 1000).unwrap();
    assert!(log.commits.is_empty() && !log.more);
}

#[test]
fn an_empty_branch_beside_other_commits_still_lists_them() {
    let repo = TestRepo::new();
    repo.commit("a", "1", "one");
    repo.git(&["switch", "-q", "--orphan", "fresh"]);
    assert_eq!(subjects(&repo), ["one"]);
}

#[test]
fn non_utf8_text_is_replaced_not_fatal() {
    let repo = TestRepo::new();
    repo.git(&["config", "i18n.commitEncoding", "x-unknown"]);
    repo.commit("a", "1", "plain");
    repo.write("message", b"caf\xe9");
    repo.git(&["commit", "-q", "--allow-empty", "-F", "message"]);
    assert_eq!(subjects(&repo)[0], "caf\u{fffd}");
}
