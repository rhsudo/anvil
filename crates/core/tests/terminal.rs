//! Terminal sessions (new: no donor module): the argv a session starts with, and when it wants the reader.

use anvil_core::local::terminal::{
    Activity, Draft, IDLE_MS, Kind, TypeOutcome, argv, attention, resume_argv, uuid_v4,
};

#[test]
fn an_agent_cli_gets_its_session_id_and_the_prompt_after_a_double_dash() {
    assert_eq!(
        argv(Kind::Claude, "", "", "/bin/zsh", "id-1", "  - fix it  ").unwrap(),
        ["claude", "--session-id", "id-1", "--", "- fix it"]
    );
    assert_eq!(
        argv(Kind::Pi, "", "", "", "id-2", "").unwrap(),
        ["pi", "--session-id", "id-2"]
    );
}

#[test]
fn a_settings_command_is_split_like_a_shell_line() {
    assert_eq!(
        argv(
            Kind::Claude,
            "'/opt/my tools/claude' --model opus",
            "",
            "",
            "x",
            ""
        )
        .unwrap(),
        [
            "/opt/my tools/claude",
            "--model",
            "opus",
            "--session-id",
            "x"
        ]
    );
    assert!(argv(Kind::Pi, "pi 'unclosed", "", "", "x", "").is_err());
}

#[test]
fn a_shell_session_is_the_login_shell_and_ignores_the_prompt() {
    assert_eq!(
        argv(Kind::Shell, "ignored", "", "/bin/zsh", "x", "ls").unwrap(),
        ["/bin/zsh", "-l"]
    );
    assert_eq!(
        argv(Kind::Shell, "", "", "", "x", "").unwrap(),
        ["/bin/sh", "-l"]
    );
}

#[test]
fn a_bell_wants_the_reader_until_seen() {
    let a = Activity {
        last_bell: Some(100),
        ..Default::default()
    };
    assert!(attention(Kind::Shell, a, 101));
    assert!(!attention(Kind::Shell, Activity { seen: 100, ..a }, 101));
}

#[test]
fn an_agent_that_answered_and_went_quiet_wants_the_reader() {
    let a = Activity {
        last_input: Some(1_000),
        last_output: Some(2_000),
        ..Default::default()
    };
    assert!(
        !attention(Kind::Claude, a, 2_000 + IDLE_MS - 1),
        "still within the idle time"
    );
    assert!(attention(Kind::Claude, a, 2_000 + IDLE_MS));
    assert!(attention(Kind::Pi, a, 2_000 + IDLE_MS));
    assert!(
        !attention(Kind::Shell, a, 2_000 + IDLE_MS),
        "a shell idles after every command"
    );
    assert!(
        !attention(Kind::Claude, Activity { seen: 2_500, ..a }, 2_000 + IDLE_MS),
        "seen after it went quiet"
    );
    let typed_last = Activity {
        last_input: Some(3_000),
        ..a
    };
    assert!(
        !attention(Kind::Claude, typed_last, 3_000 + IDLE_MS),
        "no answer yet"
    );
    assert!(
        !attention(Kind::Claude, Activity::default(), 99_999),
        "nothing typed"
    );
}

#[test]
fn a_uuid_has_the_version_4_shape() {
    let id = uuid_v4([0xff; 16]);
    assert_eq!(id, "ffffffff-ffff-4fff-bfff-ffffffffffff");
    assert_eq!(uuid_v4([0; 16]), "00000000-0000-4000-8000-000000000000");
}

#[test]
fn a_resume_reopens_the_conversation_by_its_id() {
    assert_eq!(
        resume_argv(Kind::Claude, "claude --model opus", "", "id-1", "").unwrap(),
        ["claude", "--model", "opus", "--resume", "id-1"]
    );
    assert_eq!(
        resume_argv(Kind::Pi, "", "", "id-2", "").unwrap(),
        ["pi", "--session-id", "id-2"]
    );
    assert!(resume_argv(Kind::Shell, "", "", "id-3", "").is_err());
    assert!(resume_argv(Kind::Claude, "", "", "", "").is_err());
}

#[test]
fn a_pi_resume_opens_the_saved_file() {
    let file = "/pi/sessions/--repo--/2026_id-2.jsonl";
    assert_eq!(
        resume_argv(Kind::Pi, "pi -x", "m", "id-2", file).unwrap(),
        ["pi", "-x", "--model", "m", "--session", file]
    );
    assert_eq!(
        resume_argv(Kind::Claude, "", "", "id-1", file).unwrap(),
        ["claude", "--resume", "id-1"]
    );
}

#[test]
fn typed_text_makes_the_prompt_unsent_and_a_bare_enter_clears_it() {
    let mut draft = Draft::default();
    assert!(!draft.unsent());
    draft.feed(b"half a message");
    assert!(draft.unsent());
    draft.feed(b"\r");
    assert!(!draft.unsent());
}

