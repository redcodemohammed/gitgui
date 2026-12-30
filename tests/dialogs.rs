mod common;
#[path = "support/ui.rs"]
mod ui;
use common::TestRepo;
use gitgui::app::Selection;
use gpui_kit::TestAppContext;
use ui::Ui;

fn branches(repo: &TestRepo) -> String {
    repo.git(&["branch", "--format=%(refname:short)"])
}

/// `main` with one commit, and `other` with one more.
fn two_branches() -> TestRepo {
    let repo = TestRepo::new();
    repo.commit("a", "1", "one");
    repo.git(&["switch", "-qc", "other"]);
    repo.commit("b", "1", "only here");
    repo.git(&["switch", "-q", "main"]);
    repo
}

#[gpui_kit::test]
fn creates_a_branch_from_the_dialog(cx: &mut TestAppContext) {
    let repo = two_branches();
    let ui = Ui::open(cx, &repo);
    ui.press(cx, "n");
    ui.type_text(cx, "topic/one");
    ui.press(cx, "enter");
    assert!(!ui.shows(cx, "dialog"));
    assert_eq!(repo.git(&["branch", "--show-current"]), "topic/one");
    assert_eq!(ui.selected(cx, "branch:topic/one"), Some(true));
    assert_eq!(
        repo.git(&["rev-parse", "topic/one"]),
        repo.git(&["rev-parse", "main"])
    );
}

#[gpui_kit::test]
fn a_branch_can_start_elsewhere_and_not_be_switched_to(cx: &mut TestAppContext) {
    let repo = two_branches();
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "branch:other");
    ui.press(cx, "n");
    ui.type_text(cx, "third");
    ui.click(cx, "switch-now");
    ui.click(cx, "submit");
    assert_eq!(repo.git(&["branch", "--show-current"]), "main");
    assert_eq!(
        repo.git(&["rev-parse", "third"]),
        repo.git(&["rev-parse", "other"])
    );
}

#[gpui_kit::test]
fn an_invalid_name_disables_create(cx: &mut TestAppContext) {
    let repo = two_branches();
    let ui = Ui::open(cx, &repo);
    ui.press(cx, "n");
    assert!(ui.disabled(cx, "submit"));
    assert!(!ui.shows(cx, "name-problem"), "nothing typed yet");
    ui.type_text(cx, "not ok");
    assert!(ui.disabled(cx, "submit"));
    assert_eq!(ui.label(cx, "name-problem"), "Git doesn't allow this name.");
    ui.press(cx, "enter");
    assert!(ui.shows(cx, "dialog"));
    ui.press(cx, "ctrl-a");
    ui.type_text(cx, "other");
    assert_eq!(
        ui.label(cx, "name-problem"),
        "A branch with this name already exists."
    );
    ui.press(cx, "ctrl-a");
    ui.type_text(cx, "fine");
    assert!(!ui.disabled(cx, "submit"));
    ui.press(cx, "escape");
    assert!(!ui.shows(cx, "dialog"));
    assert_eq!(branches(&repo), "main\nother");
}

#[gpui_kit::test]
fn deleting_a_merged_branch_does_not_ask(cx: &mut TestAppContext) {
    let repo = two_branches();
    repo.git(&["branch", "done"]);
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "branch:done");
    ui.press(cx, "delete");
    assert!(!ui.shows(cx, "dialog"));
    assert_eq!(branches(&repo), "main\nother");
}

#[gpui_kit::test]
fn deleting_unique_commits_lists_them_first(cx: &mut TestAppContext) {
    let repo = two_branches();
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "branch:other");
    ui.press(cx, "delete");
    let text = ui.label(cx, "dialog-text");
    assert!(text.contains("1 commit that exists nowhere else"), "{text}");
    assert!(ui.label(cx, "dialog-list").contains("only here"));
    assert_eq!(ui.label(cx, "dialog-command"), "git branch -D other");
    ui.click(cx, "cancel");
    assert!(!ui.shows(cx, "dialog"));
    assert_eq!(branches(&repo), "main\nother");
    ui.press(cx, "delete");
    ui.click(cx, "submit");
    assert_eq!(branches(&repo), "main");
}

