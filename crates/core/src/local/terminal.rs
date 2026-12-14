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
/// `--resume <id>`, pi `--session-id <id>` (which opens the folder's session with that id). A shell has none.
pub fn resume_argv(
    kind: Kind,
    command: &str,
    model: &str,
    session_id: &str,
) -> Result<Vec<String>, String> {
    let flag = match kind {
        Kind::Claude => "--resume",
        Kind::Pi => "--session-id",
        Kind::Shell => return Err("A shell session cannot be resumed.".to_owned()),
    };
    if session_id.is_empty() {
        return Err("This session has no conversation to resume.".to_owned());
    }
    let mut argv = argv(kind, command, model, "", session_id, "")?;
    argv.truncate(argv.len() - 2);
    argv.extend([flag.to_owned(), session_id.to_owned()]);
    Ok(argv)
}

/// How long an agent CLI prints nothing after the reader typed before it counts as waiting for them.
pub const IDLE_MS: i64 = 10_000;

/// A session's activity, in epoch milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub last_input: Option<i64>,
    pub last_output: Option<i64>,
    pub last_bell: Option<i64>,
    /// When the reader last opened or focused the session.
    pub seen: i64,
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
            resume_argv(Kind::Claude, "", "opus", "id-2").unwrap(),
            ["claude", "--model", "opus", "--resume", "id-2"]
        );
        assert_eq!(
            resume_argv(Kind::Pi, "", "rhcr/deepseek", "id-3").unwrap(),
            ["pi", "--model", "rhcr/deepseek", "--session-id", "id-3"]
        );
    }
}
