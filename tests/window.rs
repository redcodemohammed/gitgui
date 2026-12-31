mod common;
#[path = "support/ui.rs"]
mod ui;
use common::TestRepo;
use gitgui::app::Selection;
use gitgui::settings::Settings;
use gpui_kit::TestAppContext;
use ui::Ui;

#[gpui_kit::test]
fn shows_branches_tags_and_commits(cx: &mut TestAppContext) {
    let (repo, _bare) = TestRepo::with_remote();
    let first = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["tag", "v1"]);
    repo.git(&["branch", "side"]);
    let second = repo.commit("a.txt", "2", "second");
    let ui = Ui::open(cx, &repo);
    assert_eq!(ui.label(cx, "branch:main"), "main, current, ↑1");
    assert_eq!(ui.label(cx, "branch:side"), "side, merged");
    assert!(ui.shows(cx, "remote:origin/main"));
    assert!(ui.shows(cx, "tag:v1"));
    let label = ui.label(cx, &format!("commit:{second}"));
    assert_eq!(label, "second, main");
    let label = ui.label(cx, &format!("commit:{first}"));
    assert_eq!(label, "first, side, origin/main, v1");
    assert_eq!(ui.selected(cx, "branch:main"), Some(true));
}

#[gpui_kit::test]
fn filter_narrows_the_sidebar(cx: &mut TestAppContext) {
    let repo = TestRepo::new();
    repo.commit("a", "1", "one");
    repo.git(&["branch", "Feature/Login"]);
    repo.git(&["tag", "login-v1"]);
    let ui = Ui::open(cx, &repo);
    ui.press(cx, "/");
    ui.type_text(cx, "login");
    assert!(ui.shows(cx, "branch:Feature/Login"));
    assert!(ui.shows(cx, "tag:login-v1"));
    assert!(!ui.shows(cx, "branch:main"));
    ui.press(cx, "escape");
    assert!(ui.shows(cx, "branch:main"));
}

#[gpui_kit::test]
fn selecting_a_branch_selects_its_commit(cx: &mut TestAppContext) {
    let repo = TestRepo::new();
    let first = repo.commit("a", "1", "one");
    repo.git(&["branch", "old"]);
    let second = repo.commit("a", "2", "two");
    let ui = Ui::open(cx, &repo);
    assert_eq!(ui.selected(cx, &format!("commit:{second}")), Some(true));
    ui.click(cx, "branch:old");
    assert_eq!(ui.selected(cx, "branch:old"), Some(true));
    assert_eq!(ui.selected(cx, "branch:main"), Some(false));
    assert_eq!(ui.selected(cx, &format!("commit:{first}")), Some(true));
    assert_eq!(ui.selected(cx, &format!("commit:{second}")), Some(false));
    assert_eq!(ui.label(cx, "compare"), "0 ahead, 1 behind");
}

#[gpui_kit::test]
fn arrows_move_between_commits(cx: &mut TestAppContext) {
    let repo = TestRepo::new();
    let first = repo.commit("a", "1", "one");
    let second = repo.commit("a", "2", "two");
    let ui = Ui::open(cx, &repo);
    ui.click(cx, &format!("commit:{second}"));
    ui.press(cx, "down");
    let selected = |cx: &mut TestAppContext| ui.state.read_with(cx, |s, _| s.selection.clone());
    assert_eq!(selected(cx), Some(Selection::Commit(first.clone())));
    ui.press(cx, "down");
    assert_eq!(selected(cx), Some(Selection::Commit(first)));
    ui.press(cx, "up");
    assert_eq!(selected(cx), Some(Selection::Commit(second)));
}

#[gpui_kit::test]
fn a_new_repository_says_there_are_no_commits_yet(cx: &mut TestAppContext) {
    let repo = TestRepo::new();
    let ui = Ui::open(cx, &repo);
    assert!(ui.shows(cx, "no-commits"));
    assert_eq!(ui.label(cx, "head"), "main");
    repo.commit("a", "1", "one");
    ui.press(cx, "ctrl-r");
    assert!(!ui.shows(cx, "no-commits"));
    repo.git(&["switch", "-q", "--detach"]);
    let short = repo.git(&["rev-parse", "HEAD"])[..7].to_string();
    ui.press(cx, "ctrl-r");
    assert_eq!(ui.label(cx, "head"), format!("Detached at {short}"));
}

#[gpui_kit::test]
fn a_late_refresh_does_not_replace_a_newer_one(cx: &mut TestAppContext) {
    let first = TestRepo::new();
    first.commit("a", "1", "one");
    let second = TestRepo::new();
    second.commit("a", "1", "two");
    let ui = Ui::empty(cx);
    // Both are asked for before either is read.
    ui.state.update(cx, |state, cx| {
        state.open(first.path(), cx);
        state.open(second.path(), cx);
    });
    ui.settle(cx);
    ui.state.read_with(cx, |state, _| {
        assert_eq!(state.git.as_ref().unwrap().root(), second.path());
        let snapshot = state.snapshot.as_ref().unwrap();
        assert_eq!(snapshot.log.commits[0].subject, "two");
    });
}

#[gpui_kit::test]
fn a_selection_that_disappears_falls_back_to_the_current_branch(cx: &mut TestAppContext) {
    let repo = TestRepo::new();
    repo.commit("a", "1", "one");
    repo.git(&["branch", "x"]);
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "branch:x");
    repo.git(&["branch", "-D", "x"]);
    ui.press(cx, "ctrl-r");
    assert_eq!(ui.selected(cx, "branch:main"), Some(true));
}

