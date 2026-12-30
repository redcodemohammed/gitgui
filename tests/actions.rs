mod common;
use common::{TestRepo, run};
use gitgui::git::{GitError, Head, Track, actions::*, read_refs, read_status};

fn head(repo: &TestRepo) -> Head {
    read_status(&repo.open()).unwrap().head
}

fn on(name: &str) -> Head {
    Head::Branch(name.into())
}

fn has_branch(repo: &TestRepo, name: &str) -> bool {
    let refs = read_refs(&repo.open()).unwrap();
    refs.local.iter().any(|branch| branch.name == name)
}

fn upstream(repo: &TestRepo, name: &str) -> Option<String> {
    let refs = read_refs(&repo.open()).unwrap();
    let mut local = refs.local.into_iter();
    local.find(|branch| branch.name == name).unwrap().upstream
}

#[test]
fn creates_with_and_without_switching() {
    let repo = TestRepo::new();
    let first = repo.commit("a", "1", "one");
    repo.commit("a", "2", "two");
    let git = repo.open();
    create_branch(&git, "stay", &first, false).unwrap();
    assert_eq!(head(&repo), on("main"));
    assert_eq!(repo.git(&["rev-parse", "stay"]), first);
    create_branch(&git, "go", "main", true).unwrap();
    assert_eq!(head(&repo), on("go"));
    switch(&git, "stay").unwrap();
    assert_eq!(head(&repo), on("stay"));
}

#[test]
fn a_new_branch_from_a_remote_branch_does_not_track_it() {
    let (repo, _bare) = TestRepo::with_remote();
    create_branch(&repo.open(), "topic", "origin/main", true).unwrap();
    assert_eq!(upstream(&repo, "topic"), None);
}

#[test]
fn creates_the_first_branch_of_an_empty_repository() {
    let repo = TestRepo::new();
    assert!(create_branch(&repo.open(), "x", "HEAD", true).is_err());
    assert_eq!(head(&repo), Head::Unborn("main".into()));
}

#[test]
fn renames() {
    let repo = TestRepo::new();
    repo.commit("a", "1", "one");
    repo.git(&["branch", "taken"]);
    rename_branch(&repo.open(), "main", "trunk").unwrap();
    assert_eq!(head(&repo), on("trunk"));
    assert!(rename_branch(&repo.open(), "trunk", "taken").is_err());
}

#[test]
fn sets_and_clears_the_upstream() {
    let (repo, _bare) = TestRepo::with_remote();
    repo.git(&["branch", "x"]);
    let git = repo.open();
    set_upstream(&git, "x", Some("origin/main")).unwrap();
    assert_eq!(upstream(&repo, "x").as_deref(), Some("origin/main"));
    set_upstream(&git, "x", None).unwrap();
    assert_eq!(upstream(&repo, "x"), None);
}

#[test]
fn tracks_a_remote_branch() {
    let (repo, bare) = TestRepo::with_remote();
    run(bare.path(), &["branch", "feature/x", "main"]);
    let git = repo.open();
    fetch(&git).unwrap();
    track_remote(&git, "origin", "feature/x").unwrap();
    assert_eq!(head(&repo), on("feature/x"));
    assert_eq!(
        upstream(&repo, "feature/x").as_deref(),
        Some("origin/feature/x")
    );
}

#[test]
fn unique_commits_ignores_other_refs() {
    let (repo, _bare) = TestRepo::with_remote();
    let git = repo.open();
    repo.git(&["switch", "-q", "-c", "x"]);
    repo.commit("b", "1", "only here");
    repo.git(&["switch", "-q", "main"]);
    let only = |repo: &TestRepo| unique_commits(&repo.open(), "x").unwrap();
    let found = only(&repo);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1, "only here");
    assert!(repo.git(&["rev-parse", "x"]).starts_with(&found[0].0));

    repo.git(&["tag", "x", "x"]);
    assert!(only(&repo).is_empty());
    repo.git(&["tag", "-d", "x"]);
    repo.git(&["branch", "copy", "x"]);
    assert!(only(&repo).is_empty());
    repo.git(&["branch", "-D", "copy"]);
    repo.git(&["push", "-q", "origin", "x"]);
    assert!(only(&repo).is_empty());
    delete_branch(&git, "x").unwrap();
    assert!(!has_branch(&repo, "x"));
}

