#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;

use gitgui::git::Git;
use tempfile::TempDir;

static ENV: Once = Once::new();

/// Keeps the developer's own git config out of the tests.
pub fn isolate() {
    ENV.call_once(|| unsafe {
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        // Requests to the stand-in server must not go through a proxy.
        std::env::set_var("NO_PROXY", "127.0.0.1,localhost");
        std::env::set_var("no_proxy", "127.0.0.1,localhost");
    });
}

pub struct TestRepo {
    pub dir: TempDir,
}

impl TestRepo {
    /// A repository on branch `main` with no commits.
    pub fn new() -> TestRepo {
        isolate();
        let repo = TestRepo {
            dir: TempDir::new().unwrap(),
        };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.identify();
        repo
    }

    /// One commit on `main`, pushed to a bare `origin`.
    pub fn with_remote() -> (TestRepo, TempDir) {
        let repo = TestRepo::new();
        let bare = TempDir::new().unwrap();
        run(bare.path(), &["init", "-q", "--bare", "-b", "main"]);
        repo.commit("a.txt", "one\n", "first");
        repo.git(&["remote", "add", "origin", bare.path().to_str().unwrap()]);
        repo.git(&["push", "-q", "-u", "origin", "main"]);
        repo.git(&["remote", "set-head", "origin", "main"]);
        (repo, bare)
    }

    pub fn clone_of(bare: &Path) -> TestRepo {
        isolate();
        let dir = TempDir::new().unwrap();
        run(dir.path(), &["clone", "-q", bare.to_str().unwrap(), "."]);
        let repo = TestRepo { dir };
        repo.identify();
        repo
    }

    fn identify(&self) {
        self.git(&["config", "user.name", "Ana Ruiz"]);
        self.git(&["config", "user.email", "ana@example.com"]);
    }

    pub fn path(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    pub fn git(&self, args: &[&str]) -> String {
        run(self.dir.path(), args)
    }

    /// Runs git and allows it to fail.
    pub fn try_git(&self, args: &[&str]) -> bool {
        Command::new("git")
            .args(args)
            .current_dir(self.dir.path())
            .output()
            .unwrap()
            .status
            .success()
    }

    pub fn write(&self, file: &str, content: impl AsRef<[u8]>) {
        let path = self.dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    pub fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(file)).unwrap()
    }

    pub fn commit(&self, file: &str, content: impl AsRef<[u8]>, message: &str) -> String {
        self.write(file, content);
        self.git(&["add", "--", file]);
        self.git(&["commit", "-q", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    pub fn open(&self) -> Git {
        Git::open(self.dir.path()).unwrap()
    }
}

pub fn run(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}
