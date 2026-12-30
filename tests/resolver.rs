mod common;
#[path = "support/ui.rs"]
mod ui;

use common::TestRepo;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestQueryExt;
use ui::Ui;

/// Enough lines that git keeps the conflicts around them apart.
const SAME: &str = "a\nb\nc\nd\ne\nf\ng\nh\n";

/// Two conflicts per file: the first and the last line differ.
fn sides(who: &str) -> String {
    format!("top {who}\n{SAME}end {who}\n")
}

/// `main` and `feature` both changed each file; `main` is checked out.
fn diverged(files: &[&str]) -> TestRepo {
    let repo = TestRepo::new();
    for file in files {
        repo.commit(file, sides("base"), "base");
    }
    repo.git(&["switch", "-q", "-c", "feature"]);
    for file in files {
        repo.commit(file, sides("theirs"), &format!("feature changes {file}"));
    }
    repo.git(&["switch", "-q", "main"]);
    for file in files {
        repo.commit(file, sides("ours"), &format!("main changes {file}"));
    }
    repo
}

fn merging(files: &[&str]) -> TestRepo {
    let repo = diverged(files);
    assert!(!repo.try_git(&["merge", "feature"]));
    repo
}

fn result(ui: &Ui, cx: &mut TestAppContext) -> String {
    ui.with(cx, |window, _| {
        let editor = window.find_by_label("Result");
        editor.value().unwrap_or_default().to_string()
    })
}

/// Adds text at the end of the result by hand.
fn type_at_end(ui: &Ui, cx: &mut TestAppContext, text: &str) {
    ui.click_label(cx, "Result");
    ui.press(cx, "ctrl-end");
    ui.type_text(cx, text);
}

#[gpui_kit::test]
fn opens_when_a_merge_conflicts(cx: &mut TestAppContext) {
    let repo = diverged(&["a"]);
    let ui = Ui::open(cx, &repo);
    assert!(!ui.shows(cx, "resolver"));
    ui.state.update(cx, |state, cx| {
        state.act(
            "Merging…",
            |git| gitgui::git::actions::merge(git, "feature"),
            cx,
        )
    });
    ui.settle(cx);
    assert_eq!(ui.label(cx, "resolver"), "Merging feature into main");
    assert_eq!(ui.label(cx, "ours:0"), "Ours main\ntop ours");
    assert_eq!(ui.label(cx, "theirs:0"), "Theirs feature\ntop theirs");
    assert_eq!(ui.label(cx, "conflict:1"), "Conflict 2 of 2, Not resolved");
    assert_eq!(ui.label(cx, "file:a"), "a, 2 conflicts");
    // The conflict is not an error, and the graph is not there to act on.
    assert!(!ui.shows(cx, "error"));
    assert!(!ui.shows(cx, "graph"));
    ui.press(cx, "n");
    assert!(!ui.shows(cx, "dialog"));
}

#[gpui_kit::test]
fn resolves_a_merge_end_to_end(cx: &mut TestAppContext) {
    let repo = merging(&["a"]);
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "use-theirs:0");
    assert_eq!(ui.label(cx, "conflict:0"), "Conflict 1 of 2, Using feature");
    ui.click(cx, "use-both:1");
    assert_eq!(ui.label(cx, "conflict:1"), "Conflict 2 of 2, Using both");
    let expected = format!("top theirs\n{SAME}end ours\nend theirs\n");
    assert_eq!(result(&ui, cx), expected);
    ui.click(cx, "mark-resolved");
    assert_eq!(repo.read("a"), expected);
    assert_eq!(ui.label(cx, "file:a"), "a, Resolved");
    ui.click(cx, "continue");
    assert!(!ui.shows(cx, "resolver"));
    assert!(ui.shows(cx, "branch:main"));
    assert_eq!(
        repo.git(&["log", "-1", "--format=%s"]),
        "Merge branch 'feature'"
    );
    assert_eq!(
        repo.git(&["rev-list", "--count", "--parents", "-1", "HEAD"]),
        "1"
    );
    assert_eq!(repo.git(&["show", "HEAD:a"]), expected.trim_end());
}

