mod common;
use common::TestRepo;
use gitgui::git::conflict::*;
use gitgui::git::{Head, read_status};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// `main` and `x` both changed `file`; `main` is checked out.
fn diverged(file: &str, base: &[u8], ours: &[u8], theirs: &[u8]) -> TestRepo {
    let repo = TestRepo::new();
    repo.commit(file, base, "base");
    repo.git(&["switch", "-q", "-c", "x"]);
    repo.commit(file, theirs, "their change");
    repo.git(&["switch", "-q", "main"]);
    repo.commit(file, ours, "our change");
    repo
}

fn merging(file: &str, base: &[u8], ours: &[u8], theirs: &[u8]) -> TestRepo {
    let repo = diverged(file, base, ours, theirs);
    assert!(!repo.try_git(&["merge", "x"]));
    repo
}

fn operation(repo: &TestRepo) -> Option<Operation> {
    read_operation(&repo.open()).unwrap()
}

fn only(repo: &TestRepo) -> Conflicted {
    let mut files = conflicted(&repo.open()).unwrap();
    assert_eq!(files.len(), 1);
    files.remove(0)
}

#[test]
fn names_sides_for_a_merge() {
    let repo = merging("a", b"1\n", b"2\n", b"3\n");
    let found = operation(&repo).unwrap();
    assert_eq!(found.kind, OperationKind::Merge);
    assert_eq!((&*found.ours, &*found.theirs), ("main", "x"));
    assert_eq!(found.step, None);
    assert_eq!(only(&repo).path, Path::new("a"));
    assert_eq!(only(&repo).kind, ConflictKind::Text);
    resolve_text(&repo.open(), Path::new("a"), "4\n").unwrap();
    assert!(conflicted(&repo.open()).unwrap().is_empty());
    assert!(operation(&repo).is_some());
    continue_operation(&repo.open()).unwrap();
    assert_eq!(operation(&repo), None);
    assert_eq!(
        repo.git(&["log", "-1", "--format=%B"]).trim(),
        "Merge branch 'x'"
    );
    assert_eq!(repo.git(&["show", "HEAD:a"]), "4");
}

#[test]
fn names_sides_for_a_rebase() {
    let repo = diverged("a", b"1\n", b"2\n", b"3\n");
    repo.git(&["switch", "-q", "x"]);
    assert!(!repo.try_git(&["rebase", "main"]));
    let found = operation(&repo).unwrap();
    assert_eq!(found.kind, OperationKind::Rebase);
    assert_eq!((&*found.ours, &*found.theirs), ("main", "x"));
    assert_eq!(found.step, Some((1, 1)));
    assert_eq!(found.subject, "their change");
    let merged = Merged::parse(&repo.read("a"));
    assert_eq!(merged.blocks[0].ours, "2\n");
    resolve_text(&repo.open(), Path::new("a"), "4\n").unwrap();
    continue_operation(&repo.open()).unwrap();
    assert_eq!(operation(&repo), None);
    assert_eq!(
        repo.git(&["log", "--format=%s"]),
        "their change\nour change\nbase"
    );
}

#[test]
fn a_rebase_step_left_empty_can_be_skipped() {
    let repo = diverged("a", b"1\n", b"2\n", b"3\n");
    repo.git(&["switch", "-q", "x"]);
    repo.commit("b", "1", "later");
    assert!(!repo.try_git(&["rebase", "main"]));
    let git = repo.open();
    resolve_side(&git, &only(&repo), Choice::Ours).unwrap();
    skip_operation(&git).unwrap();
    assert_eq!(operation(&repo), None);
    assert_eq!(repo.git(&["log", "--format=%s"]), "later\nour change\nbase");
}

