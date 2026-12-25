//! A New issue session's conversation, read from the agent CLI's own transcript file (goals/new-issue), so the
//! record is what was said, not what the agent reports. Only the words: thinking, tool calls and tool results are
//! left out, as are Claude Code's meta and side-chain entries and its slash-command wrappers.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Turn {
    /// `user` or `assistant`.
    pub role: String,
    pub text: String,
}

/// The turns of a Claude Code (`<config>/projects/<cwd>/<session>.jsonl`) or pi
/// (`<agent dir>/sessions/--<cwd>--/<ts>_<session>.jsonl`) transcript, in order. Unreadable lines are skipped.
pub fn turns(jsonl: &str) -> Vec<Turn> {
    jsonl
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|d| {
            // Claude Code: `{"type":"user"|"assistant","message":{…}}`; pi: `{"type":"message","message":{"role":…}}`.
            let kind = d["type"].as_str()?;
            if !matches!(kind, "user" | "assistant" | "message")
                || d["isMeta"] == true
                || d["isSidechain"] == true
            {
                return None;
            }
            let m = &d["message"];
            let role = m["role"].as_str().unwrap_or(kind);
            if !matches!(role, "user" | "assistant") {
                return None;
            }
            let text = match &m["content"] {
                Value::String(s) => s.clone(),
                Value::Array(parts) => parts
                    .iter()
                    .filter(|p| p["type"] == "text")
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n"),
                _ => String::new(),
            };
            let text = text.trim();
            let wrapper = ["<command-", "<local-command-", "<system-reminder>"]
                .iter()
                .any(|w| text.starts_with(w));
            (!text.is_empty() && !wrapper).then(|| Turn {
                role: role.to_owned(),
                text: text.to_owned(),
            })
        })
        .collect()
}

/// The last message entry in a CLI transcript, for telling a running tool call from a model call that has stalled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastEntry {
    /// The model's last entry is a tool call still running: the tool's own limit applies, never a stall.
    ToolRunning { at_ms: i64 },
    /// Claude Code's question dialog is open: the session waits on the reader.
    AsksReader { at_ms: i64 },
    /// A user message or tool result is last: the model owes the next entry until it appears.
    AwaitingModel { at_ms: i64 },
    /// The model finished its turn (a normal stop, or a thinking-only stop).
    TurnEnded { at_ms: i64 },
}

/// The last message entry of a Claude Code or pi transcript: its timestamp and what it is. Trailing metadata, Claude
/// meta/sidechain entries and unreadable lines are skipped. A missing or unparseable timestamp is `None` (not a stall).
pub fn last_entry(jsonl: &str) -> Option<LastEntry> {
    for line in jsonl.lines().rev() {
        let Ok(d) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(kind) = d["type"].as_str() else {
            continue;
        };
        let m = &d["message"];
        let (awaiting, tool_running) = match kind {
            // Claude Code: user/assistant entries, with meta and sidechain entries left out.
            "user" | "assistant" => {
                if d["isMeta"] == true || d["isSidechain"] == true {
                    continue;
                }
                let role = m["role"].as_str().unwrap_or(kind);
                if !matches!(role, "user" | "assistant") {
                    continue;
                }
                let parts = m["content"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                let awaiting = role == "user";
                let tool_running = role == "assistant"
                    && (parts
                        .iter()
                        .any(|p| matches!(p["type"].as_str(), Some("tool_use" | "toolCall")))
                        || matches!(
                            m["stop_reason"]
                                .as_str()
                                .or_else(|| m["stopReason"].as_str()),
                            Some("tool_use" | "toolUse")
                        ));
                (awaiting, tool_running)
            }
            // pi: only `message` entries carry a message; live event-stream records and metadata are skipped.
            "message" => {
                let role = m["role"].as_str().unwrap_or_default();
                let parts = m["content"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                let awaiting = matches!(role, "user" | "toolResult");
                let tool_running = role == "assistant"
                    && (parts
                        .iter()
                        .any(|p| matches!(p["type"].as_str(), Some("toolCall" | "tool_use")))
                        || m["stopReason"].as_str() == Some("toolUse"));
                if !awaiting && !tool_running && role != "assistant" {
                    continue;
                }
                (awaiting, tool_running)
            }
            _ => continue,
        };
        let at_ms = timestamp(&d)?;
        let asks = m["content"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|p| p["name"] == "AskUserQuestion"));
        return Some(if awaiting {
            LastEntry::AwaitingModel { at_ms }
        } else if asks {
            LastEntry::AsksReader { at_ms }
        } else if tool_running {
            LastEntry::ToolRunning { at_ms }
        } else {
            LastEntry::TurnEnded { at_ms }
        });
    }
    None
}

/// A transcript entry's timestamp: top-level ISO `timestamp` (pi falls back to numeric `message.timestamp`).
fn timestamp(d: &Value) -> Option<i64> {
    if let Some(s) = d["timestamp"].as_str() {
        return chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|t| t.timestamp_millis());
    }
    if let Some(ms) = d["timestamp"].as_i64() {
        return Some(ms);
    }
    d["message"]["timestamp"].as_i64()
}

