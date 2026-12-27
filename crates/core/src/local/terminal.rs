//! Terminal sessions in the Local tab (new: no donor module). What a session runs and when it wants the reader.

use serde::{Deserialize, Serialize};

/// What a session runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Claude,
    Pi,
    Shell,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "claude" => Some(Self::Claude),
            "pi" => Some(Self::Pi),
            "shell" => Some(Self::Shell),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Pi => "pi",
            Self::Shell => "shell",
        }
    }

    /// Its name on screen, as the page's `kindLabel`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Pi => "pi",
            Self::Shell => "Shell",
        }
    }

    /// The command Settings starts with when its field is empty.
    pub fn default_command(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Pi => "pi",
            Self::Shell => "",
        }
    }
}

/// The argv a session starts with.
///
/// `command` is the Settings field (shell-style quoting, empty for the default); `shell` is `$SHELL`, which Shell
/// sessions run as a login shell. Claude Code and pi get `--model <model>` when one is set (an agent's, Settings ›
/// Agents), `--session-id <id>` so a later resume can name the conversation, and the first prompt after `--` so one
/// starting with a dash stays a prompt.
pub fn argv(
    kind: Kind,
    command: &str,
    model: &str,
    shell: &str,
    session_id: &str,
    prompt: &str,
) -> Result<Vec<String>, String> {
    if kind == Kind::Shell {
        let shell = if shell.is_empty() { "/bin/sh" } else { shell };
        return Ok(vec![shell.to_owned(), "-l".to_owned()]);
    }
    let command = match command.trim() {
        "" => kind.default_command(),
        c => c,
    };
    let mut argv =
        shlex::split(command).ok_or_else(|| format!("Cannot read the command: {command}"))?;
    if argv.is_empty() {
        return Err("The command is empty.".to_owned());
    }
    let model = model.trim();
    if !model.is_empty() {
        argv.extend(["--model".to_owned(), model.to_owned()]);
    }
    argv.extend(["--session-id".to_owned(), session_id.to_owned()]);
    let prompt = prompt.trim();
    if !prompt.is_empty() {
        argv.extend(["--".to_owned(), prompt.to_owned()]);
    }
    Ok(argv)
}

/// The argv that reopens an agent CLI's conversation after its process died (a helper crash, a reboot): Claude Code
/// `--resume <id>`, pi `--session <file>`, its saved conversation. Without a `file` (none saved, or none reported) pi gets
/// `--session-id <id>`, which finds only a session of the same folder and session directory. A shell has none.
pub fn resume_argv(
    kind: Kind,
    command: &str,
    model: &str,
    session_id: &str,
    file: &str,
) -> Result<Vec<String>, String> {
    let (flag, conversation) = match kind {
        Kind::Claude => ("--resume", session_id),
        Kind::Pi if !file.is_empty() => ("--session", file),
        Kind::Pi => ("--session-id", session_id),
        Kind::Shell => return Err("A shell session cannot be resumed.".to_owned()),
    };
    if session_id.is_empty() {
        return Err("This session has no conversation to resume.".to_owned());
    }
    let mut argv = argv(kind, command, model, "", session_id, "")?;
    argv.truncate(argv.len() - 2);
    argv.extend([flag.to_owned(), conversation.to_owned()]);
    Ok(argv)
}

/// How long an agent CLI prints nothing after the reader typed before it counts as waiting for them.
pub const IDLE_MS: i64 = 10_000;

/// What happened to a notice typed into a session: typed into an empty prompt, waiting while the prompt holds the
/// reader's unsent text, or gone because the session is not running.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TypeOutcome {
    Typed,
    Waiting,
    Gone,
}

impl TypeOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Typed => "typed",
            Self::Waiting => "waiting",
            Self::Gone => "gone",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "typed" => Some(Self::Typed),
            "waiting" => Some(Self::Waiting),
            "gone" => Some(Self::Gone),
            _ => None,
        }
    }
}