#[test]
fn sees_cherry_pick() {
    let repo = diverged("a", b"1\n", b"2\n", b"3\n");
    assert!(!repo.try_git(&["cherry-pick", "x"]));
    let found = operation(&repo).unwrap();
    assert_eq!(found.kind, OperationKind::CherryPick);
    assert_eq!(found.ours, "main");
    assert!(repo.git(&["rev-parse", "x"]).starts_with(&found.theirs));
    assert_eq!(found.subject, "their change");
    abort_operation(&repo.open()).unwrap();
    assert_eq!(operation(&repo), None);

    assert!(!repo.try_git(&["cherry-pick", "x"]));
    resolve_text(&repo.open(), Path::new("a"), "4\n").unwrap();
    continue_operation(&repo.open()).unwrap();
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]), "their change");
    assert_eq!(operation(&repo), None);
}

#[test]
fn sees_revert() {
    let repo = TestRepo::new();
    repo.commit("a", "1\n", "one");
    repo.commit("a", "2\n", "two");
    repo.commit("a", "3\n", "three");
    assert!(!repo.try_git(&["revert", "--no-edit", "HEAD~1"]));
    let found = operation(&repo).unwrap();
    assert_eq!(found.kind, OperationKind::Revert);
    assert_eq!(found.subject, "two");
    abort_operation(&repo.open()).unwrap();
    assert_eq!(operation(&repo), None);

    assert!(!repo.try_git(&["revert", "--no-edit", "HEAD~1"]));
    resolve_text(&repo.open(), Path::new("a"), "4\n").unwrap();
    continue_operation(&repo.open()).unwrap();
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]), "Revert \"two\"");
}

#[test]
fn sees_conflicts_from_a_stash() {
    let repo = TestRepo::new();
    repo.commit("a", "1\n", "one");
    repo.write("a", "2\n");
    repo.git(&["stash", "-q"]);
    repo.commit("a", "3\n", "two");
    assert!(!repo.try_git(&["stash", "pop"]));
    assert_eq!(operation(&repo).unwrap().kind, OperationKind::Other);
    resolve_text(&repo.open(), Path::new("a"), "4\n").unwrap();
    assert_eq!(operation(&repo), None);
}

#[test]
fn works_in_a_linked_worktree() {
    let repo = diverged("a", b"1\n", b"2\n", b"3\n");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("w");
    repo.git(&["worktree", "add", "-q", path.to_str().unwrap(), "x"]);
    let linked = gitgui::git::Git::open(&path).unwrap();
    assert!(gitgui::git::actions::merge(&linked, "main").is_err());
    let found = read_operation(&linked).unwrap().unwrap();
    assert_eq!((&*found.ours, &*found.theirs), ("x", "main"));
    assert_eq!(operation(&repo), None);
}

const TWO: &str = "top\n<<<<<<< HEAD\na1\na2\n=======\nb1\n>>>>>>> x\nmiddle\n<<<<<<< HEAD\n=======\nd\n>>>>>>> x\nend";

#[test]
fn parses_blocks() {
    let merged = Merged::parse(TWO);
    assert_eq!(merged.blocks.len(), 2);
    assert_eq!(merged.blocks[0].ours, "a1\na2\n");
    assert_eq!(merged.blocks[0].theirs, "b1\n");
    assert_eq!(merged.blocks[1].ours, "");
    assert_eq!(merged.unresolved(), 2);
    assert_eq!(
        merged.text(),
        "top\n<<<<<<< Conflict 1 of 2: choose a side above, or type here >>>>>>>\nmiddle\n<<<<<<< Conflict 2 of 2: choose a side above, or type here >>>>>>>\nend"
    );
    assert_eq!((merged.line(0), merged.line(1)), (1, 3));
}

#[test]
fn parses_a_diff3_base() {
    let text = "<<<<<<< HEAD\na\n||||||| 123abc\nbase\n=======\nb\n>>>>>>> x\n";
    let merged = Merged::parse(text);
    assert_eq!(merged.blocks[0].ours, "a\n");
    assert_eq!(merged.blocks[0].theirs, "b\n");
}

