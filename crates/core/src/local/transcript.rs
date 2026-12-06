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
