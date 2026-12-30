mod common;
#[path = "support/ui.rs"]
mod ui;
use std::time::{Duration, Instant};

use common::TestRepo;
use gpui_kit::TestAppContext;
use ui::Ui;

fn repo() -> TestRepo {
    let repo = TestRepo::new();
    repo.commit("a", "1", "one");
    repo
}

/// Types a command and presses Enter.
fn enter(ui: &Ui, cx: &mut TestAppContext, command: &str) {
    ui.click(cx, "command");
    ui.press(cx, "ctrl-a");
    ui.type_text(cx, command);
    ui.press(cx, "enter");
}

/// Commands run on their own thread, so real time has to pass.
fn wait_until(ui: &Ui, cx: &mut TestAppContext, done: impl Fn(&Ui, &mut TestAppContext) -> bool) {
    let start = Instant::now();
    while !done(ui, cx) {
        assert!(start.elapsed() < Duration::from_secs(10), "took too long");
        std::thread::sleep(Duration::from_millis(5));
        cx.executor().advance_clock(Duration::from_millis(100));
        ui.settle(cx);
    }
}

fn finish(ui: &Ui, cx: &mut TestAppContext) {
    wait_until(ui, cx, |ui, cx| {
        ui.state.read_with(cx, |state, _| state.busy.is_none())
    });
    ui.settle(cx);
}

fn output(ui: &Ui, cx: &mut TestAppContext) -> String {
    ui.state.read_with(cx, |state, _| state.transcript.text())
}

#[gpui_kit::test]
fn runs_and_shows_output_then_refreshes(cx: &mut TestAppContext) {
    let repo = repo();
    let ui = Ui::open(cx, &repo);
    enter(&ui, cx, "git branch from-box");
    finish(&ui, cx);
    assert!(ui.shows(cx, "branch:from-box"));
    enter(&ui, cx, "log --format='%s by %an' -1");
    finish(&ui, cx);
    let text = output(&ui, cx);
    assert!(text.contains("$ git branch from-box\n"), "{text}");
    assert!(text.contains("one by "), "{text}");
    let shown = ui.with(cx, |window, _| {
        use gpui_kit::test::TestQueryExt;
        window
            .find_by_label("Output of git commands")
            .value()
            .map(str::to_string)
    });
    assert_eq!(shown.as_deref(), Some(text.as_str()));
}

#[gpui_kit::test]
fn a_failure_shows_gits_message_and_the_code(cx: &mut TestAppContext) {
    let repo = repo();
    let ui = Ui::open(cx, &repo);
    enter(&ui, cx, "show nothing-here");
    finish(&ui, cx);
    let text = output(&ui, cx);
    assert!(text.contains("nothing-here"), "{text}");
    assert!(text.ends_with("Exited with code 128\n"), "{text}");
}

#[gpui_kit::test]
fn a_risky_command_asks_and_cancel_runs_nothing(cx: &mut TestAppContext) {
    let repo = repo();
    repo.write("a", "changed");
    let ui = Ui::open(cx, &repo);
    enter(&ui, cx, "reset --hard");
    assert_eq!(ui.label(cx, "dialog-command"), "git reset --hard");
    ui.click(cx, "cancel");
    finish(&ui, cx);
    assert_eq!(repo.read("a"), "changed");
    assert_eq!(output(&ui, cx), "");
    enter(&ui, cx, "reset --hard");
    ui.click(cx, "submit");
    finish(&ui, cx);
    assert_eq!(repo.read("a"), "1");
}

#[gpui_kit::test]
fn shell_syntax_is_explained(cx: &mut TestAppContext) {
    let repo = repo();
    let ui = Ui::open(cx, &repo);
    enter(&ui, cx, "log | head");
    assert_eq!(
        ui.label(cx, "command-problem"),
        "Only git commands work here. Pipes and other shell features aren't supported."
    );
    assert_eq!(output(&ui, cx), "");
    ui.type_text(cx, "x");
    assert!(!ui.shows(cx, "command-problem"));
}

#[gpui_kit::test]
fn stop_ends_a_running_command(cx: &mut TestAppContext) {
    let repo = repo();
    repo.git(&["config", "alias.nap", "!echo resting; sleep 60"]);
    let ui = Ui::open(cx, &repo);
    ui.state
        .update(cx, |state, cx| state.run_command(vec!["nap".into()], cx));
    // Its output shows while it runs, and the window still works.
    wait_until(&ui, cx, |ui, cx| output(ui, cx).contains("resting"));
    assert!(ui.disabled(cx, "refresh"));
    ui.click(cx, "stop");
    finish(&ui, cx);
    assert!(output(&ui, cx).ends_with("Stopped\n"));
    enter(&ui, cx, "branch after");
    finish(&ui, cx);
    assert!(ui.shows(cx, "branch:after"));
}

#[gpui_kit::test]
fn up_arrow_recalls_the_previous_command(cx: &mut TestAppContext) {
    let repo = repo();
    let ui = Ui::open(cx, &repo);
    enter(&ui, cx, "status");
    finish(&ui, cx);
    enter(&ui, cx, "branch");
    finish(&ui, cx);
    let value = |cx: &mut TestAppContext| {
        ui.with(cx, |window, _| {
            use gpui_kit::test::TestWindowExt;
            window.find("command").value().unwrap_or("").to_string()
        })
    };
    assert_eq!(value(cx), "");
    ui.type_text(cx, "half");
    for (key, expected) in [
        ("up", "branch"),
        ("up", "status"),
        ("up", "status"),
        ("down", "branch"),
        ("down", ""),
    ] {
        ui.press(cx, key);
        assert_eq!(value(cx), expected, "{key}");
    }
}

#[gpui_kit::test]
fn a_second_command_waits_for_the_first(cx: &mut TestAppContext) {
    let repo = repo();
    let ui = Ui::open(cx, &repo);
    ui.state.update(cx, |state, cx| {
        state.run_command(vec!["branch".into(), "first".into()], cx);
        state.run_command(vec!["branch".into(), "second".into()], cx);
    });
    finish(&ui, cx);
    assert!(ui.shows(cx, "branch:first"));
    assert!(!ui.shows(cx, "branch:second"));
}

#[gpui_kit::test]
fn a_stalled_fetch_can_be_stopped(cx: &mut TestAppContext) {
    let (repo, _bare) = TestRepo::with_remote();
    repo.git(&["config", "remote.origin.uploadpack", "sleep 4; false"]);
    let ui = Ui::open(cx, &repo);
    ui.with(cx, |window, cx| {
        use gpui_kit::test::TestWindowExt;
        window.click("fetch", cx);
    });
    cx.run_until_parked();
    assert!(ui.shows(cx, "stop"));
    let start = Instant::now();
    ui.with(cx, |window, cx| {
        use gpui_kit::test::TestWindowExt;
        window.click("stop", cx);
    });
    ui.settle(cx);
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(ui.label(cx, "error"), "Stopped.");
    assert!(ui.shows(cx, "run"));
}
