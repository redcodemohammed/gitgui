mod common;
use common::{TestRepo, run};
use gitgui::git::{Head, Track, ahead_behind, merged_into, read_refs, read_status};

#[test]
fn lists_branches_with_tracking() {
    let (repo, _bare) = TestRepo::with_remote();
    repo.git(&["branch", "alone"]);
    repo.git(&["switch", "-q", "-c", "gone"]);
    repo.git(&["push", "-q", "-u", "origin", "gone"]);
    repo.git(&["push", "-q", "origin", "--delete", "gone"]);
    repo.git(&["switch", "-q", "main"]);
    assert_eq!(track(&repo, "main"), Track::InSync);
    repo.commit("a.txt", "two\n", "second");
    repo.commit("a.txt", "three\n", "third");
    assert_eq!(
        track(&repo, "main"),
        Track::Diverged {
            ahead: 2,
            behind: 0
        }
    );
    assert_eq!(track(&repo, "gone"), Track::Gone);
    assert_eq!(track(&repo, "alone"), Track::None);
    let refs = read_refs(&repo.open()).unwrap();
    let main = refs.local.iter().find(|b| b.name == "main").unwrap();
    assert!(main.current);
    assert_eq!(main.upstream.as_deref(), Some("origin/main"));
    assert_eq!(refs.local.iter().filter(|b| b.current).count(), 1);
}

fn track(repo: &TestRepo, name: &str) -> Track {
    let refs = read_refs(&repo.open()).unwrap();
    refs.local
        .into_iter()
        .find(|branch| branch.name == name)
        .unwrap()
        .track
}

#[test]
fn keeps_slashes_in_remote_branch_names() {
    let (repo, _bare) = TestRepo::with_remote();
    repo.git(&["push", "-q", "origin", "main:feature/x"]);
    let refs = read_refs(&repo.open()).unwrap();
    let names: Vec<_> = refs
        .remote
        .iter()
        .map(|b| (b.remote.as_str(), b.name.as_str()))
        .collect();
    assert_eq!(names, [("origin", "feature/x"), ("origin", "main")]);
}

#[test]
fn remote_names_may_contain_a_slash() {
    let (repo, bare) = TestRepo::with_remote();
    let url = bare.path().to_str().unwrap();
    repo.git(&["remote", "add", "team/fork", url]);
    repo.git(&["fetch", "-q", "team/fork"]);
    let refs = read_refs(&repo.open()).unwrap();
    assert!(
        refs.remote
            .iter()
            .any(|b| b.remote == "team/fork" && b.name == "main")
    );
}

#[test]
fn annotated_tags_point_at_their_commit() {
    let repo = TestRepo::new();
    let sha = repo.commit("a", "1", "one");
    repo.git(&["tag", "plain"]);
    repo.git(&["tag", "-a", "noted", "-m", "x"]);
    let tags = read_refs(&repo.open()).unwrap().tags;
    assert_eq!(tags.len(), 2);
    assert!(tags.iter().all(|tag| tag.commit == sha));
    assert!(tags.iter().any(|tag| tag.name == "noted" && tag.annotated));
    assert!(tags.iter().any(|tag| tag.name == "plain" && !tag.annotated));
}

#[test]
fn main_branch_is_found() {
    let name = |repo: &TestRepo| read_refs(&repo.open()).unwrap().main.map(|main| main.name);
    let (repo, bare) = TestRepo::with_remote();
    run(bare.path(), &["branch", "trunk", "main"]);
    repo.git(&["fetch", "-q"]);
    assert_eq!(name(&repo).as_deref(), Some("main"));
    repo.git(&["remote", "set-head", "origin", "trunk"]);
    assert_eq!(name(&repo).as_deref(), Some("origin/trunk"));
    repo.git(&["branch", "-q", "trunk", "origin/trunk"]);
    assert_eq!(name(&repo).as_deref(), Some("trunk"));

    let old = TestRepo::new();
    assert_eq!(name(&old), None);
    old.commit("a", "1", "one");
    old.git(&["branch", "-m", "master"]);
    assert_eq!(name(&old).as_deref(), Some("master"));
    old.git(&["branch", "-m", "other"]);
    assert_eq!(name(&old), None);
}

#[test]
fn reads_unborn_and_detached_heads() {
    let repo = TestRepo::new();
    let head = |repo: &TestRepo| read_status(&repo.open()).unwrap().head;
    assert_eq!(head(&repo), Head::Unborn("main".into()));
    let sha = repo.commit("a", "1", "one");
    assert_eq!(head(&repo), Head::Branch("main".into()));
    repo.git(&["switch", "-q", "--detach"]);
    assert_eq!(head(&repo), Head::Detached(sha));
}

#[test]
fn counts_changed_files() {
    let repo = TestRepo::new();
    repo.commit("a", "1", "one");
    repo.commit("old name", "some longer content\n", "two");
    assert_eq!(read_status(&repo.open()).unwrap().changed, 0);
    repo.write("a", "2");
    repo.write("new", "x");
    assert_eq!(read_status(&repo.open()).unwrap().changed, 2);
    repo.git(&["mv", "old name", "new name"]);
    assert_eq!(read_status(&repo.open()).unwrap().changed, 3);
}

#[test]
fn compares_branches() {
    let repo = TestRepo::new();
    repo.commit("a", "1", "one");
    repo.git(&["branch", "done"]);
    repo.git(&["switch", "-q", "-c", "x"]);
    repo.commit("b", "1", "two");
    repo.git(&["switch", "-q", "main"]);
    repo.commit("c", "1", "three");
    repo.commit("c", "2", "four");
    let git = repo.open();
    assert_eq!(ahead_behind(&git, "x", "main").unwrap(), (1, 2));
    let merged = merged_into(&git, "main").unwrap();
    assert!(merged.contains("done") && !merged.contains("x"));
}