#[test]
fn keeps_windows_line_endings() {
    let text = TWO.replace('\n', "\r\n");
    let mut merged = Merged::parse(&text);
    assert!(merged.text().contains("type here >>>>>>>\r\nmiddle"));
    merged.choose(0, Choice::Both);
    merged.choose(1, Choice::Theirs);
    assert_eq!(merged.text(), "top\r\na1\r\na2\r\nb1\r\nmiddle\r\nd\r\nend");
}

#[test]
fn leaves_look_alikes_alone() {
    let text = "Title\n=======\n<<<<<<<< not one\n>>>>>>> stray\n";
    let merged = Merged::parse(text);
    assert!(merged.blocks.is_empty());
    assert_eq!(merged.text(), text);
    let open = "<<<<<<< HEAD\nnever closed\n";
    assert_eq!(Merged::parse(open).text(), open);
    let heading = "<<<<<<< HEAD\na\n=======\nTitle\n=======\n>>>>>>> x\n";
    assert_eq!(Merged::parse(heading).blocks[0].theirs, "Title\n=======\n");
}

#[test]
fn choosing_replaces_only_its_block() {
    let mut merged = Merged::parse(TWO);
    merged.choose(0, Choice::Theirs);
    assert_eq!(merged.unresolved(), 1);
    assert_eq!(merged.chosen(0), Some(Choice::Theirs));
    assert_eq!(merged.chosen(1), None);
    merged.choose(1, Choice::Ours);
    assert_eq!(merged.text(), "top\nb1\nmiddle\nend");
    merged.choose(0, Choice::Both);
    assert_eq!(merged.text(), "top\na1\na2\nb1\nmiddle\nend");
    merged.choose(1, Choice::Theirs);
    merged.choose(0, Choice::Ours);
    assert_eq!(merged.text(), "top\na1\na2\nmiddle\nd\nend");
    assert_eq!(merged.unresolved(), 0);
    assert!(!merged.edited(0) && !merged.edited(1));
}

#[test]
fn an_edit_elsewhere_keeps_choices_working() {
    let mut merged = Merged::parse(TWO);
    merged.choose(0, Choice::Ours);
    let text = format!("new é\n{}", merged.text().replace("middle", "mitte ü\nx"));
    merged.set_text(&format!("new é\n{}", merged.text()));
    merged.set_text(&text);
    assert_eq!(merged.chosen(0), Some(Choice::Ours));
    merged.choose(0, Choice::Theirs);
    merged.choose(1, Choice::Theirs);
    assert_eq!(merged.text(), "new é\ntop\nb1\nmitte ü\nx\nd\nend");
}

#[test]
fn an_edit_inside_a_block_marks_it_edited() {
    let mut merged = Merged::parse(TWO);
    let typed = merged.text().replacen(
        "<<<<<<< Conflict 1 of 2: choose a side above, or type here >>>>>>>",
        "mine",
        1,
    );
    merged.set_text(&typed);
    assert!(merged.edited(0) && !merged.edited(1));
    assert_eq!(merged.unresolved(), 1);
    merged.choose(0, Choice::Theirs);
    assert!(merged.text().starts_with("top\nb1\nmiddle\n"));
    let undone = Merged::parse(TWO).text().to_string();
    merged.set_text(&undone);
    assert_eq!(merged.unresolved(), 2);
    assert!(!merged.edited(0));
}

#[test]
fn replacing_everything_leaves_no_overlapping_blocks() {
    let mut merged = Merged::parse(TWO);
    merged.set_text("all new");
    assert_eq!(merged.unresolved(), 0);
    merged.choose(0, Choice::Theirs);
    merged.choose(1, Choice::Theirs);
    assert_eq!(merged.text().matches("b1\n").count(), 1);
    assert_eq!(merged.text().matches("d\n").count(), 1);
}

