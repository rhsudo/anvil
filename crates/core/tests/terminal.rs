//! Terminal sessions (new: no donor module): the argv a session starts with, and when it wants the reader.

use anvil_core::local::terminal::{Activity, IDLE_MS, Kind, argv, attention, resume_argv, uuid_v4};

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
        resume_argv(Kind::Claude, "claude --model opus", "", "id-1").unwrap(),
        ["claude", "--model", "opus", "--resume", "id-1"]
    );
    assert_eq!(
        resume_argv(Kind::Pi, "", "", "id-2").unwrap(),
        ["pi", "--session-id", "id-2"]
    );
    assert!(resume_argv(Kind::Shell, "", "", "id-3").is_err());
    assert!(resume_argv(Kind::Claude, "", "", "").is_err());
}
