mod common;
use common::{TestRepo, isolate, run};
use gitgui::git::{Git, GitError};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

fn within<T: Send + 'static>(seconds: u64, job: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || tx.send(job()));
    rx.recv_timeout(Duration::from_secs(seconds))
        .expect("took too long")
}

#[test]
fn opens_from_a_subfolder() {
    let repo = TestRepo::new();
    repo.write("a/b/c.txt", "x");
    let git = Git::open(&repo.path().join("a/b")).unwrap();
    assert_eq!(git.root(), repo.path());
}

#[test]
fn reports_a_folder_that_is_not_a_repository() {
    isolate();
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(
        Git::open(dir.path()),
        Err(GitError::NotARepository(_))
    ));
    run(dir.path(), &["init", "-q", "--bare"]);
    assert!(matches!(Git::open(dir.path()), Err(GitError::Bare(_))));
    assert!(matches!(
        Git::open(&dir.path().join("missing")),
        Err(GitError::NotARepository(_))
    ));
}

#[test]
fn failure_carries_gits_message() {
    let repo = TestRepo::new();
    match repo.open().write(&["switch", "nope"]) {
        Err(GitError::Failed { message, code, .. }) => {
            assert!(message.contains("nope"), "{message}");
            assert_ne!(code, 0);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_editor_command_fails_instead_of_hanging() {
    let repo = TestRepo::new();
    repo.write("a", "x");
    repo.git(&["add", "a"]);
    let git = repo.open();
    let err = within(5, move || git.write(&["commit"])).unwrap_err();
    assert!(
        err.to_string().contains("This command needs an editor"),
        "{err}"
    );
}

#[test]
fn a_password_prompt_fails_instead_of_hanging() {
    let repo = TestRepo::new();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/x.git", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    let git = repo.open();
    let result = within(5, move || {
        git.write(&["-c", "http.proxy=", "ls-remote", &url])
    });
    let message = result.unwrap_err().to_string();
    assert!(message.contains("could not read Username"), "{message}");
}

#[test]
fn stop_ends_the_process_group() {
    let repo = TestRepo::new();
    repo.git(&["config", "alias.nap", "!sleep 60"]);
    let running = repo.open().spawn(&["nap".to_string()]).unwrap();
    let stopper = running.stopper();
    std::thread::sleep(Duration::from_millis(200));
    stopper.stop();
    let out = within(2, move || running.wait());
    assert_ne!(out, 0);
}

#[test]
fn output_arrives_while_the_command_runs() {
    let repo = TestRepo::new();
    repo.git(&["config", "alias.slow", "!echo early; sleep 60"]);
    let mut running = repo.open().spawn(&["slow".to_string()]).unwrap();
    let stopper = running.stopper();
    let chunks = running.chunks();
    let first = chunks.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(String::from_utf8_lossy(&first), "early\n");
    stopper.stop();
}

#[test]
fn a_deleted_folder_is_not_blamed_on_git() {
    let repo = TestRepo::new();
    let git = repo.open();
    repo.dir.close().unwrap();
    assert!(matches!(
        git.write(&["status"]),
        Err(GitError::NotARepository(_))
    ));
}

#[test]
fn a_second_stop_ends_a_command_that_ignores_the_first() {
    let repo = TestRepo::new();
    let nap = "!trap '' TERM; echo on; sleep 5 & wait; sleep 5";
    repo.git(&["config", "alias.nap", nap]);
    let mut running = repo.open().spawn(&["nap".to_string()]).unwrap();
    running
        .chunks()
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    let stopper = running.stopper();
    stopper.stop();
    stopper.stop();
    within(2, move || running.wait());
}
