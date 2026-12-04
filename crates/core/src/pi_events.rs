//! pi's RPC event stream (`pi --mode rpc`, one JSON object per line) mapped to chat events. Pure: the server owns
//! the process. Event hierarchy: agent_start > turn_start > message_start > message_update* > message_end >
//! tool_execution_start > tool_execution_end > turn_end > agent_end > agent_settled.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatEvent {
    /// The message waits for the model queue (G8): `ahead` calls run before it. Anvil's own, never from pi.
    Waiting {
        ahead: u32,
    },
    /// pi started working on a message.
    Started,
    /// pi took in a user message: the one that started the run, or one steered in or followed up.
    UserMessage(String),
    /// Messages pi holds until it can take them in, in order.
    Queue {
        steering: Vec<String>,
        follow_up: Vec<String>,
    },
    TextDelta(String),
    ThinkingDelta(String),
    /// A text block ended with its authoritative content.
    TextDone(String),
    ToolCall {
        id: String,
        name: String,
        args_json: String,
    },
    ToolResult {
        id: String,
        text: String,
        is_error: bool,
    },
    Error {
        message: String,
    },
    /// pi will not continue on its own; `stopped` when the run was aborted.
    Finished {
        stopped: bool,
    },
}

fn s(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A message's text: a string, or its text blocks joined.
fn content_text(content: &Value) -> String {
    match content {
        Value::String(t) => t.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect(),
        _ => String::new(),
    }
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_string))
        .collect()
}

/// A tool result's text: its text blocks joined, or the value itself.
fn result_text(result: &Value) -> String {
    match result.get("content").and_then(Value::as_array) {
        Some(blocks) => blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect(),
        None => match result {
            Value::Null => String::new(),
            Value::String(t) => t.clone(),
            other => other.to_string(),
        },
    }
}

pub fn map(event: &Value) -> Vec<ChatEvent> {
    match event.get("type").and_then(Value::as_str) {
        Some("message_update") => {
            let Some(e) = event.get("assistantMessageEvent") else {
                return vec![];
            };
            match e.get("type").and_then(Value::as_str) {
                Some("text_delta") => vec![ChatEvent::TextDelta(s(e, "delta"))],
                Some("thinking_delta") => vec![ChatEvent::ThinkingDelta(s(e, "delta"))],
                Some("text_end") => vec![ChatEvent::TextDone(s(e, "content"))],
                Some("toolcall_end") => {
                    let call = &e["toolCall"];
                    vec![ChatEvent::ToolCall {
                        id: s(call, "id"),
                        name: s(call, "name"),
                        args_json: call.get("arguments").map_or("{}".into(), Value::to_string),
                    }]
                }
                // A stream error also ends the message with stopReason "error"; reported once, there.
                _ => vec![],
            }
        }
        Some("agent_start") => vec![ChatEvent::Started],
        Some("queue_update") => vec![ChatEvent::Queue {
            steering: strings(&event["steering"]),
            follow_up: strings(&event["followUp"]),
        }],
        Some("message_end") if event["message"]["role"] == "user" => {
            vec![ChatEvent::UserMessage(content_text(
                &event["message"]["content"],
            ))]
        }
        Some("message_end") => {
            let m = &event["message"];
            if m.get("role").and_then(Value::as_str) == Some("assistant")
                && m.get("stopReason").and_then(Value::as_str) == Some("error")
            {
                let message = s(m, "errorMessage");
                vec![ChatEvent::Error {
                    message: if message.is_empty() {
                        "pi request failed".into()
                    } else {
                        message
                    },
                }]
            } else {
                vec![]
            }
        }
        Some("tool_execution_end") => vec![ChatEvent::ToolResult {
            id: s(event, "toolCallId"),
            text: result_text(&event["result"]),
            is_error: event
                .get("isError")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }],
        Some("agent_settled") => vec![ChatEvent::Finished {
            stopped: event
                .get("aborted")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }],
        _ => vec![],
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tool {
    pub id: String,
    pub name: String,
    pub args_json: String,
    pub result: Option<String>,
    pub is_error: bool,
}

/// One turn of a saved conversation: the user's message, or everything pi did in reply (several assistant messages
/// and their tool results read as one reply).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    pub user: bool,
    pub text: String,
    pub thinking: String,
    pub tools: Vec<Tool>,
    pub error: Option<String>,
}

/// A conversation as pi's `get_messages` returns it, as turns. The system message is not shown.
pub fn transcript(messages: &Value) -> Vec<Turn> {
    let mut turns: Vec<Turn> = vec![];
    for m in messages.as_array().into_iter().flatten() {
        match m["role"].as_str() {
            Some("user") => turns.push(Turn {
                user: true,
                text: content_text(&m["content"]),
                ..Default::default()
            }),
            Some("assistant") => {
                // A message after tool calls is pi's next step: its own turn, so a long run reads in order.
                if turns.last().is_none_or(|t| t.user || !t.tools.is_empty()) {
                    turns.push(Turn::default());
                }
                let turn = turns.last_mut().expect("pushed");
                for block in m["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("text") => turn
                            .text
                            .push_str(block["text"].as_str().unwrap_or_default()),
                        Some("thinking") => turn
                            .thinking
                            .push_str(block["thinking"].as_str().unwrap_or_default()),
                        Some("toolCall") => turn.tools.push(Tool {
                            id: s(block, "id"),
                            name: s(block, "name"),
                            args_json: block.get("arguments").map_or("{}".into(), Value::to_string),
                            ..Default::default()
                        }),
                        _ => {}
                    }
                }
                if m["stopReason"] == "error" {
                    turn.error = Some(s(m, "errorMessage"));
                }
            }
            Some("toolResult") => {
                let id = s(m, "toolCallId");
                if let Some(tool) = turns
                    .last_mut()
                    .and_then(|t| t.tools.iter_mut().find(|t| t.id == id))
                {
                    tool.result = Some(content_text(&m["content"]));
                    tool.is_error = m["isError"] == true;
                }
            }
            _ => {}
        }
    }
    turns
}