/// The reader's prompt draft, guessed from the keys they typed into the PTY.
///
/// Conservative: any typed text, bracketed paste or key that can put text in the prompt (Up recalls a message, Tab
/// accepts a suggestion) makes it unsent; only a bare Enter or Ctrl-C clears it. Other escape and control sequences
/// leave the flag unchanged, and nothing proves the prompt is empty. Backspace never decrements: if the reader deletes
/// everything the prompt stays unsent until they submit or clear it.
#[derive(Clone, Debug, Default)]
pub struct Draft {
    unsent: bool,
    state: DraftState,
}

#[derive(Clone, Debug, Default)]
enum DraftState {
    #[default]
    Normal,
    /// A backslash was typed: Enter right after it is a new line in Claude Code's prompt.
    Backslash,
    /// An ESC was seen; the next byte decides what sequence it is.
    Escape,
    /// A CSI sequence after `ESC [` is being collected.
    Csi(Vec<u8>),
    /// An SS3 sequence after `ESC O`: one more byte ends it.
    Ss3,
    /// Inside a bracketed paste, with how much of `ESC[201~` has matched so far.
    Paste(usize),
    /// Inside a terminal's string reply (OSC, DCS, APC, PM, SOS: a colour query's answer), up to BEL or `ESC \`:
    /// whether the last byte was ESC, and how many bytes so far.
    Str { esc: bool, len: usize },
}

const PASTE_END: &[u8] = b"\x1b[201~";
const CSI_MAX: usize = 32;
/// A string reply longer than this was never one: what follows counts as typed again.
const STR_MAX: usize = 4096;

/// Whether an arrow key's last byte is one that can put text in the prompt: Up recalls a message or takes a queued one
/// back, Right accepts a suggestion.
fn fills_prompt(arrow: u8) -> bool {
    matches!(arrow, b'A' | b'C')
}

impl Draft {
    /// Whether the prompt holds unsent reader text.
    pub fn unsent(&self) -> bool {
        self.unsent
    }

    /// The prompt is empty again (its line was submitted or cleared), with no partial escape pending.
    pub fn clear(&mut self) {
        self.unsent = false;
        self.state = DraftState::Normal;
    }

    /// Feeds the bytes of reader input (keys or paste), as the PTY receives them.
    pub fn feed(&mut self, bytes: &[u8]) {
        // A view sends a key or a terminal's reply whole: text in the write after a lone ESC was typed after the Esc key.
        if matches!(self.state, DraftState::Escape) && matches!(bytes.first(), Some(0x20..=0x7e)) {
            self.state = DraftState::Normal;
        }
        for &byte in bytes {
            let state = std::mem::take(&mut self.state);
            self.state = match state {
                DraftState::Backslash if byte == b'\r' => DraftState::Normal,
                DraftState::Normal | DraftState::Backslash => self.feed_normal(byte),
                DraftState::Escape => self.feed_escape(byte),
                DraftState::Csi(mut params) => {
                    if byte == 0x03 {
                        self.unsent = false;
                        DraftState::Normal
                    } else if (0x40..=0x7e).contains(&byte) {
                        if params == b"200" && byte == b'~' {
                            self.unsent = true;
                            DraftState::Paste(0)
                        } else {
                            self.unsent |= params.is_empty() && fills_prompt(byte);
                            DraftState::Normal
                        }
                    } else if (0x20..=0x3f).contains(&byte) && params.len() < CSI_MAX {
                        params.push(byte);
                        DraftState::Csi(params)
                    } else {
                        // Malformed or interrupted: drop the sequence, never clear.
                        DraftState::Normal
                    }
                }
                DraftState::Ss3 => {
                    if byte == 0x1b {
                        DraftState::Escape
                    } else {
                        self.unsent |= fills_prompt(byte);
                        DraftState::Normal
                    }
                }
                DraftState::Paste(matched) => self.feed_paste(matched, byte),
                DraftState::Str { esc, len } => match byte {
                    0x07 => DraftState::Normal,
                    b'\\' if esc => DraftState::Normal,
                    _ if len >= STR_MAX => {
                        // Unterminated: never let it hide typing, so the prompt counts as holding text.
                        self.unsent = true;
                        DraftState::Normal
                    }
                    _ => DraftState::Str {
                        esc: byte == 0x1b,
                        len: len + 1,
                    },
                },
            };
        }
    }