#[test]
fn a_file_already_fixed_elsewhere_has_no_blocks() {
    let repo = merging("a", b"1\n", b"2\n", b"3\n");
    repo.write("a", "fixed\n");
    assert_eq!(only(&repo).kind, ConflictKind::Text);
    let merged = Merged::parse(&repo.read("a"));
    assert_eq!((merged.blocks.len(), merged.unresolved()), (0, 0));
}

#[test]
fn resolves_binary_files() {
    for (choice, expected) in [
        (Choice::Ours, b"\0ours".to_vec()),
        (Choice::Theirs, b"\0them".to_vec()),
    ] {
        let repo = merging("a b*.bin", b"\0base", b"\0ours", b"\0them");
        repo.write("a bcd.bin", "bystander");
        let file = only(&repo);
        assert_eq!(file.kind, ConflictKind::Binary);
        resolve_side(&repo.open(), &file, choice).unwrap();
        assert_eq!(
            std::fs::read(repo.path().join("a b*.bin")).unwrap(),
            expected
        );
        assert!(conflicted(&repo.open()).unwrap().is_empty());
        assert!(
            !repo
                .git(&["diff", "--cached", "--name-only"])
                .contains("bcd")
        );
    }
}

#[test]
fn a_file_git_did_not_merge_offers_only_sides() {
    let repo = diverged("a", b"1\n", b"2\n", b"3\n");
    repo.write(".git/info/attributes", "a -merge\n");
    assert!(!repo.try_git(&["merge", "x"]));
    assert_eq!(only(&repo).kind, ConflictKind::Binary);
}

#[test]
fn non_utf8_text_counts_as_binary() {
    let repo = merging("a", b"1\n", b"caf\xe9\n", b"th\xe9\n");
    assert_eq!(only(&repo).kind, ConflictKind::Binary);
    assert!(resolve_side(&repo.open(), &only(&repo), Choice::Both).is_err());
}

#[test]
fn resolves_deleted_files() {
    for (deleted_by_us, choice, kept) in [
        (true, Choice::Ours, false),
        (true, Choice::Theirs, true),
        (false, Choice::Ours, true),
        (false, Choice::Theirs, false),
    ] {
        let repo = TestRepo::new();
        repo.commit("a", "1\n", "base");
        repo.git(&["switch", "-q", "-c", "x"]);
        let (deleter, editor) = if deleted_by_us {
            ("main", "x")
        } else {
            ("x", "main")
        };
        repo.git(&["switch", "-q", editor]);
        repo.commit("a", "2\n", "edit");
        repo.git(&["switch", "-q", deleter]);
        repo.git(&["rm", "-q", "a"]);
        repo.git(&["commit", "-q", "-m", "delete"]);
        repo.git(&["switch", "-q", "main"]);
        assert!(!repo.try_git(&["merge", "x"]));
        let file = only(&repo);
        let expected = if deleted_by_us {
            ConflictKind::DeletedByUs
        } else {
            ConflictKind::DeletedByThem
        };
        assert_eq!(file.kind, expected);
        resolve_side(&repo.open(), &file, choice).unwrap();
        assert_eq!(repo.path().join("a").exists(), kept);
        assert!(conflicted(&repo.open()).unwrap().is_empty());
        continue_operation(&repo.open()).unwrap();
    }
}

#[test]
fn a_rename_on_both_sides_can_be_resolved() {
    let repo = TestRepo::new();
    repo.commit("a", "some\nlonger\ncontent\n", "base");
    repo.git(&["switch", "-q", "-c", "x"]);
    repo.git(&["mv", "a", "theirs"]);
    repo.git(&["commit", "-q", "-m", "r1"]);
    repo.git(&["switch", "-q", "main"]);
    repo.git(&["mv", "a", "ours"]);
    repo.git(&["commit", "-q", "-m", "r2"]);
    assert!(!repo.try_git(&["merge", "x"]));
    let git = repo.open();
    let files = conflicted(&git).unwrap();
    assert_eq!(files.len(), 3);
    assert!(files.iter().any(|f| f.kind == ConflictKind::DeletedByBoth));
    for file in files {
        resolve_side(&git, &file, Choice::Ours).unwrap();
    }
    continue_operation(&git).unwrap();
    assert_eq!(repo.git(&["ls-files"]), "ours");
}

