mod common;
#[path = "support/ui.rs"]
mod ui;
use std::path::PathBuf;

use common::run;
use gitgui::app::Selection;
use gitgui::settings::Settings;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt;
use tempfile::TempDir;
use ui::Ui;

/// A repository in the folder `app`, on `main`, with a branch `side`.
struct Place {
    dir: TempDir,
}

impl Place {
    fn new() -> Place {
        common::isolate();
        let place = Place {
            dir: TempDir::new().unwrap(),
        };
        run(place.dir.path(), &["init", "-q", "-b", "main", "app"]);
        place.git(&["config", "user.name", "Ana Ruiz"]);
        place.git(&["config", "user.email", "ana@example.com"]);
        std::fs::write(place.at("app/a"), "1").unwrap();
        place.git(&["add", "a"]);
        place.git(&["commit", "-q", "-m", "one"]);
        place.git(&["branch", "side"]);
        place
    }

    /// With `side` checked out in `app-side`.
    fn with_side() -> Place {
        let place = Place::new();
        place.git(&["worktree", "add", "-q", "../app-side", "side"]);
        place
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(name)
    }

    fn git(&self, args: &[&str]) -> String {
        run(&self.at("app"), args)
    }

    fn row(&self, name: &str) -> String {
        format!("worktree:{}", self.at(name).display())
    }

    fn open(&self, cx: &mut TestAppContext) -> Ui {
        let ui = Ui::empty(cx);
        ui.open_path(cx, self.at("app"));
        ui
    }
}

fn root(ui: &Ui, cx: &mut TestAppContext) -> PathBuf {
    ui.state.read_with(cx, |state, _| {
        state.git.as_ref().unwrap().root().to_path_buf()
    })
}

fn folder(ui: &Ui, cx: &mut TestAppContext) -> String {
    ui.with(cx, |window, _| {
        window
            .find("folder")
            .value()
            .unwrap_or_default()
            .to_string()
    })
}

#[gpui_kit::test]
fn the_section_only_shows_with_more_than_one(cx: &mut TestAppContext) {
    let place = Place::new();
    let ui = place.open(cx);
    assert!(!ui.shows(cx, "new-worktree"));
    assert!(!ui.shows(cx, &place.row("app")));
    place.git(&["worktree", "add", "-q", "../app-side", "side"]);
    ui.press(cx, "ctrl-r");
    assert!(ui.shows(cx, "new-worktree"));
    assert_eq!(ui.label(cx, &place.row("app")), "app, main, open");
    assert_eq!(ui.label(cx, &place.row("app-side")), "app-side, side");
    assert!(ui.label(cx, "branch:side").contains("in app-side"));
    assert!(!ui.label(cx, "branch:main").contains("in app"));
}

#[gpui_kit::test]
fn the_filter_finds_worktrees_by_folder_and_branch(cx: &mut TestAppContext) {
    let place = Place::new();
    place.git(&["worktree", "add", "-q", "../elsewhere", "side"]);
    let ui = place.open(cx);
    ui.press(cx, "/");
    ui.type_text(cx, "SIDE");
    assert!(ui.shows(cx, &place.row("elsewhere")));
    assert!(!ui.shows(cx, &place.row("app")));
    ui.press(cx, "ctrl-a");
    ui.type_text(cx, "else");
    assert!(ui.shows(cx, &place.row("elsewhere")));
    assert!(!ui.shows(cx, "branch:side"));
}

#[gpui_kit::test]
fn a_branch_used_elsewhere_opens_its_worktree(cx: &mut TestAppContext) {
    let place = Place::with_side();
    let ui = place.open(cx);
    ui.click(cx, "branch:side");
    assert_eq!(ui.label(cx, "do:switch"), "Open worktree");
    assert!(ui.disabled(cx, "do:delete"));
    ui.press(cx, "enter");
    assert_eq!(root(&ui, cx), place.at("app-side"));
    assert_eq!(ui.label(cx, &place.row("app-side")), "app-side, side, open");
    assert_eq!(ui.selected(cx, "branch:side"), Some(true));
}

#[gpui_kit::test]
fn the_branch_menu_opens_worktrees_too(cx: &mut TestAppContext) {
    let place = Place::with_side();
    let ui = place.open(cx);
    ui.click(cx, "head");
    ui.click_label(cx, "side");
    assert_eq!(root(&ui, cx), place.at("app-side"));
    assert!(!ui.shows(cx, "error"));
}

