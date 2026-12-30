//! What the command panel shows: plain text from raw output, kept to a size.

/// Bytes kept; older output goes first.
const LIMIT: usize = 1_000_000;
const TRIMMED: &str = "Earlier output was trimmed\n";

/// An escape sequence longer than this is not one.
const LONGEST_ESCAPE: usize = 4096;

#[derive(Debug, Default)]
pub struct Transcript {
    text: String,
    trimmed: bool,
    /// The start of a letter or escape sequence whose end hasn't arrived.
    pending: Vec<u8>,
    /// After a carriage return, which moves back to the start of the line.
    rewind: bool,
    /// Goes up with every change.
    pub version: u64,
}

impl Transcript {
    pub fn text(&self) -> String {
        match self.trimmed {
            true => format!("{TRIMMED}{}", self.text),
            false => self.text.clone(),
        }
    }

    /// Notes that a command starts.
    pub fn start(&mut self, args: &[String]) {
        self.finish_line();
        self.text += &format!("$ {}\n", command_line(args));
        self.changed();
    }

    /// Notes that it ended, with a remark unless all went well.
    pub fn end(&mut self, remark: Option<&str>) {
        self.finish_line();
        if let Some(remark) = remark {
            self.text += remark;
            self.text.push('\n');
        }
        self.changed();
    }

    /// Adds raw output.
    pub fn push(&mut self, bytes: &[u8]) {
        let mut all = std::mem::take(&mut self.pending);
        all.extend_from_slice(bytes);
        let mut rest = all.as_slice();
        while let Some(first) = rest.first() {
            let used = match first {
                0x1b => match escape_length(rest) {
                    Some(length) => length,
                    None if rest.len() > LONGEST_ESCAPE => 1,
                    None => break,
                },
                b'\r' => {
                    self.rewind = true;
                    1
                }
                b'\n' => {
                    self.add("\n");
                    1
                }
                byte if is_control(*byte) => 1,
                _ => {
                    let end = rest.iter().position(|byte| is_control(*byte));
                    let run = &rest[..end.unwrap_or(rest.len())];
                    match std::str::from_utf8(run) {
                        Ok(text) => {
                            self.add(text);
                            run.len()
                        }
                        Err(error) => {
                            let good = error.valid_up_to();
                            self.add(&String::from_utf8_lossy(&run[..good]));
                            let bad = match error.error_len() {
                                Some(length) => length,
                                None if end.is_none() => {
                                    rest = &rest[good..];
                                    break;
                                }
                                None => run.len() - good,
                            };
                            self.add("\u{fffd}");
                            good + bad
                        }
                    }
                }
            };
            rest = &rest[used..];
        }
        self.pending = rest.to_vec();
        self.changed();
    }

    fn add(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if std::mem::take(&mut self.rewind) && text != "\n" {
            let line = self.text.rfind('\n').map_or(0, |end| end + 1);
            self.text.truncate(line);
        }
        self.text += text;
    }

    fn finish_line(&mut self) {
        self.pending.clear();
        self.rewind = false;
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.text.push('\n');
        }
    }

    fn changed(&mut self) {
        self.version += 1;
        if self.text.len() <= LIMIT {
            return;
        }
        let mut cut = self.text.len() - LIMIT;
        while !self.text.is_char_boundary(cut) {
            cut += 1;
        }
        // Start on a whole line, unless this is one enormous line.
        let line = self.text.as_bytes()[cut - 1..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|end| cut + end);
        self.text.drain(..line.unwrap_or(cut));
        self.trimmed = true;
    }
}

/// Tabs count as text.
fn is_control(byte: u8) -> bool {
    byte != b'\t' && byte.is_ascii_control()
}

/// Length of the escape sequence at the start, if all of it is there.
fn escape_length(bytes: &[u8]) -> Option<usize> {
    let after = |found: Option<usize>, end: usize| found.map(|at| at + 2 + end);
    match bytes.get(1)? {
        b'[' => after(
            bytes[2..]
                .iter()
                .position(|byte| (0x40..=0x7e).contains(byte)),
            1,
        ),
        b']' => {
            let end = bytes[2..].iter().position(|byte| matches!(byte, 7 | 0x1b));
            let at = end? + 2;
            match bytes[at] {
                7 => Some(at + 1),
                _ => bytes.get(at + 1).map(|_| at + 2),
            }
        }
        _ => Some(2),
    }
}

/// A command as it could be typed.
pub fn command_line(args: &[String]) -> String {
    let mut line = "git".to_string();
    for arg in args {
        let plain = |c: char| c.is_alphanumeric() || "-_./:=@^~+,%{}".contains(c);
        line.push(' ');
        if !arg.is_empty() && arg.chars().all(plain) {
            line += arg;
        } else {
            line += &format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""));
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(chunks: &[&[u8]]) -> String {
        let mut transcript = Transcript::default();
        for chunk in chunks {
            transcript.push(chunk);
        }
        transcript.text()
    }

    #[test]
    fn colours_are_dropped_even_when_split() {
        assert_eq!(shown(&[b"\x1b[1;31mred\x1b[0m plain"]), "red plain");
        assert_eq!(shown(&[b"a\x1b[3", b"1mb\x1b", b"[mc"]), "abc");
        assert_eq!(
            shown(&[b"\x1b]8;;http://x\x1b\\link\x1b]0;t\x07!"]),
            "link!"
        );
        assert_eq!(shown(&[b"tab\tbell\x07"]), "tab\tbell");
    }

    #[test]
    fn letters_split_between_chunks_survive() {
        assert_eq!(shown(&[b"\xc3", b"\xa9t\xc3\xa9"]), "été");
        assert_eq!(shown(&[b"bad\xffbyte"]), "bad\u{fffd}byte");
    }

    #[test]
    fn progress_rewrites_its_line() {
        assert_eq!(shown(&[b"x\n10%\r20%\r", b"30%\n"]), "x\n30%\n");
        assert_eq!(shown(&[b"dos\r", b"\nline\r\n"]), "dos\nline\n");
    }

    #[test]
    fn long_output_is_trimmed() {
        let mut transcript = Transcript::default();
        let line = "0123456789abcde\n";
        for _ in 0..40 {
            transcript.push(line.repeat(2_000).as_bytes());
        }
        transcript.push(b"the end\n");
        let text = transcript.text();
        assert!(text.len() <= LIMIT + TRIMMED.len());
        assert!(text.starts_with(&format!("{TRIMMED}{line}")));
        assert!(text.ends_with("the end\n"));
    }

    #[test]
    fn commands_and_their_ends_are_marked() {
        let mut transcript = Transcript::default();
        let args = ["commit", "-m", "it's done"].map(String::from);
        transcript.start(&args);
        transcript.push(b"no newline");
        transcript.end(Some("Exited with code 1"));
        transcript.start(&["status".into()]);
        assert_eq!(
            transcript.text(),
            "$ git commit -m \"it's done\"\nno newline\nExited with code 1\n$ git status\n"
        );
    }
}
