use std::ffi::OsStr;
use std::fmt;
use std::io::{self, Read};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{self, Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

/// Git runs this through a shell; the `#` hides the file name it appends.
const NO_EDITOR: &str = "echo 'This command needs an editor. Add a message with -m, or run it in a terminal.' >&2; false #";

/// A repository with a working tree.
#[derive(Clone, Debug)]
pub struct Git {
    root: PathBuf,
    /// Ends the commands of this copy.
    stopper: Option<Stopper>,
}

#[derive(Clone, Debug, Default)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

#[derive(Debug)]
pub enum GitError {
    NotInstalled,
    NotARepository(PathBuf),
    Bare(PathBuf),
    Failed {
        args: Vec<String>,
        code: i32,
        message: String,
    },
    /// Ended by a [`Stopper`].
    Stopped,
    Io(io::Error),
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GitError::NotInstalled => {
                write!(f, "Git isn't installed, or isn't on your PATH.")
            }
            GitError::NotARepository(path) => {
                write!(f, "{} isn't a git repository.", path.display())
            }
            GitError::Bare(path) => write!(
                f,
                "{} is a bare repository. Open one with a working folder.",
                path.display()
            ),
            GitError::Failed {
                args,
                code,
                message,
            } if message.is_empty() => {
                let name = args.first().map_or("", String::as_str);
                write!(f, "git {name} failed with code {code}.")
            }
            GitError::Failed { message, .. } => write!(f, "{message}"),
            GitError::Stopped => write!(f, "Stopped."),
            GitError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for GitError {}

impl From<io::Error> for GitError {
    fn from(error: io::Error) -> Self {
        GitError::Io(error)
    }
}

impl Git {
    /// Finds the repository that holds `path`.
    pub fn open(path: &Path) -> Result<Git, GitError> {
        if !path.is_dir() {
            return Err(GitError::NotARepository(path.to_path_buf()));
        }
        let here = Git {
            root: path.to_path_buf(),
            stopper: None,
        };
        match here.read(&["rev-parse", "--is-bare-repository"]) {
            Ok(out) if out.starts_with(b"true") => {
                return Err(GitError::Bare(path.to_path_buf()));
            }
            Ok(_) => {}
            Err(GitError::Failed { message, .. }) if message.contains("not a git repository") => {
                return Err(GitError::NotARepository(path.to_path_buf()));
            }
            Err(error) => return Err(error),
        }
        let root = here.read(&["rev-parse", "--show-toplevel"])?;
        Ok(Git {
            root: path_from(root.strip_suffix(b"\n").unwrap_or(&root)),
            stopper: None,
        })
    }

    /// A copy whose commands all end when the stopper is used.
    pub fn stoppable(&self) -> (Git, Stopper) {
        let stopper = Stopper::default();
        let git = Git {
            root: self.root.clone(),
            stopper: Some(stopper.clone()),
        };
        (git, stopper)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Runs a command that only reads, with output that doesn't depend on the locale.
    pub fn read(&self, args: &[impl AsRef<OsStr>]) -> Result<Vec<u8>, GitError> {
        let mut command = self.command();
        command
            .env("LC_ALL", "C")
            .arg("--no-optional-locks")
            .args(args);
        let out = self.output(command)?;
        if out.status.success() {
            return Ok(out.stdout);
        }
        Err(GitError::Failed {
            args: owned(args),
            code: code(out.status),
            message: message(&out.stdout, &out.stderr),
        })
    }

    /// `read`, as text with the final newline removed.
    pub fn read_text(&self, args: &[&str]) -> Result<String, GitError> {
        let out = self.read(args)?;
        Ok(String::from_utf8_lossy(&out).trim_end().to_string())
    }

    /// Runs a command that changes something.
    pub fn write(&self, args: &[impl AsRef<OsStr>]) -> Result<Output, GitError> {
        self.write_with_editor(args, NO_EDITOR)
    }

    pub(super) fn write_with_editor(
        &self,
        args: &[impl AsRef<OsStr>],
        editor: &str,
    ) -> Result<Output, GitError> {
        let mut command = self.command();
        command.env("GIT_EDITOR", editor).args(args);
        let out = self.output(command)?;
        if out.status.success() {
            return Ok(Output {
                stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
                code: 0,
            });
        }
        Err(GitError::Failed {
            args: owned(args),
            code: code(out.status),
            message: message(&out.stdout, &out.stderr),
        })
    }

    fn output(&self, mut command: Command) -> Result<process::Output, GitError> {
        let Some(stopper) = &self.stopper else {
            return command.output().map_err(|error| self.start_error(error));
        };
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let child = {
            // Held until the group is known, so that a stop can't miss it.
            let mut group = lock(&stopper.0);
            if group.stops > 0 {
                return Err(GitError::Stopped);
            }
            let child = command.spawn().map_err(|error| self.start_error(error))?;
            group.id = Some(child.id() as i32);
            child
        };
        let out = child.wait_with_output();
        let mut group = lock(&stopper.0);
        // The id may be reused from here on, so it must not be signalled again.
        group.id = None;
        let out = out?;
        if group.stops > 0 && !out.status.success() {
            return Err(GitError::Stopped);
        }
        Ok(out)
    }

    /// Starts a command whose output can be followed and which can be stopped.
    pub fn spawn(&self, args: &[String]) -> Result<Running, GitError> {
        let mut command = self.command();
        command
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|error| self.start_error(error))?;
        let (sender, chunks) = sync_channel(64);
        let readers = vec![
            follow(child.stdout.take(), sender.clone()),
            follow(child.stderr.take(), sender),
        ];
        Ok(Running {
            stopper: Stopper(Arc::new(Mutex::new(Group {
                id: Some(child.id() as i32),
                stops: 0,
            }))),
            child,
            chunks: Some(chunks),
            readers,
        })
    }

    fn start_error(&self, error: io::Error) -> GitError {
        match error.kind() {
            io::ErrorKind::NotFound if self.root.is_dir() => GitError::NotInstalled,
            io::ErrorKind::NotFound => GitError::NotARepository(self.root.clone()),
            _ => GitError::Io(error),
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new("git");
        command
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .env("GIT_PAGER", "cat")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", NO_EDITOR)
            .env("GIT_SEQUENCE_EDITOR", NO_EDITOR);
        // Without a terminal, ssh can't wait for a password nobody can type,
        // and the whole process group can be stopped at once.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        command
    }
}

/// A command started by [`Git::spawn`].
pub struct Running {
    child: Child,
    stopper: Stopper,
    chunks: Option<Receiver<Vec<u8>>>,
    readers: Vec<thread::JoinHandle<()>>,
}

impl Running {
    pub fn stopper(&self) -> Stopper {
        self.stopper.clone()
    }

    /// Output as it arrives, both streams together. Can be taken once.
    pub fn chunks(&mut self) -> Receiver<Vec<u8>> {
        self.chunks.take().unwrap_or_else(|| sync_channel(0).1)
    }

    /// Waits for the end and returns the exit code. Output nobody took is dropped.
    pub fn wait(mut self) -> i32 {
        drop(self.chunks.take());
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
        let status = self.child.wait();
        // The id may be reused from here on, so it must not be signalled again.
        lock(&self.stopper.0).id = None;
        status.map_or(-1, code)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Stopper(Arc<Mutex<Group>>);

/// The processes of a command.
#[derive(Debug, Default)]
struct Group {
    id: Option<i32>,
    /// How often they were told to stop.
    stops: u32,
}

impl Stopper {
    /// Ends the command and everything it started. The first time asks, so
    /// that git can clean up. After that nothing can hold out.
    pub fn stop(&self) {
        let mut group = lock(&self.0);
        group.stops += 1;
        let signal = match group.stops {
            1 => libc::SIGTERM,
            _ => libc::SIGKILL,
        };
        if let Some(id) = group.id {
            unsafe {
                libc::kill(-id, signal);
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn follow(
    stream: Option<impl Read + Send + 'static>,
    sender: SyncSender<Vec<u8>>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let Some(mut stream) = stream else { return };
        let mut buffer = [0; 8192];
        while let Ok(count @ 1..) = stream.read(&mut buffer) {
            let _ = sender.send(buffer[..count].to_vec());
        }
    })
}

pub(super) fn path_from(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(OsStr::from_bytes(bytes))
}

fn owned(args: &[impl AsRef<OsStr>]) -> Vec<String> {
    let text = |arg: &OsStr| arg.to_string_lossy().into_owned();
    args.iter().map(|arg| text(arg.as_ref())).collect()
}

fn code(status: ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

/// Git explains some failures, such as merge conflicts, on standard output.
fn message(stdout: &[u8], stderr: &[u8]) -> String {
    let stderr = String::from_utf8_lossy(stderr);
    let stdout = String::from_utf8_lossy(stdout);
    [stdout.trim(), stderr.trim()]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
