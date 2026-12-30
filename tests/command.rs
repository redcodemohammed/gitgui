mod common;
use common::TestRepo;
use gitgui::git::command::{ParseError, parse, risk};

fn args(input: &str) -> Vec<String> {
    parse(input).unwrap()
}

#[test]
fn parses_quotes() {
    let expected = ["commit", "-m", "two words"];
    assert_eq!(args(r#"git commit -m "two words""#), expected);
    assert_eq!(args("  commit -m 'two words' "), expected);
    assert_eq!(args(r"commit -m two\ words"), expected);
    assert_eq!(args("git commit -m ''"), ["commit", "-m", ""]);
    assert_eq!(args("log -S git"), ["log", "-S", "git"]);
    assert_eq!(parse("commit -m 'oops"), Err(ParseError::UnclosedQuote));
    for empty in ["", "  ", "git", " git "] {
        assert_eq!(parse(empty), Err(ParseError::Empty));
    }
}

#[test]
fn rejects_shell_syntax() {
    for (input, found) in [
        ("log | head", '|'),
        ("log > out", '>'),
        ("apply < in", '<'),
        ("fetch; status", ';'),
        ("fetch && status", '&'),
        ("log `date`", '`'),
        ("log $(date)", '$'),
        ("log \"$(date)\"", '$'),
        ("log \"`date`\"", '`'),
        ("fetch\nstatus", '\n'),
    ] {
        assert_eq!(parse(input), Err(ParseError::ShellSyntax(found)), "{input}");
    }
    assert_eq!(args("log --grep 'a|b;c>d&`e`$(f)'").len(), 3);
    assert_eq!(args(r"log --grep a\|b"), ["log", "--grep", "a|b"]);
    assert_eq!(args("show HEAD^ stash@{0} main~2 $x").len(), 5);
    assert_eq!(args("log --format=%h#%s"), ["log", "--format=%h#%s"]);
}

const RISKY: &[&str] = &[
    "reset --hard",
    "reset --har",
    "reset --hard HEAD~1",
    "reset --merge",
    "reset --keep HEAD~1",
    "clean -fd",
    "clean -xdf",
    "clean --force",
    "push -f",
    "push --force",
    "push --force-with-lease",
    "push --force-with-lease=main",
    "push --mirror",
    "push --prune origin",
    "push origin +main",
    "push origin :x",
    "push -d origin x",
    "push origin --delete x",
    "branch -D x",
    "branch -d -f x",
    "branch -Dr origin/x",
    "branch -M x",
    "branch -C x y",
    "branch -f x y",
    "tag -d v1",
    "tag -f v1",
    "tag -fa v1 -m x",
    "checkout -f x",
    "checkout -- a",
    "checkout .",
    "checkout main -- a",
    "checkout HEAD src/a.txt",
    "checkout -B x",
    "checkout -p",
    "checkout --ours a",
    "restore a",
    "restore --staged --worktree a",
    "restore -SW a",
    "switch --discard-changes x",
    "switch -f x",
    "switch -C x",
    "stash drop",
    "stash clear",
    "rm -f a",
    "rm -rf a",
    "reflog expire --all",
    "reflog delete x",
    "update-ref -d refs/heads/x",
    "update-ref refs/heads/x HEAD",
    "symbolic-ref HEAD refs/heads/x",
    "worktree remove --force x",
    "gc --prune=now",
    "prune",
    "filter-branch",
    "read-tree --reset -u HEAD",
    "checkout-index -f -a",
    "remote remove origin",
    "remote rm origin",
    "submodule foreach 'rm -rf x'",
    "bisect run make",
    "rebase --exec make main",
    "rebase -x make main",
    "rebase --abort",
    "rebase --skip",
    "merge --abort",
    "worktree add -B x ../x",
    "checkout src/a.txt",
    "-C src checkout a.txt",
    "fetch origin +main:main",
    "fetch --force origin main:main",
    "pull --force",
    "mv -f a b",
    "submodule deinit -f x",
    "submodule update --force",
];

const SAFE: &[&str] = &[
    "status",
    "log --oneline",
    "log -p -- a",
    "push",
    "push origin main",
    "push -u origin main:main",
    "reset HEAD a",
    "reset --soft HEAD~1",
    "restore --staged a",
    "restore -S a",
    "clean -n",
    "clean -nfd",
    "stash",
    "stash pop",
    "stash list",
    "branch x",
    "branch -a",
    "branch -d x",
    "branch -m x y",
    "tag v1",
    "tag -l",
    "tag -a v1 -m '-f is text'",
    "commit -m x",
    "commit -m '--amend'",
    "checkout main",
    "checkout -b x",
    "switch x",
    "switch -c x",
    "fetch",
    "fetch --all --prune",
    "pull --rebase",
    "merge x",
    "rebase main",
    "rebase --continue",
    "commit --amend",
    "rm a",
    "gc",
    "reflog",
    "worktree remove x",
    "worktree add ../x",
    "remote add b url",
    "symbolic-ref HEAD",
    "cherry-pick x",
];

#[test]
fn flags_risky_commands() {
    let repo = repo();
    for input in RISKY {
        assert!(risk(&repo.open(), &args(input)).is_some(), "{input}");
    }
}

#[test]
fn allows_everyday_commands() {
    let repo = repo();
    for input in SAFE {
        assert_eq!(risk(&repo.open(), &args(input)), None, "{input}");
    }
}

fn repo() -> TestRepo {
    let repo = TestRepo::new();
    repo.commit("src/a.txt", "1", "one");
    repo.git(&["branch", "x"]);
    repo
}

#[test]
fn looks_past_global_options() {
    let repo = repo();
    let risk = |input: &str| risk(&repo.open(), &args(input));
    assert!(risk("-C src reset --hard").is_some());
    assert!(risk("--git-dir=x --no-pager reset --hard").is_some());
    assert!(risk("--git-dir x reset --hard").is_some());
    assert!(risk("-c core.pager=x status").is_some());
    assert!(risk("--config-env=a=B status").is_some());
    assert!(risk("--config-env a=B status").is_some());
    assert!(risk("--exec-path=/tmp status").is_some());
    assert_eq!(risk("-C src status"), None);
    assert_eq!(risk("--version"), None);
}

#[test]
fn expands_aliases() {
    let repo = repo();
    for (name, value) in [
        ("undo", "reset --hard"),
        ("again", "undo"),
        ("boom", "!rm -rf ."),
        ("st", "status -sb"),
        ("nuke", "clean"),
        ("odd", "-c core.pager=x log"),
        ("a", "b"),
        ("b", "a"),
        ("quoted", "commit -m 'x"),
        ("Case", "reset --hard"),
        // Git never lets an alias replace one of its own commands.
        ("log", "reset --hard"),
    ] {
        repo.git(&["config", &format!("alias.{name}"), value]);
    }
    let risk = |input: &str| risk(&repo.open(), &args(input));
    assert!(risk("undo").is_some());
    assert!(risk("again").is_some());
    assert!(risk("boom").unwrap().contains("rm -rf ."));
    assert!(risk("nuke -fd").is_some());
    assert!(risk("odd").is_some());
    assert!(risk("case").is_some());
    assert!(risk("quoted").is_some());
    assert_eq!(risk("st"), None);
    assert_eq!(risk("log"), None);
    risk("a");
}
