#![allow(dead_code)]
use std::path::PathBuf;

use gitgui::app::AppState;
use gitgui::ui::window::MainWindow;
use gpui_kit::base::Root;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{App, AppContext, Entity, TestAppContext, Window, WindowHandle, px, size};
use tempfile::TempDir;

use crate::common::{self, TestRepo};

/// The app's window over a real repository, with its own settings file.
pub struct Ui {
    pub handle: WindowHandle<Root>,
    pub state: Entity<AppState>,
    pub config: TempDir,
}

impl Ui {
    pub fn empty(cx: &mut TestAppContext) -> Ui {
        Ui::with_state(cx, TempDir::new().unwrap(), AppState::new)
    }

    pub fn with_state(
        cx: &mut TestAppContext,
        config: TempDir,
        state: impl FnOnce(PathBuf) -> AppState,
    ) -> Ui {
        common::isolate();
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let file = config.path().join("settings.json");
        let state = cx.update(|cx| cx.new(|_| state(file)));
        let shown = state.clone();
        let handle = cx.open_window(size(px(1440.), px(860.)), |window, cx| {
            let view = cx.new(|cx| MainWindow::new(shown, window, cx));
            Root::new(view, window, cx)
        });
        Ui {
            handle,
            state,
            config,
        }
    }

    pub fn open(cx: &mut TestAppContext, repo: &TestRepo) -> Ui {
        let ui = Ui::empty(cx);
        ui.open_path(cx, repo.path());
        ui
    }

    pub fn open_path(&self, cx: &mut TestAppContext, path: PathBuf) {
        self.state.update(cx, |state, cx| state.open(path, cx));
        self.settle(cx);
    }

    /// Lets background work finish and draws the result. Doesn't wait for
    /// typed commands.
    pub fn settle(&self, cx: &mut TestAppContext) {
        cx.run_until_parked();
        for _ in 0..5000 {
            let changing = self.state.read_with(cx, |state, _| {
                state.busy.is_some() && !state.command_running()
            });
            if !changing {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
            cx.run_until_parked();
        }
        self.with(cx, |_, _| ());
    }

    /// Waits for something that takes real time, such as a server's answer.
    pub fn wait_for(
        &self,
        cx: &mut TestAppContext,
        what: &str,
        mut ready: impl FnMut(&Ui, &mut TestAppContext) -> bool,
    ) {
        for _ in 0..1000 {
            self.settle(cx);
            if ready(self, cx) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("waited too long until {what}");
    }

    pub fn with<R>(
        &self,
        cx: &mut TestAppContext,
        act: impl FnOnce(&mut Window, &mut App) -> R,
    ) -> R {
        cx.update_window(self.handle.into(), |_, window, cx| {
            window.render_frame(cx);
            act(window, cx)
        })
        .unwrap()
    }

    pub fn click(&self, cx: &mut TestAppContext, id: &str) {
        let id = id.to_string();
        self.with(cx, |window, cx| window.click(id, cx));
        self.settle(cx);
    }

    pub fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.with(cx, |window, cx| window.press(key, cx));
        self.settle(cx);
    }

    pub fn type_text(&self, cx: &mut TestAppContext, text: &str) {
        self.with(cx, |window, cx| window.input(text, cx));
        self.settle(cx);
    }

    pub fn shows(&self, cx: &mut TestAppContext, id: &str) -> bool {
        let id = id.to_string();
        self.with(cx, |window, _| window.try_find(id).is_some())
    }

    /// The accessible label of an element, which here always holds its text.
    pub fn label(&self, cx: &mut TestAppContext, id: &str) -> String {
        let id = id.to_string();
        self.with(cx, |window, _| {
            window.find(id).label().unwrap_or_default().to_string()
        })
    }

    /// Clicks something by its label, such as a menu item.
    pub fn click_label(&self, cx: &mut TestAppContext, label: &str) {
        self.with(cx, |window, cx| {
            let at = window.find_by_label(label).bounds().center();
            window.click_at("main", at, cx);
        });
        self.settle(cx);
    }

    pub fn right_click(&self, cx: &mut TestAppContext, id: &str) {
        let id = id.to_string();
        self.with(cx, |window, cx| window.right_click(id, cx));
        self.settle(cx);
    }

    pub fn disabled(&self, cx: &mut TestAppContext, id: &str) -> bool {
        let id = id.to_string();
        self.with(cx, |window, _| window.find(id).disabled() == Some(true))
    }

    pub fn selected(&self, cx: &mut TestAppContext, id: &str) -> Option<bool> {
        let id = id.to_string();
        self.with(cx, |window, _| window.find(id).selected())
    }
}