/// The conversation as markdown: each turn under who said it (`agent` names the CLI).
pub fn markdown(turns: &[Turn], agent: &str) -> String {
    turns
        .iter()
        .map(|t| {
            format!(
                "**{}:**\n\n{}\n",
                if t.role == "user" { "You" } else { agent },
                t.text
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(role: &str, text: &str) -> Turn {
        Turn {
            role: role.into(),
            text: text.into(),
        }
    }

    #[test]
    fn claude_codes_words_only() {
        // The entry shapes of a real Claude Code 2.1 transcript, with made-up words.
        let jsonl = [
            r#"{"type":"permission-mode","mode":"default"}"#,
            r#"{"type":"user","message":{"role":"user","content":"Use the new-issue skill. Reviews are slow"}}"#,
            r#"{"type":"user","isMeta":true,"message":{"role":"user","content":[{"type":"text","text":"Base directory for this skill"}]}}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hm"},{"type":"text","text":"Which page is slow?"}]}}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","name":"Read","input":{}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"file text"}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>"}}"#,
            r#"{"type":"assistant","isSidechain":true,"message":{"role":"assistant","content":[{"type":"text","text":"subagent"}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"The Changes tab"}]}}"#,
            "not json",
        ]
        .join("\n");
        assert_eq!(
            turns(&jsonl),
            vec![
                t("user", "Use the new-issue skill. Reviews are slow"),
                t("assistant", "Which page is slow?"),
                t("user", "The Changes tab"),
            ]
        );
    }

    const AT: i64 = 1_797_725_888_402;
    const ISO: &str = "2026-12-20T00:18:08.402Z";

    fn at(template: &str) -> String {
        template
            .replace("{ISO}", ISO)
            .replace("{AT}", &AT.to_string())
    }

    #[test]
    fn last_entry_asks_the_reader() {
        let asks = at(
            r#"{"type":"assistant","timestamp":"{ISO}","message":{"role":"assistant","stop_reason":"tool_use","content":[{"type":"tool_use","name":"AskUserQuestion","input":{}}]}}"#,
        );
        assert_eq!(last_entry(&asks), Some(LastEntry::AsksReader { at_ms: AT }));
    }

    #[test]
    fn last_entry_classifies_claude_code_entries() {
        let user_text = [
            r#"{"type":"permission-mode","mode":"default"}"#.to_owned(),
            at(r#"{"type":"user","timestamp":"{ISO}","message":{"role":"user","content":". Reviews are slow"}}"#),
        ]
        .join("\n");
        assert_eq!(
            last_entry(&user_text),
            Some(LastEntry::AwaitingModel { at_ms: AT })
        );

        let tool_result = at(
            r#"{"type":"user","timestamp":"{ISO}","message":{"role":"user","content":[{"type":"tool_result","content":"file text"}]}}"#,
        );
        assert_eq!(
            last_entry(&tool_result),
            Some(LastEntry::AwaitingModel { at_ms: AT })
        );

        let tool_use = at(
            r#"{"type":"assistant","timestamp":"{ISO}","message":{"role":"assistant","stop_reason":"tool_use","content":[{"type":"tool_use","name":"Read","input":{}}]}}"#,
        );
        assert_eq!(
            last_entry(&tool_use),
            Some(LastEntry::ToolRunning { at_ms: AT })
        );

        let ended = at(
            r#"{"type":"assistant","timestamp":"{ISO}","message":{"role":"assistant","stop_reason":"end_turn","content":[{"type":"text","text":"Done."}]}}"#,
        );
        assert_eq!(last_entry(&ended), Some(LastEntry::TurnEnded { at_ms: AT }));

        // A thinking-only complete turn is a completed turn, not a tool still running.
        let thinking_only = at(
            r#"{"type":"assistant","timestamp":"{ISO}","message":{"role":"assistant","stop_reason":"stop","content":[{"type":"thinking","thinking":"hm"}]}}"#,
        );
        assert_eq!(
            last_entry(&thinking_only),
            Some(LastEntry::TurnEnded { at_ms: AT })
        );

        // Meta and sidechain entries, unreadable lines and trailing metadata are skipped.
        let skipped = [
            at(r#"{"type":"user","timestamp":"{ISO}","message":{"role":"user","content":"The Changes tab"}}"#),
            at(r#"{"type":"user","isMeta":true,"timestamp":"{ISO}","message":{"role":"user","content":[{"type":"text","text":"Base directory"}]}}"#),
            at(r#"{"type":"assistant","isSidechain":true,"timestamp":"{ISO}","message":{"role":"assistant","content":[{"type":"tool_use","name":"Read"}]}}"#),
            r#"{"type":"summary","summary":"meta"}"#.to_owned(),
            r#"{"type":"summary","summary":"meta"}"#.to_owned(),
            "not json".to_owned(),
        ]
        .join("\n");
        assert_eq!(
            last_entry(&skipped),
            Some(LastEntry::AwaitingModel { at_ms: AT })
        );

        // A missing timestamp is not a stall.
        let no_ts = r#"{"type":"user","message":{"role":"user","content":"hello"}}"#;
        assert_eq!(last_entry(no_ts), None);
        assert_eq!(last_entry(""), None);
    }

    #[test]
    fn last_entry_classifies_pi_entries() {
        let user = [
            r#"{"type":"session","version":3,"id":"x"}"#.to_owned(),
            at(r#"{"type":"message","timestamp":"{ISO}","message":{"role":"user","content":[{"type":"text","text":". Reviews are slow"}]}}"#),
        ]
        .join("\n");
        assert_eq!(
            last_entry(&user),
            Some(LastEntry::AwaitingModel { at_ms: AT })
        );

        let tool_result = at(
            r#"{"type":"message","timestamp":"{ISO}","message":{"role":"toolResult","content":[{"type":"text","text":"file"}]}}"#,
        );
        assert_eq!(
            last_entry(&tool_result),
            Some(LastEntry::AwaitingModel { at_ms: AT })
        );

        // Without a top-level ISO timestamp, pi's numeric message.timestamp is used.
        let numeric = at(
            r#"{"type":"message","message":{"role":"user","timestamp":{AT},"content":"hello"}}"#,
        );
        assert_eq!(
            last_entry(&numeric),
            Some(LastEntry::AwaitingModel { at_ms: AT })
        );

        let tool_use = at(
            r#"{"type":"message","timestamp":"{ISO}","message":{"role":"assistant","stopReason":"toolUse","content":[{"type":"thinking","thinking":"hm"},{"type":"toolCall","name":"read","arguments":{}}]}}"#,
        );
        assert_eq!(
            last_entry(&tool_use),
            Some(LastEntry::ToolRunning { at_ms: AT })
        );

        let ended = at(
            r#"{"type":"message","timestamp":"{ISO}","message":{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":"Done."}]}}"#,
        );
        assert_eq!(last_entry(&ended), Some(LastEntry::TurnEnded { at_ms: AT }));

        let thinking_only = at(
            r#"{"type":"message","timestamp":"{ISO}","message":{"role":"assistant","stopReason":"stop","content":[{"type":"thinking","thinking":"hm"}]}}"#,
        );
        assert_eq!(
            last_entry(&thinking_only),
            Some(LastEntry::TurnEnded { at_ms: AT })
        );

        // Trailing metadata events (a live event stream's message_end/turn_end/agent_end) and unreadable lines skip.
        let skipped = [
            at(r#"{"type":"message","timestamp":"{ISO}","message":{"role":"user","content":"The Changes tab"}}"#),
            r#"{"type":"message_start","message":{"role":"assistant","content":[]}}"#.to_owned(),
            r#"{"type":"turn_end","message":{"role":"assistant","stopReason":"stop"}}"#.to_owned(),
            "not json".to_owned(),
        ]
        .join("\n");
        assert_eq!(
            last_entry(&skipped),
            Some(LastEntry::AwaitingModel { at_ms: AT })
        );

        let no_ts = r#"{"type":"message","message":{"role":"user","content":"hello"}}"#;
        assert_eq!(last_entry(no_ts), None);
    }

    #[test]
    fn pis_words_only() {
        // The entry shapes of a real pi session file, with made-up words.
        let jsonl = [
            r#"{"type":"session","version":3,"id":"x","cwd":"/r"}"#,
            r#"{"type":"model_change","provider":"p","modelId":"m"}"#,
            r#"{"type":"message","message":{"role":"system","content":"You are pi"}}"#,
            r#"{"type":"message","message":{"role":"user","content":[{"type":"text","text":"Reviews are slow"}]}}"#,
            r#"{"type":"message","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hm"},{"type":"text","text":"Which page?"}]}}"#,
            r#"{"type":"message","message":{"role":"toolResult","content":[{"type":"text","text":"file"}]}}"#,
        ]
        .join("\n");
        let got = turns(&jsonl);
        assert_eq!(
            got,
            vec![t("user", "Reviews are slow"), t("assistant", "Which page?")]
        );
        assert_eq!(
            markdown(&got, "pi"),
            "**You:**\n\nReviews are slow\n\n**pi:**\n\nWhich page?\n"
        );
    }
}