#[gpui_kit::test]
fn deleting_a_tag_or_remote_branch_always_asks(cx: &mut TestAppContext) {
    let (repo, _bare) = TestRepo::with_remote();
    repo.git(&["tag", "v1"]);
    repo.git(&["push", "-q", "origin", "v1", "main:extra"]);
    repo.git(&["fetch", "-q"]);
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "remote:origin/extra");
    ui.press(cx, "delete");
    assert!(ui.shows(cx, "dialog"));
    let remote = |name: &str| repo.git(&["ls-remote", "origin", name]);
    assert!(!remote("refs/heads/extra").is_empty());
    ui.click(cx, "submit");
    assert!(remote("refs/heads/extra").is_empty());

    ui.click(cx, "tag:v1");
    ui.press(cx, "delete");
    assert!(ui.shows(cx, "dialog"));
    assert_eq!(repo.git(&["tag"]), "v1");
    ui.click(cx, "submit");
    assert_eq!(repo.git(&["tag"]), "");
    assert!(!remote("refs/tags/v1").is_empty(), "the remote tag stays");
}

#[gpui_kit::test]
fn the_current_branch_cannot_be_deleted_or_merged_into_itself(cx: &mut TestAppContext) {
    let repo = two_branches();
    let ui = Ui::open(cx, &repo);
    assert!(ui.disabled(cx, "do:delete"));
    ui.press(cx, "delete");
    assert!(!ui.shows(cx, "dialog"));
    assert_eq!(branches(&repo), "main\nother");
    // From the current branch, M asks which other branch to bring in.
    ui.press(cx, "m");
    assert_eq!(ui.label(cx, "dialog-command"), "git merge other");
}

#[gpui_kit::test]
fn merges_a_branch_into_the_current_one(cx: &mut TestAppContext) {
    let repo = two_branches();
    repo.commit("a", "2", "two");
    let ui = Ui::open(cx, &repo);
    ui.right_click(cx, "branch:other");
    ui.click_label(cx, "Merge into current…");
    assert_eq!(
        ui.label(cx, "dialog-text"),
        "Brings in 1 commit from other."
    );
    ui.click(cx, "submit");
    assert_eq!(
        repo.git(&["log", "-1", "--format=%s"]),
        "Merge branch 'other'"
    );
}

#[gpui_kit::test]
fn rebases_the_current_branch(cx: &mut TestAppContext) {
    let repo = two_branches();
    repo.commit("a", "2", "two");
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "branch:other");
    ui.press(cx, "enter");
    assert_eq!(repo.git(&["branch", "--show-current"]), "other");
    ui.click(cx, "branch:main");
    ui.press(cx, "r");
    assert_eq!(ui.label(cx, "dialog-command"), "git rebase main");
    ui.click(cx, "submit");
    assert_eq!(repo.git(&["rev-list", "--count", "main..other"]), "1");
    assert_eq!(repo.git(&["rev-list", "--count", "other..main"]), "0");
}

#[gpui_kit::test]
fn renames_a_branch(cx: &mut TestAppContext) {
    let repo = two_branches();
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "branch:other");
    ui.press(cx, "f2");
    assert!(ui.disabled(cx, "submit"), "the name has not changed");
    ui.press(cx, "ctrl-a");
    ui.type_text(cx, "better");
    ui.press(cx, "enter");
    assert_eq!(branches(&repo), "better\nmain");
    assert_eq!(ui.selected(cx, "branch:better"), Some(true));
}

#[gpui_kit::test]
fn sets_an_upstream(cx: &mut TestAppContext) {
    let (repo, _bare) = TestRepo::with_remote();
    repo.git(&["branch", "side"]);
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "branch:side");
    ui.press(cx, "u");
    ui.click(cx, "submit");
    let upstream = repo.git(&[
        "for-each-ref",
        "--format=%(upstream:short)",
        "refs/heads/side",
    ]);
    assert_eq!(upstream, "origin/main");
}

#[gpui_kit::test]
fn creates_and_pushes_an_annotated_tag(cx: &mut TestAppContext) {
    let (repo, _bare) = TestRepo::with_remote();
    let head = repo.git(&["rev-parse", "HEAD"]);
    let ui = Ui::open(cx, &repo);
    ui.click(cx, &format!("commit:{head}"));
    ui.click(cx, "tag-here");
    ui.type_text(cx, "v1");
    ui.click(cx, "message");
    ui.type_text(cx, "First release");
    ui.click(cx, "push-tag");
    ui.click(cx, "submit");
    assert_eq!(repo.git(&["cat-file", "-t", "v1"]), "tag");
    assert!(
        !repo
            .git(&["ls-remote", "origin", "refs/tags/v1"])
            .is_empty()
    );
    ui.state.read_with(cx, |state, _| {
        assert_eq!(state.selection, Some(Selection::Tag("v1".into())));
    });
}