#[gpui_kit::test]
fn a_rebase_with_two_conflicting_commits_continues_to_the_second(cx: &mut TestAppContext) {
    let repo = diverged(&["a", "b"]);
    repo.git(&["switch", "-q", "feature"]);
    assert!(!repo.try_git(&["rebase", "main"]));
    let ui = Ui::open(cx, &repo);
    assert_eq!(ui.label(cx, "resolver"), "Rebasing feature onto main");
    assert_eq!(ui.label(cx, "step"), "Commit 1 of 2: feature changes a");
    assert_eq!(ui.label(cx, "ours:0"), "Ours main\ntop ours");
    for (step, file) in [(1, "a"), (2, "b")] {
        assert!(ui.shows(cx, &format!("file:{file}")), "{step}");
        ui.click(cx, "use-theirs:0");
        ui.click(cx, "use-theirs:1");
        ui.click(cx, "mark-resolved");
        ui.click(cx, "continue");
        assert!(!ui.shows(cx, "error"), "{step}");
        assert_eq!(ui.shows(cx, "resolver"), step == 1);
    }
    assert_eq!(repo.git(&["show", "HEAD:b"]), sides("theirs").trim_end());
    assert_eq!(repo.git(&["rev-list", "--count", "main..feature"]), "2");
}

#[gpui_kit::test]
fn mark_resolved_waits_for_every_block(cx: &mut TestAppContext) {
    let repo = merging(&["a"]);
    let ui = Ui::open(cx, &repo);
    assert!(ui.disabled(cx, "mark-resolved"));
    ui.click(cx, "use-ours:0");
    assert!(ui.disabled(cx, "mark-resolved"));
    ui.click(cx, "use-ours:1");
    assert!(!ui.disabled(cx, "mark-resolved"));
}

#[gpui_kit::test]
fn continue_waits_for_every_file(cx: &mut TestAppContext) {
    let repo = merging(&["a", "b"]);
    let ui = Ui::open(cx, &repo);
    assert_eq!(ui.label(cx, "file:b"), "b, 2 conflicts");
    for file in ["a", "b"] {
        assert!(ui.disabled(cx, "continue"));
        // The next file opens by itself.
        assert_eq!(ui.selected(cx, &format!("file:{file}")), Some(true));
        ui.click(cx, "use-ours:0");
        ui.click(cx, "use-ours:1");
        ui.click(cx, "mark-resolved");
    }
    assert!(!ui.disabled(cx, "continue"));
}

#[gpui_kit::test]
fn switching_sides_on_an_edited_block_asks_first(cx: &mut TestAppContext) {
    let repo = merging(&["a"]);
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "use-ours:1");
    // Switching between sides loses nothing, so it doesn't ask.
    ui.click(cx, "use-theirs:1");
    assert!(!ui.shows(cx, "dialog"));
    ui.click_label(cx, "Result");
    ui.press(cx, "ctrl-end");
    ui.press(cx, "left");
    ui.type_text(cx, "!");
    assert_eq!(
        ui.label(cx, "conflict:1"),
        "Conflict 2 of 2, Edited by hand"
    );
    ui.click(cx, "use-ours:1");
    ui.click(cx, "cancel");
    assert!(result(&ui, cx).ends_with("end theirs!\n"));
    ui.click(cx, "use-ours:1");
    ui.click(cx, "submit");
    assert!(result(&ui, cx).ends_with("h\nend ours\n"));
}

#[gpui_kit::test]
fn a_refresh_keeps_unsaved_edits(cx: &mut TestAppContext) {
    let repo = merging(&["a", "b"]);
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "use-ours:0");
    type_at_end(&ui, cx, "mine\n");
    let before = result(&ui, cx);
    ui.press(cx, "ctrl-r");
    assert_eq!(result(&ui, cx), before);
    // Looking at another file keeps them too.
    ui.click(cx, "file:b");
    assert!(!result(&ui, cx).contains("mine"));
    ui.click(cx, "file:a");
    assert_eq!(result(&ui, cx), before);
    assert!(!ui.shows(cx, "changed-on-disk"));

    repo.write("a", "from elsewhere\n");
    ui.press(cx, "ctrl-r");
    assert!(ui.shows(cx, "changed-on-disk"));
    assert_eq!(result(&ui, cx), before);
    ui.click(cx, "keep-mine");
    assert!(!ui.shows(cx, "changed-on-disk"));
    assert_eq!(result(&ui, cx), before);

    repo.write("a", "from elsewhere again\n");
    ui.press(cx, "ctrl-r");
    ui.click(cx, "use-disk");
    assert_eq!(result(&ui, cx), "from elsewhere again\n");
    assert!(!ui.disabled(cx, "mark-resolved"));
}