#[test]
fn a_refused_switch_keeps_the_changes() {
    let repo = TestRepo::new();
    repo.commit("a", "1", "one");
    repo.git(&["switch", "-q", "-c", "x"]);
    repo.commit("a", "2", "two");
    repo.git(&["switch", "-q", "main"]);
    repo.write("a", "mine");
    let error = switch(&repo.open(), "x").unwrap_err();
    assert!(error.to_string().contains("would be overwritten"));
    assert_eq!(repo.read("a"), "mine");
    assert_eq!(repo.git(&["stash", "list"]), "");
    assert_eq!(head(&repo), on("main"));
}

#[test]
fn creates_plain_and_annotated_tags() {
    let repo = TestRepo::new();
    let first = repo.commit("a", "1", "one");
    repo.commit("a", "2", "two");
    repo.git(&["config", "tag.gpgSign", "false"]);
    let git = repo.open();
    create_tag(&git, "plain", &first, None).unwrap();
    create_tag(&git, "noted", "HEAD", Some("Fixes:\n# keep")).unwrap();
    assert_eq!(repo.git(&["rev-parse", "plain"]), first);
    let text = repo.git(&["tag", "-l", "--format=%(contents)", "noted"]);
    assert_eq!(text.trim(), "Fixes:\n# keep");
    assert!(create_tag(&git, "plain", "HEAD", None).is_err());
}

#[test]
fn deleting_a_tag_leaves_the_remote_tag() {
    let (repo, bare) = TestRepo::with_remote();
    let git = repo.open();
    create_tag(&git, "v1", "HEAD", None).unwrap();
    push_tag(&git, "origin", "v1").unwrap();
    let sha = repo.git(&["rev-parse", "v1"]);
    delete_tag(&git, "v1", &sha).unwrap();
    assert_eq!(repo.git(&["tag"]), "");
    assert_eq!(run(bare.path(), &["tag"]), "v1");
    delete_remote_tag(&git, "origin", "v1", &sha).unwrap();
    assert_eq!(run(bare.path(), &["tag"]), "");
}

#[test]
fn publish_sets_the_upstream() {
    let (repo, bare) = TestRepo::with_remote();
    let git = repo.open();
    create_branch(&git, "x", "main", true).unwrap();
    publish(&git, "origin", "x").unwrap();
    assert_eq!(upstream(&repo, "x").as_deref(), Some("origin/x"));
    assert!(run(bare.path(), &["branch"]).contains('x'));
    delete_remote_branch(&git, "origin", "x", &repo.git(&["rev-parse", "x"])).unwrap();
    assert!(!run(bare.path(), &["branch"]).contains('x'));
}

#[test]
fn pull_and_push_move_commits() {
    let (repo, bare) = TestRepo::with_remote();
    let other = TestRepo::clone_of(bare.path());
    other.commit("b", "1", "theirs");
    push(&other.open()).unwrap();
    let git = repo.open();
    pull(&git).unwrap();
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]), "theirs");
    repo.commit("c", "1", "mine");
    push(&git).unwrap();
    assert_eq!(run(bare.path(), &["log", "-1", "--format=%s"]), "mine");
}

#[test]
fn push_is_rejected_without_forcing() {
    let (repo, bare) = TestRepo::with_remote();
    let other = TestRepo::clone_of(bare.path());
    other.commit("b", "1", "theirs");
    push(&other.open()).unwrap();
    repo.commit("c", "1", "mine");
    assert!(matches!(push(&repo.open()), Err(GitError::Failed { .. })));
    assert_eq!(run(bare.path(), &["log", "-1", "--format=%s"]), "theirs");
}

#[test]
fn fetch_drops_branches_deleted_on_the_remote() {
    let (repo, bare) = TestRepo::with_remote();
    let git = repo.open();
    create_branch(&git, "x", "main", false).unwrap();
    publish(&git, "origin", "x").unwrap();
    run(bare.path(), &["branch", "-D", "x"]);
    fetch(&git).unwrap();
    let refs = read_refs(&git).unwrap();
    let x = refs.local.iter().find(|branch| branch.name == "x").unwrap();
    assert_eq!(x.track, Track::Gone);
}

