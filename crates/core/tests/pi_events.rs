//! pi's RPC event stream mapped to chat events. Not in the donor (its providers were other CLIs); the mapping
//! follows the user's reference implementation of a pi client. The transcripts in `data/pi/` were recorded once
//! from pi 1.7.0 against a local model (`--mode rpc`), paths and hosts scrubbed, and are frozen.

use anvil_core::ai::pi_events::{ChatEvent, map};
use serde_json::{Value, json};

fn replay(name: &str) -> Vec<ChatEvent> {
    let text = std::fs::read_to_string(format!(
        "{}/tests/data/pi/{name}.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    text.lines()
        .flat_map(|l| map(&serde_json::from_str::<Value>(l).unwrap()))
        .collect()
}

fn text(events: &[ChatEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            ChatEvent::TextDelta(d) => Some(d.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_plain_answer_streams_thinking_then_text_and_settles() {
    let events = replay("plain");
    let first_text = events
        .iter()
        .position(|e| matches!(e, ChatEvent::TextDelta(_)))
        .unwrap();
    let last_thinking = events
        .iter()
        .rposition(|e| matches!(e, ChatEvent::ThinkingDelta(_)))
        .unwrap();
    assert!(
        last_thinking < first_text,
        "thinking streams before the answer"
    );
    let done: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            ChatEvent::TextDone(t) => Some(t.clone()),
            _ => None,
        })
        .collect();
    // The deltas add up to the block's authoritative content.
    assert_eq!(done, [text(&events)]);
    assert_eq!(events.last(), Some(&ChatEvent::Finished { stopped: false }));
    // Responses, user and system messages are not chat output.
    assert!(!events.iter().any(|e| matches!(e, ChatEvent::Error { .. })));
}

#[test]
fn a_tool_call_and_its_result_come_between_the_turns() {
    let events = replay("tool");
    let call = events
        .iter()
        .position(|e| matches!(e, ChatEvent::ToolCall { .. }))
        .unwrap();
    let result = events
        .iter()
        .position(|e| matches!(e, ChatEvent::ToolResult { .. }))
        .unwrap();
    let ChatEvent::ToolCall {
        id,
        name,
        args_json,
    } = &events[call]
    else {
        unreachable!()
    };
    assert_eq!(name, "read");
    assert_eq!(
        serde_json::from_str::<Value>(args_json).unwrap(),
        json!({"path": "note.txt"})
    );
    assert_eq!(
        events[result],
        ChatEvent::ToolResult {
            id: id.clone(),
            text: "The answer is 42.\n".into(),
            is_error: false
        }
    );
    assert!(
        call < result
            && result
                < events
                    .iter()
                    .position(|e| matches!(e, ChatEvent::TextDelta(_)))
                    .unwrap()
    );
    assert_eq!(text(&events), "\n\nThe answer is **42**.");
}

#[test]
fn a_failed_request_an_abort_and_a_tool_error_map_to_their_events() {
    let failed = json!({"type": "message_end", "message": {"role": "assistant", "content": [], "stopReason": "error", "errorMessage": "429 Too Many Requests"}});
    assert_eq!(
        map(&failed),
        [ChatEvent::Error {
            message: "429 Too Many Requests".into()
        }]
    );
    assert_eq!(
        map(&json!({"type": "agent_settled", "aborted": true})),
        [ChatEvent::Finished { stopped: true }]
    );
    let tool = json!({"type": "tool_execution_end", "toolCallId": "c1", "result": {"content": [{"type": "text", "text": "no such file"}]}, "isError": true});
    assert_eq!(
        map(&tool),
        [ChatEvent::ToolResult {
            id: "c1".into(),
            text: "no such file".into(),
            is_error: true
        }]
    );
    assert!(map(&json!({"type": "turn_start"})).is_empty());
}

#[test]
fn a_run_starts_takes_in_the_users_messages_and_reports_its_queue() {
    let events = replay("plain");
    assert_eq!(events[0], ChatEvent::Started);
    assert_eq!(
        events[1],
        ChatEvent::UserMessage("In two short sentences: what is a pull request?".into())
    );
    let queue = json!({"type": "queue_update", "steering": ["Also say bye."], "followUp": []});
    assert_eq!(
        map(&queue),
        [ChatEvent::Queue {
            steering: vec!["Also say bye.".into()],
            follow_up: vec![]
        }]
    );
}

#[test]
fn a_saved_conversation_reads_as_turns_with_tool_results_inside_the_reply() {
    use anvil_core::ai::pi_events::transcript;
    // pi's get_messages for the recorded tool run: the final agent_end carries the same messages.
    let text = std::fs::read_to_string(format!(
        "{}/tests/data/pi/tool.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let end: Value = text
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|r| r["type"] == "agent_end")
        .unwrap();
    let turns = transcript(&end["messages"]);
    // Two steps: the tool call, then the answer after its result.
    assert_eq!(turns.len(), 3, "{turns:#?}");
    assert!(turns[0].user && turns[0].text == "Read note.txt and tell me the answer in it.");
    assert!(
        !turns[2].user && turns[2].text == "\n\nThe answer is **42**." && turns[2].tools.is_empty()
    );
    let reply = &turns[1];
    assert!(!reply.user && !reply.thinking.is_empty());
    assert_eq!(reply.tools.len(), 1);
    assert_eq!(reply.tools[0].name, "read");
    assert_eq!(
        reply.tools[0].result.as_deref(),
        Some("The answer is 42.\n")
    );
    let failed = json!([{"role": "user", "content": "hi"}, {"role": "assistant", "content": [], "stopReason": "error", "errorMessage": "429"}]);
    assert_eq!(transcript(&failed)[1].error.as_deref(), Some("429"));
}