#[gpui_kit::test]
fn a_file_changed_just_before_saving_is_not_overwritten(cx: &mut TestAppContext) {
    let repo = merging(&["a"]);
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "use-ours:0");
    ui.click(cx, "use-ours:1");
    repo.write("a", "from elsewhere\n");
    ui.click(cx, "mark-resolved");
    assert_eq!(repo.read("a"), "from elsewhere\n");
    assert!(ui.shows(cx, "changed-on-disk"));
    ui.click(cx, "keep-mine");
    ui.click(cx, "mark-resolved");
    assert_eq!(repo.read("a"), sides("ours"));
}

#[gpui_kit::test]
fn untouched_files_follow_the_disk_without_asking(cx: &mut TestAppContext) {
    let repo = merging(&["a"]);
    let ui = Ui::open(cx, &repo);
    repo.write("a", "fixed elsewhere\n");
    ui.press(cx, "ctrl-r");
    assert!(!ui.shows(cx, "changed-on-disk"));
    assert_eq!(result(&ui, cx), "fixed elsewhere\n");
    // Marked as resolved in a terminal.
    repo.git(&["add", "a"]);
    ui.press(cx, "ctrl-r");
    assert_eq!(ui.label(cx, "file:a"), "a, Resolved");
    assert!(!ui.disabled(cx, "continue"));
}

#[gpui_kit::test]
fn a_resolved_file_can_be_changed_again(cx: &mut TestAppContext) {
    let repo = merging(&["a"]);
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "use-ours:0");
    ui.click(cx, "use-ours:1");
    ui.click(cx, "mark-resolved");
    assert!(ui.disabled(cx, "mark-resolved"));
    ui.click(cx, "use-theirs:0");
    assert_eq!(ui.label(cx, "file:a"), "a, Not saved");
    // Continuing now would leave the change out.
    ui.click(cx, "continue");
    ui.click(cx, "cancel");
    ui.click(cx, "mark-resolved");
    assert!(repo.read("a").starts_with("top theirs\n"));
    ui.click(cx, "continue");
    assert!(!ui.shows(cx, "resolver"));
    assert!(repo.git(&["show", "HEAD:a"]).starts_with("top theirs\n"));
}

#[gpui_kit::test]
fn a_binary_file_offers_only_two_sides(cx: &mut TestAppContext) {
    let repo = TestRepo::new();
    repo.commit("a.png", b"\0base", "base");
    repo.git(&["switch", "-q", "-c", "feature"]);
    repo.commit("a.png", b"\0theirs", "theirs");
    repo.git(&["switch", "-q", "main"]);
    repo.commit("a.png", b"\0ours", "ours");
    assert!(!repo.try_git(&["merge", "feature"]));
    let ui = Ui::open(cx, &repo);
    assert_eq!(ui.label(cx, "file:a.png"), "a.png, Pick a side");
    assert!(!ui.shows(cx, "mark-resolved"));
    assert_eq!(ui.label(cx, "keep-ours"), "Use ours (main)");
    ui.click(cx, "keep-theirs");
    assert_eq!(ui.label(cx, "file:a.png"), "a.png, Resolved");
    assert_eq!(repo.read("a.png"), "\0theirs");
    ui.click(cx, "continue");
    assert!(!ui.shows(cx, "resolver"));
}