#[gpui_kit::test]
fn push_becomes_publish_without_an_upstream(cx: &mut TestAppContext) {
    let (repo, _bare) = TestRepo::with_remote();
    repo.commit("a", "2", "two");
    let ui = Ui::open(cx, &repo);
    assert_eq!(ui.label(cx, "push"), "Push 1");
    ui.click(cx, "push");
    assert_eq!(ui.label(cx, "push"), "Push");
    assert_eq!(repo.git(&["rev-list", "--count", "origin/main..main"]), "0");
    repo.git(&["switch", "-qc", "new"]);
    ui.press(cx, "ctrl-r");
    assert_eq!(ui.label(cx, "push"), "Publish");
    assert!(ui.disabled(cx, "pull"));
    ui.click(cx, "push");
    assert_eq!(
        repo.git(&["rev-parse", "--abbrev-ref", "@{u}"]),
        "origin/new"
    );
}

#[gpui_kit::test]
fn publishing_needs_a_remote(cx: &mut TestAppContext) {
    let repo = two_branches();
    let ui = Ui::open(cx, &repo);
    assert_eq!(ui.label(cx, "push"), "Publish");
    for button in ["push", "pull", "fetch"] {
        assert!(ui.disabled(cx, button), "{button}");
    }
}

#[gpui_kit::test]
fn a_refused_switch_shows_gits_message(cx: &mut TestAppContext) {
    let repo = two_branches();
    repo.write("b", "in the way");
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "branch:other");
    ui.press(cx, "enter");
    let message = ui.label(cx, "error");
    assert!(message.contains("would be overwritten"), "{message}");
    assert_eq!(repo.read("b"), "in the way");
    assert_eq!(repo.git(&["stash", "list"]), "");
    ui.click(cx, "dismiss");
    assert!(!ui.shows(cx, "error"));
}

#[gpui_kit::test]
fn a_remote_branch_is_switched_to_as_a_local_one(cx: &mut TestAppContext) {
    let (repo, _bare) = TestRepo::with_remote();
    repo.git(&["push", "-q", "origin", "main:extra"]);
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "remote:origin/extra");
    ui.press(cx, "enter");
    assert_eq!(repo.git(&["branch", "--show-current"]), "extra");
    assert_eq!(ui.selected(cx, "branch:extra"), Some(true));
    repo.git(&["switch", "-q", "main"]);
    ui.press(cx, "ctrl-r");
    ui.click(cx, "remote:origin/extra");
    ui.press(cx, "enter");
    assert_eq!(repo.git(&["branch", "--show-current"]), "extra");
}

#[gpui_kit::test]
fn letters_typed_in_the_filter_do_not_run_shortcuts(cx: &mut TestAppContext) {
    let repo = two_branches();
    let ui = Ui::open(cx, &repo);
    ui.press(cx, "/");
    for key in ["n", "m", "r", "u", "enter", "delete"] {
        ui.press(cx, key);
        assert!(!ui.shows(cx, "dialog"), "{key}");
    }
    assert_eq!(branches(&repo), "main\nother");
}

#[gpui_kit::test]
fn buttons_are_disabled_while_busy(cx: &mut TestAppContext) {
    let (repo, _bare) = TestRepo::with_remote();
    let ui = Ui::open(cx, &repo);
    ui.state.update(cx, |state, cx| {
        state.act("Fetching…", gitgui::git::actions::fetch, cx)
    });
    ui.with(cx, |window, _| {
        use gpui_kit::test::TestWindowExt;
        for button in [
            "refresh",
            "fetch",
            "pull",
            "push",
            "do:rename",
            "branch-here",
        ] {
            assert_eq!(window.find(button).disabled(), Some(true), "{button}");
        }
        assert_eq!(window.find("busy").label(), Some("Fetching…"));
    });
    ui.settle(cx);
    assert!(!ui.disabled(cx, "fetch"));
    assert!(!ui.shows(cx, "busy"));
}

#[gpui_kit::test]
fn a_new_repository_offers_only_what_works(cx: &mut TestAppContext) {
    let repo = TestRepo::new();
    let ui = Ui::open(cx, &repo);
    for key in ["n", "m", "r", "f2", "u", "delete", "enter"] {
        ui.press(cx, key);
        assert!(!ui.shows(cx, "dialog"), "{key}");
        assert!(!ui.shows(cx, "error"), "{key}");
    }
    assert!(ui.disabled(cx, "push"));
}

#[gpui_kit::test]
fn a_branch_that_grew_while_asking_is_asked_about_again(cx: &mut TestAppContext) {
    let repo = two_branches();
    let ui = Ui::open(cx, &repo);
    ui.click(cx, "branch:other");
    ui.press(cx, "delete");
    repo.git(&["switch", "-q", "other"]);
    repo.commit("c", "1", "came later");
    repo.git(&["switch", "-q", "main"]);
    ui.click(cx, "submit");
    assert_eq!(branches(&repo), "main\nother");
    assert!(ui.label(cx, "dialog-list").contains("came later"));
    ui.click(cx, "submit");
    assert_eq!(branches(&repo), "main");
}