    fn feed_normal(&mut self, byte: u8) -> DraftState {
        match byte {
            0x03 => {
                self.unsent = false;
                DraftState::Normal
            }
            b'\r' => {
                self.unsent = false;
                DraftState::Normal
            }
            b'\n' => {
                // Ctrl+J inserts a newline in pi's prompt.
                self.unsent = true;
                DraftState::Normal
            }
            0x1b => DraftState::Escape,
            b'\\' => {
                self.unsent = true;
                DraftState::Backslash
            }
            // Ctrl+G (the editor), Tab (a suggestion), Ctrl+P and R (history), S (a stash), V (an image), Y (what was
            // deleted) and _ (undo) can put text in the prompt.
            0x07 | b'\t' | 0x10 | 0x12 | 0x13 | 0x16 | 0x19 | 0x1f => {
                self.unsent = true;
                DraftState::Normal
            }
            0x20..=0x7e => {
                self.unsent = true;
                DraftState::Normal
            }
            0x80..=0xff => {
                self.unsent = true;
                DraftState::Normal
            }
            // Other control bytes (Ctrl-U, Backspace, Ctrl-L, ...) are ignored; they never prove the prompt is empty.
            _ => DraftState::Normal,
        }
    }

    fn feed_escape(&mut self, byte: u8) -> DraftState {
        match byte {
            b'[' => DraftState::Csi(Vec::new()),
            b'O' => DraftState::Ss3,
            // A terminal's reply to a query (pi and Claude Code ask for its colours): not the reader's typing.
            b']' | b'P' | b'_' | b'^' | b'X' => DraftState::Str { esc: false, len: 0 },
            b'\r' | b'\n' => {
                // ESC CR (Shift+Enter) is a newline in the prompt: still unsent text.
                self.unsent = true;
                DraftState::Normal
            }
            0x03 => {
                self.unsent = false;
                DraftState::Normal
            }
            0x1b => DraftState::Escape,
            _ => DraftState::Normal,
        }
    }

    fn feed_paste(&mut self, mut matched: usize, byte: u8) -> DraftState {
        self.unsent = true;
        if byte == PASTE_END[matched] {
            matched += 1;
            if matched == PASTE_END.len() {
                return DraftState::Normal;
            }
            DraftState::Paste(matched)
        } else if byte == PASTE_END[0] {
            DraftState::Paste(1)
        } else {
            DraftState::Paste(0)
        }
    }
}

/// A session's activity, in epoch milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub last_input: Option<i64>,
    pub last_output: Option<i64>,
    pub last_bell: Option<i64>,
    /// When the reader last opened or focused the session.
    pub seen: i64,
    /// Its prompt holds text the reader hasn't sent. An older helper doesn't say.
    #[serde(default)]
    pub unsent: bool,
}

/// Whether a session wants the reader: it rang the bell, or (an agent CLI only: a shell idles after every command)
/// it answered the reader's input and has printed nothing for `IDLE_MS`. Either clears once the reader has seen it.
pub fn attention(kind: Kind, a: Activity, now: i64) -> bool {
    if a.last_bell.is_some_and(|b| b > a.seen) {
        return true;
    }
    match (kind, a.last_input, a.last_output) {
        (Kind::Shell, ..) => false,
        (_, Some(input), Some(output)) => {
            output > input && output > a.seen && now - output >= IDLE_MS
        }
        _ => false,
    }
}

/// A random version-4 UUID from 16 random bytes, the form both agent CLIs take as a session id.
pub fn uuid_v4(mut b: [u8; 16]) -> String {
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agents_model_follows_the_command_and_survives_a_resume() {
        assert_eq!(
            argv(Kind::Pi, "", " rhcr/qwen ", "", "id-1", "go").unwrap(),
            [
                "pi",
                "--model",
                "rhcr/qwen",
                "--session-id",
                "id-1",
                "--",
                "go"
            ]
        );
        assert_eq!(
            resume_argv(Kind::Claude, "", "opus", "id-2", "").unwrap(),
            ["claude", "--model", "opus", "--resume", "id-2"]
        );
        assert_eq!(
            resume_argv(Kind::Pi, "", "rhcr/deepseek", "id-3", "").unwrap(),
            ["pi", "--model", "rhcr/deepseek", "--session-id", "id-3"]
        );
    }
}