#[gpui_kit::test]
fn recent_keeps_the_main_folder(cx: &mut TestAppContext) {
    let place = Place::with_side();
    let ui = place.open(cx);
    ui.click(cx, &place.row("app-side"));
    ui.press(cx, "enter");
    assert_eq!(root(&ui, cx), place.at("app-side"));
    let saved = Settings::load(&ui.config.path().join("settings.json"));
    assert_eq!(saved.recent, [place.at("app")]);
}

#[gpui_kit::test]
fn creates_a_worktree_for_a_branch_and_opens_it(cx: &mut TestAppContext) {
    let place = Place::new();
    place.git(&["branch", "feature/lanes"]);
    let ui = place.open(cx);
    ui.click(cx, "branch:feature/lanes");
    ui.press(cx, "w");
    let suggested = place.at("app-feature-lanes");
    assert_eq!(folder(&ui, cx), suggested.display().to_string());
    ui.click(cx, "submit");
    assert!(!ui.shows(cx, "dialog"));
    assert_eq!(root(&ui, cx), suggested);
    let on = run(&suggested, &["branch", "--show-current"]);
    assert_eq!(on, "feature/lanes");
}

#[gpui_kit::test]
fn creates_a_worktree_with_a_new_branch(cx: &mut TestAppContext) {
    let place = Place::new();
    let ui = place.open(cx);
    // `main` is checked out here, so it takes a new branch.
    ui.press(cx, "w");
    assert!(ui.disabled(cx, "submit"));
    ui.type_text(cx, "topic");
    let suggested = place.at("app-topic");
    assert_eq!(folder(&ui, cx), suggested.display().to_string());
    ui.click(cx, "open-now");
    ui.click(cx, "submit");
    assert_eq!(root(&ui, cx), place.at("app"));
    assert_eq!(ui.label(cx, &place.row("app-topic")), "app-topic, topic");
    let selection = ui.state.read_with(cx, |state, _| state.selection.clone());
    assert_eq!(selection, Some(Selection::Worktree(suggested)));
}

#[gpui_kit::test]
fn a_typed_folder_is_kept_and_checked(cx: &mut TestAppContext) {
    let place = Place::new();
    let ui = place.open(cx);
    ui.click(cx, "branch:side");
    ui.press(cx, "w");
    ui.click(cx, "folder");
    ui.press(cx, "ctrl-a");
    ui.type_text(cx, &place.at("app").display().to_string());
    assert!(ui.disabled(cx, "submit"));
    assert_eq!(
        ui.label(cx, "folder-problem"),
        "There is already something in this folder."
    );
    ui.press(cx, "ctrl-a");
    let mine = place.at("mine");
    ui.type_text(cx, &mine.display().to_string());
    // Another branch doesn't change what they typed.
    ui.click(cx, "new-branch-too");
    ui.click(cx, "name");
    ui.type_text(cx, "topic");
    assert_eq!(folder(&ui, cx), mine.display().to_string());
    ui.press(cx, "enter");
    assert_eq!(root(&ui, cx), mine);
}

#[gpui_kit::test]
fn removes_a_clean_worktree_after_asking(cx: &mut TestAppContext) {
    let place = Place::with_side();
    let ui = place.open(cx);
    ui.click(cx, &place.row("app-side"));
    ui.click(cx, "do:remove");
    assert!(place.at("app-side").exists());
    assert!(!ui.shows(cx, "dialog-list"));
    assert_eq!(ui.label(cx, "submit"), "Remove worktree");
    ui.click(cx, "submit");
    assert!(!place.at("app-side").exists());
    assert!(!ui.shows(cx, &place.row("app")));
    assert!(ui.shows(cx, "branch:side"));
}

#[gpui_kit::test]
fn lists_the_files_that_removing_loses(cx: &mut TestAppContext) {
    let place = Place::with_side();
    std::fs::write(place.at("app-side/a"), "changed").unwrap();
    std::fs::write(place.at("app-side/notes"), "new").unwrap();
    let ui = place.open(cx);
    ui.click(cx, &place.row("app-side"));
    ui.press(cx, "delete");
    assert_eq!(ui.label(cx, "dialog-list"), "a\nnotes");
    assert_eq!(ui.label(cx, "submit"), "Remove and lose changes");
    // Something new appears while they read.
    std::fs::write(place.at("app-side/late"), "new").unwrap();
    ui.click(cx, "submit");
    assert!(place.at("app-side").exists());
    assert_eq!(ui.label(cx, "dialog-list"), "a\nlate\nnotes");
    ui.click(cx, "submit");
    assert!(!place.at("app-side").exists());
}