#[gpui_kit::test]
fn a_remote_branch_with_newer_commits_is_not_deleted(cx: &mut TestAppContext) {
    let (repo, bare) = TestRepo::with_remote();
    repo.git(&["push", "-q", "origin", "main:extra"]);
    repo.git(&["fetch", "-q"]);
    let ui = Ui::open(cx, &repo);
    let colleague = TestRepo::clone_of(bare.path());
    colleague.commit("new", "1", "just pushed");
    colleague.git(&["push", "-q", "origin", "HEAD:extra"]);
    ui.click(cx, "remote:origin/extra");
    ui.press(cx, "delete");
    ui.click(cx, "submit");
    let error = ui.label(cx, "error");
    assert!(error.contains("changed on origin"), "{error}");
    let there = repo.git(&["ls-remote", "origin", "refs/heads/extra"]);
    assert!(there.starts_with(&colleague.git(&["rev-parse", "HEAD"])));
}

#[gpui_kit::test]
fn a_tag_that_moved_while_asking_is_not_deleted(cx: &mut TestAppContext) {
    let (repo, _bare) = TestRepo::with_remote();
    repo.git(&["tag", "-a", "-m", "one", "v1"]);
    repo.git(&["push", "-q", "origin", "v1"]);
    let ui = Ui::open(cx, &repo);
    let remote = || repo.git(&["ls-remote", "origin", "refs/tags/v1"]);
    for (button, name) in [("do:delete", "here"), ("do:delete-remote", "origin")] {
        ui.press(cx, "ctrl-r");
        ui.click(cx, "tag:v1");
        ui.click(cx, button);
        repo.git(&["tag", "-f", "-a", "-m", name, "v1"]);
        if name == "origin" {
            repo.git(&["push", "-q", "-f", "origin", "v1"]);
        }
        ui.click(cx, "submit");
        assert!(ui.label(cx, "error").contains("changed"), "{name}");
        assert_eq!(repo.git(&["tag"]), "v1");
        assert!(!remote().is_empty());
    }
    ui.press(cx, "ctrl-r");
    ui.click(cx, "do:delete-remote");
    ui.click(cx, "submit");
    assert!(remote().is_empty());
    ui.click(cx, "do:delete");
    ui.click(cx, "submit");
    assert_eq!(repo.git(&["tag"]), "");
}

#[gpui_kit::test]
fn leaving_commits_on_no_branch_asks_first(cx: &mut TestAppContext) {
    let (repo, _bare) = TestRepo::with_remote();
    repo.git(&["push", "-q", "origin", "main:extra"]);
    repo.git(&["fetch", "-q"]);
    repo.git(&["switch", "-q", "--detach"]);
    let lost = repo.commit("b", "1", "on no branch");
    let head = || repo.git(&["rev-parse", "HEAD"]);
    let ui = Ui::open(cx, &repo);
    for row in ["branch:main", "remote:origin/extra"] {
        ui.click(cx, row);
        ui.press(cx, "enter");
        assert!(ui.label(cx, "dialog-list").contains("on no branch"));
        ui.click(cx, "cancel");
        assert_eq!(head(), lost, "{row}");
    }
    // A new branch somewhere else leaves them too, one right here doesn't.
    ui.click(cx, "branch:main");
    ui.press(cx, "n");
    ui.type_text(cx, "elsewhere");
    ui.press(cx, "enter");
    assert!(ui.label(cx, "dialog-list").contains("on no branch"));
    assert_eq!(head(), lost);
    ui.click(cx, "submit");
    assert_eq!(repo.git(&["branch", "--show-current"]), "elsewhere");
    assert_eq!(ui.selected(cx, "branch:elsewhere"), Some(true));

    repo.git(&["switch", "-q", "--detach", &lost]);
    ui.press(cx, "ctrl-r");
    ui.click(cx, &format!("commit:{lost}"));
    ui.press(cx, "n");
    ui.type_text(cx, "kept");
    ui.press(cx, "enter");
    assert!(!ui.shows(cx, "dialog"));
    assert_eq!(repo.git(&["branch", "--show-current"]), "kept");
    ui.click(cx, "branch:main");
    ui.press(cx, "enter");
    assert!(!ui.shows(cx, "dialog"));
    assert_eq!(repo.git(&["branch", "--show-current"]), "main");
}
