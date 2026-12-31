mod common;
use std::path::{Path, PathBuf};

use common::{TestRepo, run};
use gitgui::git::worktree::{self, Checkout, Loss, Worktree, read_worktrees};
use gitgui::git::{Git, PAGE, read_log_with};

fn list(repo: &TestRepo) -> Vec<Worktree> {
    read_worktrees(&repo.open()).unwrap()
}

/// A repository in `app`, with room beside it.
fn app() -> (TestRepo, tempfile::TempDir) {
    let repo = TestRepo::new();
    repo.commit("a", "1", "one");
    repo.git(&["branch", "side"]);
    (repo, tempfile::tempdir().unwrap())
}

fn at(dir: &tempfile::TempDir, name: &str) -> PathBuf {
    dir.path().canonicalize().unwrap().join(name)
}

fn add(repo: &TestRepo, path: &Path, branch: &str) {
    let what = Checkout::Branch(branch.into());
    worktree::add(&repo.open(), path, &what).unwrap();
}

#[test]
fn a_plain_repository_has_only_its_main_folder() {
    let (repo, _dir) = app();
    let all = list(&repo);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].path, repo.path());
    assert_eq!(all[0].branch.as_deref(), Some("main"));
    assert!(all[0].main && all[0].current && !all[0].gone);
    assert_eq!(all[0].locked, None);
}

#[test]
fn lists_what_each_folder_has_checked_out() {
    let (repo, dir) = app();
    let sha = repo.git(&["rev-parse", "HEAD"]);
    let (side, loose) = (at(&dir, "my side ü"), at(&dir, "loose"));
    add(&repo, &side, "side");
    repo.git(&["worktree", "add", "-q", "--detach", loose.to_str().unwrap()]);
    let all = list(&repo);
    assert_eq!(all.len(), 3);
    assert_eq!((&all[1].path, all[1].branch.as_deref()), (&loose, None));
    assert_eq!(
        (&all[2].path, all[2].branch.as_deref()),
        (&side, Some("side"))
    );
    assert_eq!(all[1].sha, sha);
    assert!(!all[1].main && !all[1].current);
    // Seen from the other folder, that one is the current one.
    let all = read_worktrees(&Git::open(&side).unwrap()).unwrap();
    assert!(all[0].main && !all[0].current && all[2].current);
}

#[test]
fn a_bare_repository_has_no_main_folder() {
    let (repo, dir) = app();
    let bare = at(&dir, "app.git");
    run(
        dir.path(),
        &[
            "clone",
            "-q",
            "--bare",
            repo.path().to_str().unwrap(),
            "app.git",
        ],
    );
    let side = at(&dir, "side");
    run(
        &bare,
        &["worktree", "add", "-q", side.to_str().unwrap(), "side"],
    );
    let all = read_worktrees(&Git::open(&side).unwrap()).unwrap();
    assert_eq!(all.len(), 1);
    assert!(!all[0].main && all[0].current);
}

/// Git lists the hidden folder of a submodule instead of its real one.
#[test]
fn a_repository_kept_elsewhere_is_found_by_its_files() {
    let dir = tempfile::tempdir().unwrap();
    common::isolate();
    let hidden = at(&dir, "hidden");
    let args = ["init", "-q", "-b", "main", "--separate-git-dir"];
    run(
        dir.path(),
        &[&args[..], &[hidden.to_str().unwrap(), "app"]].concat(),
    );
    let app = at(&dir, "app");
    run(
        &app,
        &[
            "-c",
            "user.name=A",
            "-c",
            "user.email=a@example.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ],
    );
    let all = read_worktrees(&Git::open(&app).unwrap()).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].path, app);
    assert!(all[0].main && all[0].current);
}

#[test]
fn adds_a_folder_with_a_new_branch() {
    let (repo, dir) = app();
    let first = repo.git(&["rev-parse", "HEAD"]);
    repo.commit("a", "2", "two");
    let path = at(&dir, "deep/er");
    let what = Checkout::New {
        name: "topic".into(),
        start: first.clone(),
    };
    worktree::add(&repo.open(), &path, &what).unwrap();
    let all = list(&repo);
    assert_eq!(all[1].branch.as_deref(), Some("topic"));
    assert_eq!(all[1].sha, first);
}

#[test]
fn a_new_branch_from_a_remote_one_does_not_follow_it() {
    let (repo, _bare) = TestRepo::with_remote();
    let dir = tempfile::tempdir().unwrap();
    let what = Checkout::New {
        name: "topic".into(),
        start: "refs/remotes/origin/main".into(),
    };
    worktree::add(&repo.open(), &at(&dir, "w"), &what).unwrap();
    assert!(!repo.try_git(&["rev-parse", "topic@{upstream}"]));
}

#[test]
fn a_tag_with_the_same_name_is_not_taken_for_the_branch() {
    let (repo, dir) = app();
    repo.git(&["switch", "-q", "side"]);
    let tip = repo.commit("a", "2", "two");
    repo.git(&["switch", "-q", "main"]);
    repo.git(&["tag", "side", "main"]);
    add(&repo, &at(&dir, "w"), "side");
    let all = list(&repo);
    assert_eq!(all[1].branch.as_deref(), Some("side"));
    assert_eq!(all[1].sha, tip);
    assert_eq!(
        worktree::loss(&repo.open(), &all[1]).unwrap(),
        Loss::default()
    );
}

