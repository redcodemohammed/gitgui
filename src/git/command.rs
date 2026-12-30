//! Reads what was typed in the command box and spots commands that can lose work.

use super::Git;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParseError {
    Empty,
    UnclosedQuote,
    /// Something only a shell understands, such as a pipe.
    ShellSyntax(char),
}

/// Splits a typed command into arguments, without the leading `git`.
pub fn parse(input: &str) -> Result<Vec<String>, ParseError> {
    let mut words = split(input.trim(), true)?;
    if words.first().is_some_and(|word| word == "git") {
        words.remove(0);
    }
    if words.is_empty() {
        return Err(ParseError::Empty);
    }
    Ok(words)
}

/// Splits on blanks like a shell does. `strict` refuses unquoted shell syntax.
fn split(input: &str, strict: bool) -> Result<Vec<String>, ParseError> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('\''), _) => word.get_or_insert_default().push(c),
            (_, '`') if strict => return Err(ParseError::ShellSyntax(c)),
            (_, '$') if strict && chars.peek() == Some(&'(') => {
                return Err(ParseError::ShellSyntax(c));
            }
            (Some(_), '\\') => {
                let escaped = chars.next_if(|next| matches!(next, '"' | '\\' | '$' | '`'));
                word.get_or_insert_default().push(escaped.unwrap_or(c));
            }
            (Some(_), _) => word.get_or_insert_default().push(c),
            (None, '\\') => {
                let next = chars.next().ok_or(ParseError::UnclosedQuote)?;
                word.get_or_insert_default().push(next);
            }
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, '|' | '&' | ';' | '<' | '>' | '\n') if strict => {
                return Err(ParseError::ShellSyntax(c));
            }
            (None, _) if c.is_whitespace() => words.extend(word.take()),
            (None, _) => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err(ParseError::UnclosedQuote);
    }
    words.extend(word);
    Ok(words)
}

const CHANGES: &str = "Changes you haven't committed could be lost.";
const REMOTE: &str = "This can delete or replace commits on the remote.";
const REFS: &str = "This can delete or move a branch or tag, and lose its commits.";
const HISTORY: &str = "Commits you could still recover would be gone for good.";
const RESOLVED: &str = "Any conflicts you've already resolved would be lost.";
const PROGRAM: &str = "This runs another program.";

/// Says in one sentence what a command could lose, or `None` for ordinary ones.
/// This is a safety net for known cases, not a guarantee.
pub fn risk(git: &Git, args: &[String]) -> Option<String> {
    let mut args = args.to_vec();
    let mut folder: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    loop {
        // Options before the command, such as `-C folder`.
        let mut rest = args.into_iter();
        let name = loop {
            let arg = rest.next()?;
            let option = arg.split('=').next().unwrap_or_default();
            match option {
                "-c" | "--config-env" => {
                    return Some(
                        "This changes git's settings for one run, which can start other programs."
                            .into(),
                    );
                }
                "--exec-path" if arg.contains('=') => return Some(PROGRAM.into()),
                "-C" => folder.extend([arg, rest.next()?]),
                "--git-dir" | "--work-tree" | "--namespace" | "--attr-source" => {
                    if !arg.contains('=') {
                        rest.next()?;
                    }
                }
                _ if arg.starts_with('-') => {}
                _ => break arg,
            }
        };
        let rest: Vec<String> = rest.collect();

        let run = |args: &[&str]| {
            let folder = folder.iter().map(String::as_str);
            let args: Vec<&str> = folder.chain(args.iter().copied()).collect();
            git.read_text(&args).ok()
        };
        let known = run(&["--list-cmds=main,others"]).unwrap_or_default();
        if known.lines().any(|command| command == name) {
            let is_file = |word: &str| run(&["ls-files", "--error-unmatch", "--", word]).is_some();
            return command_risk(&name, &Args::read(&name, &rest), is_file).map(str::to_string);
        }
        let alias = run(&["config", "--get", &format!("alias.{name}")])?;
        if let Some(shell) = alias.strip_prefix('!') {
            return Some(format!("\"{name}\" runs a shell command: {}", shell.trim()));
        }
        if seen.contains(&name) {
            return None;
        }
        let Ok(mut expanded) = split(&alias, false) else {
            return Some(format!(
                "\"{name}\" is an alias that can't be read: {alias}"
            ));
        };
        seen.push(name);
        expanded.extend(rest);
        args = expanded;
    }
}

/// The arguments of one command, with option values left out.
struct Args {
    shorts: Vec<char>,
    longs: Vec<String>,
    words: Vec<String>,
    /// A `--` separated options from paths.
    dashes: bool,
}