#[test]
fn ctrl_c_clears_and_esc_enter_is_a_newline() {
    let mut draft = Draft::default();
    draft.feed(b"draft");
    draft.feed(b"\x1b\r");
    assert!(draft.unsent(), "ESC CR is a newline, not a submit");
    draft.feed(b"more");
    draft.feed(b"\r");
    assert!(!draft.unsent());
    draft.feed(b"x");
    draft.feed(&[0x03]);
    assert!(!draft.unsent(), "Ctrl-C clears the prompt");
    // ESC and CR split across feeds still read as ESC CR.
    draft.feed(b"a\x1b");
    draft.feed(b"\r");
    assert!(draft.unsent());
}

#[test]
fn bracketed_paste_is_unsent_and_an_enter_inside_does_not_submit() {
    let mut draft = Draft::default();
    draft.feed(b"\x1b[200~one\r\ntwo\x1b[201~");
    assert!(draft.unsent());
    draft.feed(b"\r");
    assert!(!draft.unsent());
    // The paste start and end markers may be split across feeds.
    draft.feed(b"\x1b[20");
    draft.feed(b"0~hello\rworld");
    assert!(
        draft.unsent(),
        "paste content, including a CR, is unsent text"
    );
    draft.feed(b"\x1b[2");
    draft.feed(b"01~");
    assert!(
        draft.unsent(),
        "closing the paste leaves the text in the prompt"
    );
    draft.feed(b"\r");
    assert!(!draft.unsent());
}

#[test]
fn unknown_escape_and_control_sequences_keep_an_unsent_draft_unsent() {
    let mut draft = Draft::default();
    draft.feed(b"abc");
    draft.feed(b"\x1b[A\x1b[1;5C\x1bOP");
    assert!(
        draft.unsent(),
        "cursor keys never prove the prompt is empty"
    );
    draft.feed(&[0x15, 0x7f]);
    assert!(
        draft.unsent(),
        "Ctrl-U and Backspace never prove the prompt is empty"
    );
    draft.feed(b"\r");
    assert!(!draft.unsent());
}

/// ANVIL-387: `just update[Anvil] …`. A key can put text in the prompt that was never typed.
#[test]
fn a_key_that_fills_the_prompt_makes_it_unsent() {
    let filled = |writes: &[&[u8]]| {
        let mut draft = Draft::default();
        writes.iter().for_each(|w| draft.feed(w));
        draft.unsent()
    };
    // Up and Right, plain and in application mode; Tab; Ctrl+G, P, R, S, V, Y and _.
    for key in [
        "\x1b[A", "\x1b[C", "\x1bOA", "\x1bOC", "\t", "\x07", "\x10", "\x12", "\x13", "\x16",
        "\x19", "\x1f",
    ] {
        assert!(filled(&[key.as_bytes()]), "{key:?}");
        assert!(!filled(&[key.as_bytes(), b"\r"]), "{key:?}, then sent");
    }
    // Ctrl+L (the view sends it), Shift+Tab, Shift+Up, Down, a mouse report, focus in and out.
    for key in [
        "\x0c",
        "\x1b[Z",
        "\x1b[1;2A",
        "\x1b[B",
        "\x1b[<64;10;5M",
        "\x1b[I",
        "\x1b[O",
    ] {
        assert!(!filled(&[key.as_bytes()]), "{key:?}");
    }
    assert!(
        filled(&[b"one\\", b"\r"]),
        "a backslash, then Enter, is a new line"
    );
    assert!(!filled(&[b"one\\", b"\r", b"two", b"\r"]));
    // The Esc key, then typing: not a terminal's reply, which comes in one write.
    assert!(filled(&[b"\x1b", b"Please"]));
    assert!(!filled(&[b"\x1b", b"Please", b"\r"]));
}

#[test]
fn type_outcome_is_serialized_by_name() {
    for (outcome, name) in [
        (TypeOutcome::Typed, "typed"),
        (TypeOutcome::Waiting, "waiting"),
        (TypeOutcome::Gone, "gone"),
    ] {
        assert_eq!(
            serde_json::to_string(&outcome).unwrap(),
            format!("\"{name}\"")
        );
        assert_eq!(TypeOutcome::parse(name), Some(outcome));
        assert_eq!(outcome.as_str(), name);
    }
    assert_eq!(TypeOutcome::parse("other"), None);
}

#[test]
fn a_terminals_colour_replies_leave_the_prompt_empty() {
    let mut d = Draft::default();
    // pi's startup queries answered by the view: OSC 10/11 with BEL, OSC 4 with ST, a DCS reply, then a CSI one.
    d.feed(b"\x1b]10;rgb:ffff/ffff/ffff\x07\x1b]11;rgb:1e1e/1e1e/1e1e\x07");
    d.feed(b"\x1b]4;1;rgb:cdcd/0000/0000\x1b\\\x1bP1$r0m\x1b\\\x1b[?1;2c");
    assert!(!d.unsent(), "replies are not typing");
    // A reply split across two writes still ends where it should, and typing after it counts.
    d.feed(b"\x1b]11;rgb:1e1e");
    d.feed(b"/1e1e/1e1e\x07");
    assert!(!d.unsent());
    d.feed(b"hi");
    assert!(d.unsent());
}

#[test]
fn an_unterminated_string_reply_never_hides_typing() {
    let mut d = Draft::default();
    d.feed(b"\x1b]");
    d.feed(&vec![b'a'; 5000]);
    assert!(d.unsent(), "past its limit the bytes count as typed");
}