#[test]
fn knows_what_removing_would_lose() {
    let (repo, dir) = app();
    let path = at(&dir, "w");
    add(&repo, &path, "side");
    let git = repo.open();
    assert_eq!(
        worktree::loss(&git, &list(&repo)[1]).unwrap(),
        Loss::default()
    );
    std::fs::write(path.join("a"), "changed").unwrap();
    std::fs::write(path.join("new ü"), "new").unwrap();
    // They may have told git not to mention new files.
    repo.git(&["config", "status.showUntrackedFiles", "no"]);
    let loss = worktree::loss(&git, &list(&repo)[1]).unwrap();
    assert_eq!(loss.files, ["a", "new ü"]);
    assert!(loss.commits.is_empty());
    run(&path, &["mv", "-f", "a", "b"]);
    let loss = worktree::loss(&git, &list(&repo)[1]).unwrap();
    assert_eq!(loss.files, ["b", "new ü"]);

    assert!(worktree::remove(&git, &path, false).is_err());
    assert!(path.exists());
    worktree::remove(&git, &path, true).unwrap();
    assert!(!path.exists());
    assert_eq!(list(&repo).len(), 1);
    // The branch stays.
    repo.git(&["rev-parse", "side"]);
}

#[test]
fn commits_on_no_branch_count_as_lost() {
    let (repo, dir) = app();
    let path = at(&dir, "w");
    repo.git(&["worktree", "add", "-q", "--detach", path.to_str().unwrap()]);
    run(&path, &["commit", "-q", "--allow-empty", "-m", "only here"]);
    let git = repo.open();
    let subjects =
        |loss: Loss| -> Vec<String> { loss.commits.into_iter().map(|it| it.1).collect() };
    let loss = worktree::loss(&git, &list(&repo)[1]).unwrap();
    assert_eq!(subjects(loss), ["only here"]);
    // The same when the folder is gone.
    std::fs::remove_dir_all(&path).unwrap();
    let all = list(&repo);
    assert!(all[1].gone);
    assert_eq!(
        subjects(worktree::loss(&git, &all[1]).unwrap()),
        ["only here"]
    );
}

#[test]
fn the_log_can_include_what_no_branch_has() {
    let (repo, dir) = app();
    let path = at(&dir, "w");
    repo.git(&["worktree", "add", "-q", "--detach", path.to_str().unwrap()]);
    run(&path, &["commit", "-q", "--allow-empty", "-m", "only here"]);
    let sha = run(&path, &["rev-parse", "HEAD"]);
    let missing = "1".repeat(40);
    let log = read_log_with(&repo.open(), PAGE, &[&sha, &missing]).unwrap();
    assert!(log.commits.iter().any(|commit| commit.sha == sha));
}

#[test]
fn locks_and_unlocks() {
    let (repo, dir) = app();
    let path = at(&dir, "w");
    add(&repo, &path, "side");
    let git = repo.open();
    worktree::lock(&git, &path).unwrap();
    assert_eq!(list(&repo)[1].locked.as_deref(), Some(""));
    assert!(worktree::remove(&git, &path, true).is_err());
    worktree::unlock(&git, &path).unwrap();
    assert_eq!(list(&repo)[1].locked, None);
    let text = path.to_str().unwrap();
    repo.git(&[
        "worktree",
        "lock",
        "--reason",
        "on a \"usb\" drive, ü\\",
        text,
    ]);
    let all = list(&repo);
    assert_eq!(all[1].locked.as_deref(), Some("on a \"usb\" drive, ü\\"));
    // Git keeps a locked entry, even without its folder.
    std::fs::remove_dir_all(&path).unwrap();
    assert!(list(&repo)[1].gone);
    worktree::prune(&git).unwrap();
    assert_eq!(list(&repo).len(), 2);
}

#[test]
fn moves_a_folder() {
    let (repo, dir) = app();
    let (from, to) = (at(&dir, "w"), at(&dir, "new/place"));
    add(&repo, &from, "side");
    let git = repo.open();
    // Git alone would put it inside a folder that exists.
    std::fs::create_dir(at(&dir, "taken")).unwrap();
    assert!(worktree::move_to(&git, &from, &at(&dir, "taken")).is_err());
    assert!(from.exists());
    worktree::move_to(&git, &from, &to).unwrap();
    assert!(!from.exists());
    assert_eq!(list(&repo)[1].path, to);
}

#[test]
fn clears_entries_whose_folder_is_gone() {
    let (repo, dir) = app();
    let (kept, gone) = (at(&dir, "kept"), at(&dir, "gone"));
    add(&repo, &kept, "side");
    repo.git(&["branch", "other"]);
    add(&repo, &gone, "other");
    std::fs::remove_dir_all(&gone).unwrap();
    assert!(list(&repo)[1].gone && !list(&repo)[2].gone);
    worktree::prune(&repo.open()).unwrap();
    let all = list(&repo);
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].path, kept);
}

#[test]
fn suggests_a_folder_beside_the_repository() {
    let app = Path::new("/home/ana/code/app");
    let suggested = worktree::suggested_folder(app, "feature/lanes");
    assert_eq!(suggested, Path::new("/home/ana/code/app-feature-lanes"));
}

#[test]
fn checks_a_typed_folder() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(at(&dir, "empty")).unwrap();
    std::fs::write(at(&dir, "file"), "").unwrap();
    let problem = |path: &Path, moving| worktree::folder_problem(path, moving).is_some();
    assert!(problem(Path::new("app-side"), false));
    assert!(problem(&at(&dir, ""), false));
    assert!(problem(&at(&dir, "file"), false));
    assert!(!problem(&at(&dir, "empty"), false));
    assert!(problem(&at(&dir, "empty"), true));
    assert!(!problem(&at(&dir, "new"), true));
}