#[test]
fn keeps_the_executable_bit() {
    let repo = merging("run", b"1\n", b"2\n", b"3\n");
    let path = repo.path().join("run");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    resolve_text(&repo.open(), Path::new("run"), "4\n").unwrap();
    assert!(repo.git(&["ls-files", "-s", "run"]).starts_with("100755"));
}

#[test]
fn odd_paths_work() {
    let names: [&[u8]; 4] = [b"a b\nc", b"-x", b":(top)y", b"caf\xe9"];
    for name in names {
        let name = Path::new(std::ffi::OsStr::from_bytes(name));
        let repo = TestRepo::new();
        let save = |text: &str| {
            std::fs::write(repo.path().join(name), text).unwrap();
            repo.git(&["add", "-A"]);
            repo.git(&["commit", "-q", "-m", "c"]);
        };
        save("1\n");
        repo.git(&["switch", "-q", "-c", "x"]);
        save("2\n");
        repo.git(&["switch", "-q", "main"]);
        save("3\n");
        assert!(!repo.try_git(&["merge", "x"]));
        let file = only(&repo);
        assert_eq!(file.path, name);
        assert_eq!(file.kind, ConflictKind::Text);
        resolve_text(&repo.open(), &file.path, "4\n").unwrap();
        assert!(conflicted(&repo.open()).unwrap().is_empty());
    }
}

#[test]
fn abort_restores_the_branch() {
    let repo = diverged("a", b"1\n", b"2\n", b"3\n");
    let before = repo.git(&["rev-parse", "HEAD"]);
    assert!(!repo.try_git(&["merge", "x"]));
    abort_operation(&repo.open()).unwrap();
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), before);
    assert_eq!(repo.read("a"), "2\n");
    let status = read_status(&repo.open()).unwrap();
    assert_eq!(
        (status.head, status.changed),
        (Head::Branch("main".into()), 0)
    );
    assert_eq!(operation(&repo), None);
}

#[test]
fn a_damaged_placeholder_is_still_unresolved() {
    let mut merged = Merged::parse("<<<<<<< a\n1\n=======\n2\n>>>>>>> b\n");
    let whole = merged.text().to_string();
    merged.set_text(&whole[1..]);
    assert_eq!(merged.unresolved(), 1);
    merged.set_text(&whole.replace("<<<<<<< Conflict 1 of 1: ", ""));
    assert_eq!(merged.unresolved(), 1);
    merged.set_text("typed\n");
    assert_eq!(merged.unresolved(), 0);
}

#[test]
fn resolves_submodules() {
    let ids = [1, 2, 3].map(|n| n.to_string().repeat(40));
    let repo = TestRepo::new();
    let point = |id: &str| {
        let info = format!("160000,{id},sub dir");
        repo.git(&["update-index", "--add", "--cacheinfo", &info]);
        repo.git(&["commit", "-q", "-m", "sub"]);
    };
    point(&ids[0]);
    repo.git(&["switch", "-q", "-c", "x"]);
    point(&ids[1]);
    repo.git(&["switch", "-q", "main"]);
    point(&ids[2]);
    assert!(!repo.try_git(&["merge", "x"]));
    let file = only(&repo);
    assert_eq!(file.kind, ConflictKind::Binary);
    resolve_side(&repo.open(), &file, Choice::Theirs).unwrap();
    let index = repo.git(&["ls-files", "--stage"]);
    assert_eq!(index, format!("160000 {} 0\tsub dir", ids[1]));
}