#[gpui_kit::test]
fn a_deleted_file_can_be_kept_or_deleted(cx: &mut TestAppContext) {
    for keep in [true, false] {
        let repo = TestRepo::new();
        repo.commit("dir/a", "1\n", "base");
        repo.git(&["switch", "-q", "-c", "feature"]);
        repo.commit("dir/a", "2\n", "edit");
        repo.git(&["switch", "-q", "main"]);
        repo.git(&["rm", "-q", "dir/a"]);
        repo.git(&["commit", "-qm", "delete"]);
        assert!(!repo.try_git(&["merge", "feature"]));
        let ui = Ui::open(cx, &repo);
        assert_eq!(ui.label(cx, "file:dir/a"), "dir/a, Pick a side");
        assert_eq!(
            ui.label(cx, "about-file"),
            "main deleted this file and feature changed it."
        );
        ui.click(cx, if keep { "keep-file" } else { "delete-file" });
        assert_eq!(repo.path().join("dir/a").exists(), keep);
        ui.click(cx, "continue");
        assert!(!ui.shows(cx, "resolver"), "{keep}");
    }
}

#[gpui_kit::test]
fn abort_asks_first(cx: &mut TestAppContext) {
    let repo = merging(&["a"]);
    let ui = Ui::open(cx, &repo);
    assert_eq!(ui.label(cx, "abort"), "Abort merge");
    ui.click(cx, "use-ours:0");
    ui.click(cx, "abort");
    assert!(ui.shows(cx, "dialog"));
    ui.click(cx, "cancel");
    assert!(ui.shows(cx, "resolver"));
    ui.click(cx, "abort");
    ui.click(cx, "submit");
    assert!(!ui.shows(cx, "resolver"));
    assert_eq!(repo.read("a"), sides("ours"));
}

#[gpui_kit::test]
fn an_empty_step_can_be_skipped(cx: &mut TestAppContext) {
    let repo = diverged(&["a"]);
    assert!(!repo.try_git(&["cherry-pick", "feature"]));
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "use-ours:0");
    assert!(!ui.shows(cx, "skip"));
    ui.click(cx, "use-ours:1");
    ui.click(cx, "mark-resolved");
    ui.click(cx, "continue");
    assert!(ui.label(cx, "error").contains("empty"));
    ui.click(cx, "skip");
    assert!(!ui.shows(cx, "resolver"));
    assert!(!ui.shows(cx, "error"));
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]), "main changes a");
}

#[gpui_kit::test]
fn opening_another_repository_asks_about_unsaved_edits(cx: &mut TestAppContext) {
    let repo = merging(&["a"]);
    let other = TestRepo::new();
    other.commit("x", "1", "elsewhere");
    let ui = Ui::open(cx, &other);
    ui.open_path(cx, repo.path());
    ui.click(cx, "use-ours:0");
    let name = other
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let label = ui.with(cx, |_, _| other.path().display().to_string());
    assert!(label.ends_with(&name));
    ui.click(cx, "repository");
    ui.click_label(cx, &label);
    assert!(ui.shows(cx, "dialog"));
    ui.click(cx, "cancel");
    assert!(ui.shows(cx, "resolver"));
    ui.click(cx, "repository");
    ui.click_label(cx, &label);
    ui.click(cx, "submit");
    assert!(!ui.shows(cx, "resolver"));
    assert!(ui.shows(cx, "branch:main"));
}

#[gpui_kit::test]
fn closing_the_window_asks_about_unsaved_edits(cx: &mut TestAppContext) {
    let repo = merging(&["a"]);
    let ui = Ui::open(cx, &repo);
    let window = gpui_kit::VisualTestContext::from_window(ui.handle.into(), cx);
    let mut window = window;
    assert!(window.simulate_close());
    ui.click(cx, "use-ours:0");
    let mut window = gpui_kit::VisualTestContext::from_window(ui.handle.into(), cx);
    assert!(!window.simulate_close());
    ui.settle(cx);
    assert!(ui.shows(cx, "dialog"));
}

#[gpui_kit::test]
fn windows_line_endings_survive(cx: &mut TestAppContext) {
    let repo = TestRepo::new();
    let text = |who: &str| sides(who).replace('\n', "\r\n");
    repo.git(&["config", "core.autocrlf", "false"]);
    repo.commit("a", text("base"), "base");
    repo.git(&["switch", "-q", "-c", "feature"]);
    repo.commit("a", text("theirs"), "theirs");
    repo.git(&["switch", "-q", "main"]);
    repo.commit("a", text("ours"), "ours");
    assert!(!repo.try_git(&["merge", "feature"]));
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "use-theirs:0");
    ui.click(cx, "use-theirs:1");
    ui.click(cx, "mark-resolved");
    assert_eq!(repo.read("a"), text("theirs"));
}

