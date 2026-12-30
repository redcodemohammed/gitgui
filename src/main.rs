use std::path::{Path, PathBuf};

use gitgui::app::AppState;
use gitgui::git::Git;
use gitgui::settings::default_file;
use gitgui::ui::{theme, window::MainWindow};
use gpui_kit::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};

fn main() {
    let settings = default_file();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            if let Err(error) = theme::load_fonts(cx) {
                eprintln!("Couldn't load the fonts: {error}");
            }
            let state = cx.new(|_| AppState::new(settings));
            let recent = state.read(cx).settings.recent.first().cloned();
            if let Some(path) = start_with(std::env::args_os().nth(1).map(PathBuf::from), recent) {
                state.update(cx, |state, cx| state.open(path, cx));
            }
            let bounds = Bounds::centered(None, size(px(1440.), px(860.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(960.), px(480.))),
                app_id: Some("gitgui".into()),
                ..Default::default()
            };
            let window = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| MainWindow::new(state, window, cx))
            });
            cx.spawn(async move |_| {
                if let Err(error) = window.await {
                    eprintln!("Couldn't open the window: {error}");
                    std::process::exit(1);
                }
            })
            .detach();
        });
}

/// The folder named on the command line, else this one if it is a
/// repository, else the last one used.
fn start_with(argument: Option<PathBuf>, recent: Option<PathBuf>) -> Option<PathBuf> {
    argument
        .or_else(|| Some(Git::open(Path::new(".")).ok()?.root().to_path_buf()))
        .or(recent)
}