#[test]
fn a_branch_and_tag_with_the_same_name_stay_separate() {
    let (repo, bare) = TestRepo::with_remote();
    let git = repo.open();
    let old = repo.git(&["rev-parse", "HEAD"]);
    create_tag(&git, "same", &old, None).unwrap();
    create_branch(&git, "same", "main", true).unwrap();
    let new = repo.commit("b", "1", "two");
    publish(&git, "origin", "same").unwrap();
    assert_eq!(run(bare.path(), &["tag"]), "");
    push_tag(&git, "origin", "same").unwrap();
    switch(&git, "main").unwrap();
    merge(&git, "same").unwrap();
    assert_eq!(repo.git(&["rev-parse", "main"]), new);
    create_branch(&git, "from-branch", "same", false).unwrap();
    assert_eq!(repo.git(&["rev-parse", "from-branch"]), new);
    create_branch(&git, "from-tag", "refs/tags/same", false).unwrap();
    assert_eq!(repo.git(&["rev-parse", "from-tag"]), old);
    create_tag(&git, "copy", "same", None).unwrap();
    assert_eq!(repo.git(&["rev-parse", "copy"]), new);
    switch(&git, "from-tag").unwrap();
    rebase(&git, "same").unwrap();
    assert_eq!(repo.git(&["rev-parse", "from-tag"]), new);
    switch(&git, "main").unwrap();
    delete_remote_tag(
        &git,
        "origin",
        "same",
        &repo.git(&["rev-parse", "refs/tags/same"]),
    )
    .unwrap();
    assert!(run(bare.path(), &["branch"]).contains("same"));
    delete_branch(&git, "same").unwrap();
    assert_eq!(repo.git(&["tag"]), "copy\nsame");
}

#[test]
fn merges_and_rebases() {
    let repo = TestRepo::new();
    repo.commit("a", "1", "one");
    repo.git(&["switch", "-q", "-c", "x"]);
    repo.commit("b", "1", "side");
    repo.git(&["switch", "-q", "main"]);
    let top = repo.commit("c", "1", "main work");
    let git = repo.open();
    switch(&git, "x").unwrap();
    rebase(&git, "main").unwrap();
    assert_eq!(repo.git(&["rev-parse", "x~1"]), top);
    switch(&git, "main").unwrap();
    repo.commit("d", "1", "more");
    merge(&git, "x").unwrap();
    let subject = repo.git(&["log", "-1", "--format=%s"]);
    assert_eq!(subject, "Merge branch 'x'");
}

#[test]
fn rejects_bad_names() {
    let git = TestRepo::new();
    let git = git.open();
    for name in ["a b", "-x", "a..b", "", "x.lock", "@{-1}", "HEAD"] {
        assert!(!valid_branch_name(&git, name), "{name}");
    }
    for name in ["a b", "-x", "a..b", ""] {
        assert!(!valid_tag_name(&git, name), "{name}");
    }
    assert!(valid_branch_name(&git, "feature/x"));
    assert!(valid_tag_name(&git, "v1.0"));
}

#[test]
fn finds_the_remote_to_publish_to() {
    let (repo, bare) = TestRepo::with_remote();
    let git = repo.open();
    let url = bare.path().to_str().unwrap();
    assert_eq!(
        publish_remote(&git, "main").unwrap().as_deref(),
        Some("origin")
    );
    repo.git(&["remote", "add", "b", url]);
    assert_eq!(
        publish_remote(&git, "main").unwrap().as_deref(),
        Some("origin")
    );
    repo.git(&["config", "remote.pushDefault", "b"]);
    assert_eq!(publish_remote(&git, "main").unwrap().as_deref(), Some("b"));
    repo.git(&["config", "--unset", "remote.pushDefault"]);
    repo.git(&["remote", "rename", "origin", "a"]);
    assert_eq!(publish_remote(&git, "main").unwrap(), None);
}