impl Args {
    fn read(command: &str, args: &[String]) -> Args {
        // Short options that take a value, so `-m "-f"` isn't read as `-f`.
        let with_value = match command {
            "commit" => "mFCct",
            "tag" => "mFu",
            "push" => "o",
            "checkout" => "bB",
            "switch" => "cC",
            "restore" => "s",
            "clean" => "e",
            "branch" => "u",
            "rebase" => "xsX",
            "merge" => "mFsX",
            "stash" => "m",
            _ => "",
        };
        let mut read = Args {
            shorts: Vec::new(),
            longs: Vec::new(),
            words: Vec::new(),
            dashes: false,
        };
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if arg == "--" {
                read.dashes = true;
                read.words.extend(args.cloned());
                break;
            } else if arg == "--message" {
                args.next();
            } else if let Some(long) = arg.strip_prefix("--") {
                let name = long.split('=').next().unwrap_or_default();
                read.longs.push(name.to_string());
            } else if let Some(cluster) = arg.strip_prefix('-').filter(|rest| !rest.is_empty()) {
                for (at, flag) in cluster.char_indices() {
                    read.shorts.push(flag);
                    if with_value.contains(flag) {
                        if at + flag.len_utf8() == cluster.len() {
                            args.next();
                        }
                        break;
                    }
                }
            } else {
                read.words.push(arg.clone());
            }
        }
        read
    }

    fn short(&self, flags: &str) -> bool {
        self.shorts.iter().any(|flag| flags.contains(*flag))
    }

    /// Git accepts a shortened long option, so `--har` counts as `--hard`.
    fn long(&self, names: &[&str]) -> bool {
        let mut longs = self.longs.iter().filter(|long| !long.is_empty());
        longs.any(|long| names.iter().any(|name| name.starts_with(long.as_str())))
    }

    fn forced(&self) -> bool {
        self.short("f") || self.long(&["force"])
    }

    fn first(&self, names: &[&str]) -> bool {
        let first = self.words.first();
        first.is_some_and(|word| names.contains(&word.as_str()))
    }

    fn any_word_starts(&self, marks: &[char]) -> bool {
        self.words.iter().any(|word| word.starts_with(marks))
    }
}

fn command_risk(
    command: &str,
    args: &Args,
    is_file: impl Fn(&str) -> bool,
) -> Option<&'static str> {
    let found = |risky: bool, why| risky.then_some(why);
    match command {
        "reset" => found(args.long(&["hard", "merge", "keep"]), CHANGES),
        "clean" => found(
            !args.short("n") && !args.long(&["dry-run"]),
            "Files git doesn't track would be deleted for good.",
        ),
        "push" => {
            let deletes = args.short("d") || args.long(&["mirror", "delete", "prune"]);
            let forces = args.forced() || args.long(&["force-with-lease", "force-if-includes"]);
            let refspec = args.any_word_starts(&['+', ':']);
            found(deletes || forces || refspec, REMOTE)
        }
        "branch" => found(args.short("DMC") || args.forced(), REFS),
        "tag" => found(
            args.short("d") || args.long(&["delete"]) || args.forced(),
            REFS,
        ),
        "checkout" => {
            let forced = args.forced() || args.long(&["patch", "ours", "theirs"]);
            let files = args.dashes || args.words.len() > 1;
            let one_file = || args.words.first().is_some_and(|word| is_file(word));
            found(args.short("B"), REFS)
                .or_else(|| found(args.short("p") || forced || files || one_file(), CHANGES))
        }
        "switch" => found(args.short("C") || args.long(&["force-create"]), REFS)
            .or_else(|| found(args.forced() || args.long(&["discard-changes"]), CHANGES)),
        "restore" => {
            let staged = args.short("S") || args.long(&["staged"]);
            let files = args.short("W") || args.long(&["worktree"]);
            found(files || !staged, CHANGES)
        }
        "stash" => found(
            args.first(&["drop", "clear"]),
            "The stashed changes would be lost.",
        ),
        "rm" | "mv" => found(args.forced(), CHANGES),
        "merge" | "rebase" | "cherry-pick" | "revert" | "am" => {
            let program = command == "rebase" && (args.short("x") || args.long(&["exec"]));
            found(program, PROGRAM)
                .or_else(|| found(args.long(&["abort", "skip", "quit"]), RESOLVED))
        }
        "fetch" | "pull" => found(args.forced() || args.any_word_starts(&['+']), REFS),
        "worktree" => found(args.first(&["remove"]) && args.forced(), CHANGES)
            .or_else(|| found(args.first(&["add"]) && args.short("B"), REFS)),
        "remote" => found(
            args.first(&["remove", "rm"]),
            "The remote and everything fetched from it would be removed.",
        ),
        "submodule" => {
            found(args.first(&["foreach"]), PROGRAM).or_else(|| found(args.forced(), CHANGES))
        }
        "bisect" => found(args.first(&["run"]), PROGRAM),
        "symbolic-ref" => found(
            args.words.len() > 1 || args.short("d") || args.long(&["delete"]),
            REFS,
        ),
        "gc" => found(args.long(&["prune"]), HISTORY),
        "reflog" => found(args.first(&["expire", "delete"]), HISTORY),
        "update-ref" => Some(REFS),
        "prune" | "filter-branch" => Some(HISTORY),
        "read-tree" | "checkout-index" => Some(CHANGES),
        _ => None,
    }
}