#[gpui_kit::test]
fn j_and_k_move_between_conflicts(cx: &mut TestAppContext) {
    let repo = merging(&["a"]);
    let ui = Ui::open(cx, &repo);
    for (key, at) in [("j", 1), ("j", 1), ("k", 0), ("k", 0)] {
        ui.press(cx, key);
        for block in 0..2 {
            let id = format!("conflict:{block}");
            assert_eq!(ui.selected(cx, &id), Some(block == at), "{key}");
        }
    }
    type_at_end(&ui, cx, "jk");
    assert!(result(&ui, cx).ends_with("jk"));
}

#[gpui_kit::test]
fn abort_asks_about_fixes_from_before_a_restart(cx: &mut TestAppContext) {
    let repo = merging(&["a", "b"]);
    repo.write("a", "fixed\n");
    repo.git(&["add", "a"]);
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "abort");
    assert!(ui.shows(cx, "dialog"));
    assert_eq!(repo.read("a"), "fixed\n");
}

#[gpui_kit::test]
fn abort_asks_about_commits_already_picked(cx: &mut TestAppContext) {
    let repo = diverged(&["a", "b"]);
    assert!(!repo.try_git(&["cherry-pick", "feature~1", "feature"]));
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "use-theirs:0");
    ui.click(cx, "use-theirs:1");
    ui.click(cx, "mark-resolved");
    ui.click(cx, "continue");
    assert!(ui.shows(cx, "file:b"));
    ui.click(cx, "abort");
    assert!(ui.shows(cx, "dialog"));
    let subject = repo.git(&["log", "-1", "--format=%s"]);
    assert_eq!(subject, "feature changes a");
}

#[gpui_kit::test]
fn edits_survive_a_branch_moving_elsewhere(cx: &mut TestAppContext) {
    let repo = merging(&["a"]);
    let ui = Ui::open(cx, &repo);
    type_at_end(&ui, cx, "typed");
    repo.git(&["branch", "-m", "feature", "renamed"]);
    ui.press(cx, "ctrl-r");
    assert_eq!(ui.label(cx, "resolver"), "Merging renamed into main");
    assert!(result(&ui, cx).ends_with("typed"));
}

#[gpui_kit::test]
fn edits_survive_a_side_taken_in_a_terminal(cx: &mut TestAppContext) {
    let repo = merging(&["a"]);
    let ui = Ui::open(cx, &repo);
    type_at_end(&ui, cx, "typed");
    repo.git(&["checkout", "--ours", "a"]);
    ui.press(cx, "ctrl-r");
    assert!(ui.shows(cx, "changed-on-disk"));
    assert!(result(&ui, cx).ends_with("typed"));
    ui.click(cx, "use-disk");
    assert!(ui.shows(cx, "keep-ours"));
}

#[gpui_kit::test]
fn edits_can_replace_a_side_taken_in_a_terminal(cx: &mut TestAppContext) {
    let repo = merging(&["a"]);
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "use-ours:0");
    ui.click(cx, "use-theirs:1");
    repo.git(&["checkout", "--ours", "a"]);
    ui.press(cx, "ctrl-r");
    ui.click(cx, "keep-mine");
    ui.click(cx, "mark-resolved");
    assert_eq!(repo.read("a"), format!("top ours\n{SAME}end theirs\n"));
    assert_eq!(ui.label(cx, "file:a"), "a, Resolved");
}

#[gpui_kit::test]
fn keeping_a_side_asks_if_the_file_was_changed_elsewhere(cx: &mut TestAppContext) {
    let repo = TestRepo::new();
    repo.commit("a", b"caf\xe9\n", "base");
    repo.git(&["switch", "-q", "-c", "feature"]);
    repo.commit("a", b"caf\xe9 theirs\n", "theirs");
    repo.git(&["switch", "-q", "main"]);
    repo.commit("a", b"caf\xe9 ours\n", "ours");
    assert!(!repo.try_git(&["merge", "feature"]));
    let ui = Ui::open(cx, &repo);
    let by_hand = b"caf\xe9 ours and theirs\n";
    repo.write("a", by_hand);
    ui.press(cx, "ctrl-r");
    ui.click(cx, "keep-ours");
    assert!(ui.shows(cx, "dialog"));
    let disk = || std::fs::read(repo.path().join("a")).unwrap();
    assert_eq!(disk(), by_hand);
    ui.click(cx, "submit");
    assert_eq!(disk(), b"caf\xe9 ours\n");
}

