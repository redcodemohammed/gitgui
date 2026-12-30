use gitgui::settings::Settings;
use std::path::{Path, PathBuf};

#[test]
fn round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("new/folder/settings.json");
    let mut settings = Settings::load(&file);
    assert_eq!(settings, Settings::default());
    settings.opened(Path::new("/a"));
    settings.gitea = Some("https://git.example.com".into());
    settings.save(&file).unwrap();
    assert_eq!(Settings::load(&file), settings);
    settings.gitea = None;
    settings.save(&file).unwrap();
    assert_eq!(Settings::load(&file).gitea, None);
    // Nothing else is left behind.
    let left = std::fs::read_dir(file.parent().unwrap()).unwrap().count();
    assert_eq!(left, 1);
}

#[test]
fn opened_moves_to_front_without_duplicates() {
    let mut settings = Settings::default();
    for n in 0..12 {
        settings.opened(&PathBuf::from(format!("/{n}")));
    }
    settings.opened(Path::new("/5"));
    assert_eq!(settings.recent.len(), 10);
    assert_eq!(settings.recent[0], Path::new("/5"));
    assert_eq!(settings.recent[1], Path::new("/11"));
    let fives = settings.recent.iter().filter(|p| *p == Path::new("/5"));
    assert_eq!(fives.count(), 1);
}

#[test]
fn a_missing_or_broken_file_gives_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    assert_eq!(Settings::load(&file), Settings::default());
    std::fs::write(&file, "{ not json").unwrap();
    assert_eq!(Settings::load(&file), Settings::default());
    let kept = dir.path().join("settings.json.broken");
    assert_eq!(std::fs::read_to_string(kept).unwrap(), "{ not json");
    std::fs::write(&file, r#"{"recent":["/a"],"later":1}"#).unwrap();
    assert_eq!(Settings::load(&file).recent, [Path::new("/a")]);
}