#[gpui_kit::test]
fn opening_a_missing_recent_repository_shows_an_error(cx: &mut TestAppContext) {
    let ui = Ui::empty(cx);
    assert!(ui.shows(cx, "open-folder"));
    let repo = TestRepo::new();
    let path = repo.path();
    ui.open_path(cx, path.clone());
    let file = ui.config.path().join("settings.json");
    assert_eq!(Settings::load(&file).recent, std::slice::from_ref(&path));
    drop(repo);
    ui.open_path(cx, path.clone());
    assert!(ui.label(cx, "error").contains("isn't a git repository"));
    ui.click(cx, "forget");
    assert!(!ui.shows(cx, "error"));
    assert!(Settings::load(&file).recent.is_empty());
}

#[gpui_kit::test]
fn loads_older_commits_near_the_end(cx: &mut TestAppContext) {
    let repo = TestRepo::new();
    let mut script = String::new();
    for n in 1..=1100 {
        script += &format!("commit refs/heads/main\ncommitter A <a@b> {n} +0000\ndata 2\nc\n\n");
    }
    repo.write("script", &script);
    let done = std::process::Command::new("git")
        .arg("fast-import")
        .stdin(std::fs::File::open(repo.path().join("script")).unwrap())
        .current_dir(repo.path())
        .output()
        .unwrap();
    assert!(done.status.success());
    let ui = Ui::open(cx, &repo);
    let count = |cx: &mut TestAppContext| {
        ui.state.read_with(cx, |state, _| {
            state.snapshot.as_ref().unwrap().log.commits.len()
        })
    };
    assert_eq!(count(cx), 1000);
    ui.with(cx, |window, cx| {
        use gpui_kit::test::TestWindowExt;
        let far = gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-32_000.));
        window.scroll("graph", gpui_kit::ScrollDelta::Pixels(far), cx);
    });
    ui.settle(cx);
    assert_eq!(count(cx), 1100);
}

#[gpui_kit::test]
fn only_tags_in_view_are_drawn(cx: &mut TestAppContext) {
    let repo = TestRepo::new();
    let sha = repo.commit("a", "1", "one");
    let tag = |n: usize| format!("{sha} refs/tags/t{n:03}\n");
    let packed: String = (0..300).map(tag).collect();
    let packed = format!("# pack-refs with: peeled fully-peeled sorted \n{packed}");
    repo.write(".git/packed-refs", packed);
    let ui = Ui::open(cx, &repo);
    assert!(ui.shows(cx, "tag:t000"));
    assert!(!ui.shows(cx, "tag:t299"));
    ui.press(cx, "/");
    ui.type_text(cx, "t299");
    assert!(ui.shows(cx, "tag:t299"));
}

#[gpui_kit::test]
fn opening_another_repository_during_a_change_says_why_not(cx: &mut TestAppContext) {
    let repo = TestRepo::new();
    repo.commit("a", "1", "one");
    let ui = Ui::open(cx, &repo);
    ui.state.update(cx, |state, cx| {
        state.act("Fetching…", |git| git.write(&["status"]), cx);
        state.open("/somewhere".into(), cx);
        let error = state.error.as_ref().unwrap();
        assert!(error.message.contains("still running"), "{error:?}");
    });
}

#[gpui_kit::test]
fn older_commits_load_after_changing_repositories_midway(cx: &mut TestAppContext) {
    let long = TestRepo::new();
    let commit = |n: usize| {
        let who = format!("committer A <a@example.com> {} +0000", 1_700_000_000 + n);
        format!("commit refs/heads/main\n{who}\ndata 1\nx\n")
    };
    let stream: String = (0..1200).map(commit).collect();
    long.write("stream", stream);
    let file = long.path().join("stream").display().to_string();
    let import = format!("alias.load=!git fast-import --quiet < '{file}'");
    long.git(&["-c", &import, "load"]);
    let other = TestRepo::new();
    other.commit("a", "1", "one");
    let ui = Ui::open(cx, &long);
    let commits = |cx: &mut TestAppContext| {
        ui.state.read_with(cx, |state, _| {
            state.snapshot.as_ref().unwrap().log.commits.len()
        })
    };
    assert_eq!(commits(cx), 1000);
    ui.state.update(cx, |state, cx| {
        state.load_more(cx);
        state.open(other.path(), cx);
    });
    ui.settle(cx);
    ui.open_path(cx, long.path());
    ui.state.update(cx, |state, cx| state.load_more(cx));
    ui.settle(cx);
    assert_eq!(commits(cx), 1200);
}

#[gpui_kit::test]
fn a_narrow_window_leaves_room_for_the_graph(cx: &mut TestAppContext) {
    use gpui_kit::{px, size, test::TestWindowExt};
    let repo = TestRepo::new();
    repo.commit("a", "1", "one");
    let ui = Ui::open(cx, &repo);
    let width =
        |cx: &mut TestAppContext| ui.with(cx, |window, _| window.find("graph").bounds().size.width);
    assert_eq!(width(cx), px(1440. - 310. - 320.));
    cx.simulate_window_resize(ui.handle.into(), size(px(960.), px(480.)));
    ui.settle(cx);
    assert_eq!(width(cx), px(960. - 250. - 270.));
}