#[gpui_kit::test]
fn a_heading_underlined_like_a_divider_stays_whole(cx: &mut TestAppContext) {
    let repo = TestRepo::new();
    let text = |middle: &str| format!("start\n{middle}end\n");
    let ours = text("License\n=======\nOur terms\n");
    let theirs = text("Their terms\n");
    repo.commit("a", text("Terms\n"), "base");
    repo.git(&["switch", "-q", "-c", "feature"]);
    repo.commit("a", &theirs, "theirs");
    repo.git(&["switch", "-q", "main"]);
    repo.commit("a", &ours, "ours");
    assert!(!repo.try_git(&["merge", "feature"]));
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "use-ours:0");
    assert_eq!(result(&ui, cx), ours);
    ui.click(cx, "use-theirs:0");
    assert_eq!(result(&ui, cx), theirs);
}

#[gpui_kit::test]
fn longer_conflict_marks_are_recognised(cx: &mut TestAppContext) {
    let repo = diverged(&["a"]);
    repo.write(".git/info/attributes", "a conflict-marker-size=10\n");
    assert!(!repo.try_git(&["merge", "feature"]));
    let ui = Ui::open(cx, &repo);
    assert_eq!(ui.label(cx, "file:a"), "a, 2 conflicts");
    assert_eq!(ui.label(cx, "ours:0"), "Ours main\ntop ours");
}

#[gpui_kit::test]
fn skipping_asks_when_uncommitted_changes_would_go(cx: &mut TestAppContext) {
    let repo = diverged(&["a", "b"]);
    assert!(!repo.try_git(&["rebase", "feature"]));
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "use-ours:0");
    ui.click(cx, "use-ours:1");
    ui.click(cx, "mark-resolved");
    repo.write("b", "mine\n");
    ui.press(cx, "ctrl-r");
    ui.click(cx, "skip");
    assert!(ui.shows(cx, "dialog"));
    assert_eq!(repo.read("b"), "mine\n");
    ui.click(cx, "submit");
    assert!(ui.shows(cx, "file:b"));
}

#[gpui_kit::test]
fn a_step_committed_by_hand_is_not_offered_for_skipping(cx: &mut TestAppContext) {
    let repo = diverged(&["a", "b"]);
    assert!(!repo.try_git(&["cherry-pick", "feature~1", "feature"]));
    repo.commit("a", "both\n", "by hand");
    let ui = Ui::open(cx, &repo);
    assert!(ui.shows(cx, "continue"));
    assert!(!ui.shows(cx, "skip"));
}

#[gpui_kit::test]
fn only_conflicts_in_view_are_drawn(cx: &mut TestAppContext) {
    let lines = |who: &str| {
        let part = |n: usize| format!("{who} {n}\n{SAME}");
        (0..60).map(part).collect::<String>()
    };
    let repo = TestRepo::new();
    repo.commit("a", lines("base"), "base");
    repo.git(&["switch", "-q", "-c", "feature"]);
    repo.commit("a", lines("theirs"), "theirs");
    repo.git(&["switch", "-q", "main"]);
    repo.commit("a", lines("ours"), "ours");
    assert!(!repo.try_git(&["merge", "feature"]));
    let ui = Ui::open(cx, &repo);
    assert!(ui.shows(cx, "conflict:0"));
    assert!(!ui.shows(cx, "conflict:59"));
    for _ in 0..59 {
        ui.press(cx, "j");
    }
    assert!(ui.shows(cx, "conflict:59"));
    assert!(!ui.shows(cx, "conflict:0"));
}

#[gpui_kit::test]
fn conflicts_fill_the_width(cx: &mut TestAppContext) {
    let repo = merging(&["a"]);
    let ui = Ui::open(cx, &repo);
    ui.with(cx, |window, _| {
        use gpui_kit::test::TestWindowExt;
        let right = |id: &str| window.find(id.to_string()).bounds().right();
        assert_eq!(right("theirs:0"), right("resolver"));
    });
}