#[gpui_kit::test]
fn commits_on_no_branch_are_listed_too(cx: &mut TestAppContext) {
    let place = Place::new();
    place.git(&["worktree", "add", "-q", "--detach", "../loose"]);
    let loose = place.at("loose");
    run(
        &loose,
        &["commit", "-q", "--allow-empty", "-m", "only here"],
    );
    let sha = run(&loose, &["rev-parse", "HEAD"]);
    let ui = place.open(cx);
    assert!(ui.shows(cx, &format!("commit:{sha}")));
    ui.click(cx, &place.row("loose"));
    ui.press(cx, "delete");
    assert!(ui.label(cx, "dialog-list").contains("only here"));
    assert_eq!(ui.label(cx, "submit"), "Remove and lose changes");
}

#[gpui_kit::test]
fn the_open_and_the_main_folder_cannot_be_removed(cx: &mut TestAppContext) {
    let place = Place::with_side();
    let ui = place.open(cx);
    ui.click(cx, &place.row("app"));
    assert!(!ui.shows(cx, "do:open"));
    assert!(!ui.shows(cx, "do:remove"));
    assert!(!ui.shows(cx, "do:lock"));
    ui.click(cx, &place.row("app-side"));
    ui.click(cx, "do:open");
    ui.click(cx, &place.row("app-side"));
    assert!(ui.disabled(cx, "do:remove"));
    assert!(ui.disabled(cx, "do:move"));
}

#[gpui_kit::test]
fn a_locked_worktree_is_kept(cx: &mut TestAppContext) {
    let place = Place::with_side();
    let ui = place.open(cx);
    ui.click(cx, &place.row("app-side"));
    ui.click(cx, "do:lock");
    assert_eq!(
        ui.label(cx, &place.row("app-side")),
        "app-side, side, locked"
    );
    assert!(ui.disabled(cx, "do:remove"));
    assert!(ui.disabled(cx, "do:move"));
    assert_eq!(ui.label(cx, "do:lock"), "Unlock");
    ui.click(cx, "do:lock");
    assert_eq!(ui.label(cx, &place.row("app-side")), "app-side, side");
}

#[gpui_kit::test]
fn moves_a_worktree(cx: &mut TestAppContext) {
    let place = Place::with_side();
    let ui = place.open(cx);
    ui.click(cx, &place.row("app-side"));
    ui.click(cx, "do:move");
    assert!(ui.disabled(cx, "submit"), "nothing changed yet");
    ui.press(cx, "ctrl-a");
    ui.type_text(cx, &place.at("moved").display().to_string());
    ui.press(cx, "enter");
    assert!(place.at("moved/a").exists());
    assert_eq!(ui.selected(cx, &place.row("moved")), Some(true));
}

#[gpui_kit::test]
fn clears_worktrees_whose_folder_is_gone(cx: &mut TestAppContext) {
    let place = Place::with_side();
    std::fs::remove_dir_all(place.at("app-side")).unwrap();
    let ui = place.open(cx);
    assert_eq!(
        ui.label(cx, &place.row("app-side")),
        "app-side, side, folder missing"
    );
    ui.click(cx, "branch:side");
    assert!(ui.disabled(cx, "do:switch"));
    ui.click(cx, &place.row("app-side"));
    assert!(ui.disabled(cx, "do:open"));
    assert!(!ui.shows(cx, "do:remove"));
    ui.click(cx, "do:clear");
    let gone = place.at("app-side").display().to_string();
    assert_eq!(ui.label(cx, "dialog-list"), gone);
    ui.click(cx, "submit");
    assert!(!ui.shows(cx, &place.row("app")));
    ui.click(cx, "branch:side");
    assert_eq!(ui.label(cx, "do:switch"), "Switch to branch");
}

/// Leaves `app` in a merge with a conflict in `a`, and one side chosen.
fn half_fixed(place: &Place, cx: &mut TestAppContext) -> Ui {
    std::fs::write(place.at("app-side/a"), "side\n").unwrap();
    run(&place.at("app-side"), &["commit", "-qam", "side"]);
    std::fs::write(place.at("app/a"), "main\n").unwrap();
    place.git(&["commit", "-qam", "main"]);
    let ui = place.open(cx);
    ui.click(cx, "branch:side");
    ui.press(cx, "m");
    ui.click(cx, "submit");
    ui.click(cx, "use-ours:0");
    ui
}

#[gpui_kit::test]
fn opening_a_worktree_asks_about_unsaved_fixes(cx: &mut TestAppContext) {
    let place = Place::with_side();
    let ui = half_fixed(&place, cx);
    ui.state.update(cx, |_, cx| {
        cx.emit(gitgui::app::Question::OpenWorktree(place.at("app-side")));
    });
    ui.settle(cx);
    assert_eq!(root(&ui, cx), place.at("app"));
    ui.click(cx, "submit");
    assert_eq!(root(&ui, cx), place.at("app-side"));
}
