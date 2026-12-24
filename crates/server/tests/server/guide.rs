//! G7: guides against the mock Forgejo and the fake pi (`tests/fake-pi/fake-pi.mjs` with scripted answers).

use crate::support;
use crate::syntax_scope_fixture as fixture;

use std::path::{Path, PathBuf};
use std::time::Duration;

use anvil_core::ai::guide_options::GuideOptions;
use anvil_server::ai::agent::{Agent, PiConfig};
use anvil_server::ai::guide::Guides;
use anvil_server::proto::anvil::v1::{WatchGuideResponse, watch_guide_response::State};
use serde_json::{Value, json};
use support::*;

const NOW: i64 = 1_795_000_000_000;
const FAKE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fake-pi/fake-pi.mjs"
);
const MODELS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fake-pi/models.json"
);

fn lines(text: &str) -> Vec<String> {
    text.lines().map(String::from).collect()
}

fn file_diff(path: &str, before: &str, after: &str) -> String {
    format!(
        "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n{}\n",
        fixture::patch_of(&lines(before), &lines(after), true)
    )
}

const FMT_BEFORE: &str = "export function sum(a: number, b: number) {\n  return a+b;\n}\n";
const FMT_AFTER: &str = "export function sum(a: number, b: number) {\n  return a + b;\n}\n";
const MAIN_BEFORE: &str = "export function retry() {\n  return 1;\n}\n";
const MAIN_AFTER: &str = "export function retry() {\n  return 3;\n}\n";
const TEST_AFTER: &str = "test('retries', () => expect(retry()).toBe(3));\n";

async fn forge_with_pr(head: &str) -> (String, Shared) {
    let (base, forge) = start().await;
    {
        let mut f = forge.lock().unwrap();
        let mut p = pr(&base, "o/r", 1, "ana", "2026-11-16T10:00:00Z", head);
        p["merge_base"] = json!("mb");
        p["title"] = json!("Retry three times");
        f.prs = vec![p];
        f.search.insert("review_requested", vec![key("o/r", 1)]);
        f.diffs.insert(
            key("o/r", 1),
            file_diff("src/main.ts", MAIN_BEFORE, MAIN_AFTER)
                + &file_diff("src/fmt.ts", FMT_BEFORE, FMT_AFTER)
                + &file_diff("src/main.test.ts", "", TEST_AFTER)
                + &file_diff("Cargo.lock", "a = 1\n", "a = 2\n"),
        );
        for (path, text) in [
            ("src/main.ts", MAIN_AFTER),
            ("src/fmt.ts", FMT_AFTER),
            ("src/main.test.ts", TEST_AFTER),
        ] {
            f.files.insert(format!("{head}:{path}"), text.into());
        }
    }
    (base, forge)
}

struct Setup {
    a: Anvil,
    guides: Guides,
    forge: Shared,
    replies: PathBuf,
    prompts: PathBuf,
    argv: PathBuf,
    /// The fake pi, for a fresh `Guides` (a restart) that writes with it.
    agent: Agent,
    _dir: tempfile::TempDir,
}

/// Anvil signed in to the mock Forgejo, with guides written by the fake pi answering `replies` in order.
async fn setup(replies: &[String], env: &[(&str, &str)]) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let (forge_url, forge) = forge_with_pr("h1").await;
    let (now, _) = clock(NOW);
    let a = anvil(&dir.path().join("a.db"), now).await;
    a.sign_in(&forge_url).await;
    a.snapshot(|s| idle(s) && s["login"] == LOGIN).await;
    let replies_file = dir.path().join("replies.txt");
    std::fs::write(&replies_file, replies.join("\n=====\n")).unwrap();
    let agent_dir = dir.path().join("pi");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::copy(MODELS, agent_dir.join("models.json")).unwrap();
    let path = |p: &Path| p.display().to_string();
    let mut vars = vec![
        ("FAKE_PI_REPLIES".to_string(), path(&replies_file)),
        (
            "FAKE_PI_REPLIES_N".to_string(),
            path(&dir.path().join("replies.n")),
        ),
        (
            "FAKE_PI_PROMPTS".to_string(),
            path(&dir.path().join("prompts.jsonl")),
        ),
        (
            "FAKE_PI_LOG".to_string(),
            path(&dir.path().join("argv.jsonl")),
        ),
    ];
    vars.extend(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let agent = a.actors.agent.with_config(PiConfig {
        bin: FAKE.into(),
        agent_dir,
        env: vars,
        timeout: Duration::from_secs(5),
    });
    let guides = a.actors.guides.with_agent(agent.clone());
    Setup {
        a,
        guides,
        agent,
        forge,
        replies: replies_file,
        prompts: dir.path().join("prompts.jsonl"),
        argv: dir.path().join("argv.jsonl"),
        _dir: dir,
    }
}

fn options() -> GuideOptions {
    GuideOptions::normalize(&json!({"model": "local/fast", "thinking": "low"}))
}

/// Options with pictures turned on (they are off by default).
fn with_pictures() -> GuideOptions {
    GuideOptions::normalize(
        &json!({"model": "local/fast", "thinking": "low", "drawPictures": true}),
    )
}

fn answer(guide: Value) -> String {
    format!("Here it is.\n<anvil-guide:{{NONCE}}>\n{guide}\n</anvil-guide:{{NONCE}}>")
}

fn good() -> String {
    answer(json!({
        "title": "Retry three times",
        "intent": "Uploads retry instead of failing once.",
        "sections": [
            {"title": "Retry count", "overview": "`retry` now returns **3**.", "diffs": [{"file": "src/main.ts", "summary": "Three tries."}]},
            {"title": "Housekeeping", "overview": "Formatting.", "diffs": [{"file": "src/fmt.ts"}, {"file": "not/changed.ts"}]}
        ],
        "unplacedFiles": []
    }))
}

/// Waits for a state that is not "writing".
async fn settled(guides: &Guides) -> WatchGuideResponse {
    let mut rx = guides.watch("o/r", 1).await.unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let s = rx.borrow_and_update().clone();
            if !matches!(s.state, Some(State::Writing(_))) {
                return s;
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .expect("the guide settles")
}

fn read_lines(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[tokio::test]
async fn a_guide_is_written_stored_and_reread_with_everything_placed() {
    let s = setup(&[good()], &[]).await;
    s.guides.generate("o/r", 1, options()).await.unwrap();
    let state = settled(&s.guides).await;
    assert!(state.state.is_none(), "{:?}", state.state);
    let g = state.guide.as_option().unwrap();
    assert_eq!(g.title, "Retry three times");
    let titles: Vec<&str> = g.sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(titles, ["Retry count", "Housekeeping"]);
    assert!(
        g.sections[0].overview_html.contains("<strong>3</strong>"),
        "{}",
        g.sections[0].overview_html
    );
    assert_eq!(g.sections[0].files[0].summary, "Three tries.");
    // The fabricated path went nowhere; every changed file is in a section or in Everything else, with why.
    let unplaced: Vec<(&str, &str)> = g
        .unplaced
        .iter()
        .map(|u| (u.path.as_str(), u.reason.as_str()))
        .collect();
    assert_eq!(
        unplaced,
        [
            ("src/main.test.ts", "Not placed in a section"),
            ("Cargo.lock", "Known lockfile: Cargo.lock")
        ],
        "generated files are filtered out by default"
    );
    assert!(!g.stale);
    // pi's session is kept, so what pi did can be read again.
    assert!(g.chat_id.starts_with("guide-o-r-1-"), "{}", g.chat_id);
    let session = s
        ._dir
        .path()
        .join(format!("pi/sessions/{}.jsonl", g.chat_id));
    assert!(session.exists(), "{}", session.display());

    // The prompt: the test file is in (tests are included by default), the lock file is not, and the respaced
    // (space-only) hunk is left out as noise.
    let prompt = read_lines(&s.prompts)[0]["prompt"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(prompt.contains("- src/main.test.ts (+1/-1)"), "{prompt}");
    assert!(!prompt.contains("Cargo.lock"));
    assert!(
        prompt.contains("- src/fmt.ts:2 (whitespace only)"),
        "{prompt}"
    );
    assert!(!prompt.contains("return a + b"));
    assert!(g.left_out.iter().any(|l| l.label == "src/fmt.ts:2"));
    // pi ran isolated with only its read-only tools, on a saved session the page can watch.
    let argv = read_lines(&s.argv)[0]["argv"].clone();
    for flag in ["--session-id", "--no-tools", "--no-extensions"] {
        assert!(
            argv.as_array().unwrap().contains(&json!(flag)),
            "{flag} in {argv}"
        );
    }

    // Reviewed persists, and a fresh Anvil on the same database reads the guide back.
    s.guides.set_reviewed("o/r", 1, 1, true).await.unwrap();
    assert!(
        s.guides.set_reviewed("o/r", 1, 2, true).await.is_err(),
        "a section past the guide's end is refused"
    );
    let (reread, _tree) = Guides::start(
        anvil_server::open_db(&s._dir.path().join("a.db"))
            .await
            .unwrap(),
        Agent::new(PiConfig::new(s._dir.path())),
        s.a.actors.pr.clone(),
    )
    .await
    .unwrap();
    let again = settled(&reread).await;
    let g = again.guide.as_option().unwrap();
    assert_eq!(
        g.sections.iter().map(|s| s.reviewed).collect::<Vec<_>>(),
        [false, true]
    );
}

#[tokio::test]
async fn an_unreadable_answer_is_retried_once_then_fails_with_what_pi_said() {
    let s = setup(&["no block at all".into(), good()], &[]).await;
    s.guides.generate("o/r", 1, options()).await.unwrap();
    let state = settled(&s.guides).await;
    assert!(
        state.state.is_none(),
        "the retry's good answer is used: {:?}",
        state.state
    );
    let prompts = read_lines(&s.prompts);
    assert_eq!(prompts.len(), 2);
    assert!(
        prompts[1]["prompt"]
            .as_str()
            .unwrap()
            .contains("Your previous response was not valid JSON (no complete guide block)")
    );

    std::fs::write(&s.replies, "nothing\n=====\nstill nothing").unwrap();
    std::fs::remove_file(s.replies.with_file_name("replies.n")).unwrap();
    s.guides.generate("o/r", 1, options()).await.unwrap();
    let state = settled(&s.guides).await;
    let Some(State::Failed(f)) = state.state else {
        panic!("{:?}", state.state)
    };
    assert!(f.message.contains("not a readable guide"), "{}", f.message);
    assert_eq!(f.answer, "still nothing");
    // The session that tried is named, so the page can show what pi did.
    assert!(f.chat_id.starts_with("guide-o-r-1-"), "{}", f.chat_id);
    assert_eq!(f.model, "local/fast");
    assert_eq!(
        state.guide.as_option().unwrap().title,
        "Retry three times",
        "the last guide stays"
    );
}

#[tokio::test]
async fn a_guide_naming_only_outside_files_fails_and_says_so() {
    let outside = answer(json!({"title": "t", "intent": "", "sections": [
        {"title": "S", "overview": "o", "diffs": [{"file": "elsewhere.rs"}]}
    ], "unplacedFiles": []}));
    let s = setup(&[outside], &[]).await;
    s.guides.generate("o/r", 1, options()).await.unwrap();
    let Some(State::Failed(f)) = settled(&s.guides).await.state else {
        panic!()
    };
    assert!(
        f.message.contains("outside this pull request"),
        "{}",
        f.message
    );
}

#[tokio::test]
async fn cancel_ends_pi_and_keeps_no_writing_state() {
    let s = setup(&[good()], &[("FAKE_PI_DELAY_MS", "2000")]).await;
    s.guides.generate("o/r", 1, options()).await.unwrap();
    // Wait for pi to start, then cancel.
    for _ in 0..100 {
        if !read_lines(&s.argv).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let pid = read_lines(&s.argv)[0]["pid"].as_u64().unwrap();
    assert!(
        s.guides.generate("o/r", 1, options()).await.is_err(),
        "one guide at a time"
    );
    s.guides.cancel("o/r", 1).await.unwrap();
    let state = settled(&s.guides).await;
    assert!(state.state.is_none() && state.guide.as_option().is_none());
    for _ in 0..50 {
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .unwrap()
            .success();
        if !alive {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("pi {pid} still runs after Cancel");
}

#[tokio::test]
async fn a_pr_too_large_for_the_model_is_refused_before_pi_starts() {
    let s = setup(&[good()], &[]).await;
    // local/plain states a 1,000-token window with 900 for its answer.
    let mut o = options();
    o.model = "local/plain".into();
    o.thinking = "off".into();
    s.guides.generate("o/r", 1, o).await.unwrap();
    let Some(State::TooLarge(t)) = settled(&s.guides).await.state else {
        panic!()
    };
    assert_eq!(t.limit, 100);
    assert!(t.prompt_tokens > 100);
    assert!(read_lines(&s.argv).is_empty(), "pi never started");
    let setup = s.guides.setup("o/r", 1).await.unwrap();
    let plain = setup
        .models
        .iter()
        .find(|m| m.model.as_option().unwrap().id == "local/plain")
        .unwrap();
    assert!(
        plain.too_large.contains("this model takes 100"),
        "{}",
        plain.too_large
    );
    assert_eq!(
        setup.options.as_option().unwrap().model,
        "local/plain",
        "the last options are the next default"
    );
}

#[tokio::test]
async fn a_guide_is_stale_once_the_head_moves() {
    let s = setup(&[good()], &[]).await;
    s.guides.generate("o/r", 1, options()).await.unwrap();
    settled(&s.guides).await;
    assert!(!settled(&s.guides).await.guide.as_option().unwrap().stale);
    {
        let mut f = s.forge.lock().unwrap();
        f.prs[0]["head"]["sha"] = json!("h2");
    }
    // The same Anvil, its guide already watched: opening the tab again checks the head.
    assert!(settled(&s.guides).await.guide.as_option().unwrap().stale);
    let (fresh, _tree) = Guides::start(
        anvil_server::open_db(&s._dir.path().join("a.db"))
            .await
            .unwrap(),
        Agent::new(PiConfig::new(s._dir.path())),
        s.a.actors.pr.clone(),
    )
    .await
    .unwrap();
    assert!(settled(&fresh).await.guide.as_option().unwrap().stale);
}

/// G8: a guide whose first section plans a picture.
fn planned() -> String {
    answer(json!({
        "title": "Retry three times",
        "intent": "Uploads retry instead of failing once.",
        "sections": [
            {"title": "Retry count", "overview": "`retry` now returns **3**.", "diffs": [{"file": "src/main.ts"}],
             "diagramBrief": {"question": "Why three?", "takeaway": "The third try is the last."}},
            {"title": "Housekeeping", "overview": "Formatting.", "diffs": [{"file": "src/fmt.ts"}]}
        ],
        "unplacedFiles": []
    }))
}

fn marked(v: Value) -> String {
    format!("<anvil-picture:{{NONCE}}>\n{v}\n</anvil-picture:{{NONCE}}>")
}

fn sample_picture() -> Value {
    let path = format!(
        "{}/../../tests/fixtures/illustration-generated.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    all.as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "queue")
        .unwrap()["slide"]["svgIllustration"]
        .clone()
}

/// Waits until the section's picture is no longer being drawn.
async fn picture_of(guides: &Guides, section: usize) -> anvil_server::proto::anvil::v1::Picture {
    let mut rx = guides.watch("o/r", 1).await.unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let p = rx
                .borrow_and_update()
                .guide
                .as_option()
                .and_then(|g| g.sections[section].picture.as_option().cloned());
            if let Some(p) = p
                && !matches!(
                    p.state,
                    Some(anvil_server::proto::anvil::v1::picture::State::Drawing(_))
                )
            {
                return p;
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .expect("the picture settles")
}

#[tokio::test]
async fn a_planned_picture_is_drawn_checked_critiqued_with_its_frames_and_kept_until_the_guide_is_rewritten()
 {
    use anvil_server::proto::anvil::v1::picture::State as P;
    let s = setup(
        &[
            planned(),
            marked(json!({"svgIllustration": sample_picture()})),
            marked(json!({"verdict": "accept", "findings": []})),
            good(),
        ],
        &[],
    )
    .await;
    s.guides.generate("o/r", 1, with_pictures()).await.unwrap();
    let state = settled(&s.guides).await;
    let g = state.guide.as_option().unwrap();
    assert!(
        g.sections[1].picture.as_option().is_none(),
        "no brief, no picture"
    );
    let Some(P::Ready(ready)) = picture_of(&s.guides, 0).await.state else {
        panic!("not drawn")
    };
    assert_eq!(ready.scenarios.len(), 2);
    assert!(ready.scenarios[0].frames[0].svg.starts_with("<svg"));
    // The writer read the section's patch; the critic saw the drawn frames.
    let prompts = read_lines(&s.prompts);
    let texts: Vec<&str> = prompts
        .iter()
        .filter_map(|p| p["prompt"].as_str())
        .collect();
    assert!(texts[1].contains("Why three?") && texts[1].contains("diff --git a/src/main.ts"));
    assert!(prompts.iter().any(|p| p["images"] == 1), "{prompts:?}");
    // Kept with the PR: a fresh read from the database has it.
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM guide_pictures WHERE pr = 'o/r#1'")
        .fetch_one(&s.a.actors.pool)
        .await
        .unwrap();
    assert_eq!(stored, 1);
    // A new guide replaces it.
    s.guides.generate("o/r", 1, with_pictures()).await.unwrap();
    settled(&s.guides).await;
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM guide_pictures WHERE pr = 'o/r#1'")
        .fetch_one(&s.a.actors.pool)
        .await
        .unwrap();
    assert_eq!(stored, 0);
}

#[tokio::test]
async fn with_pictures_off_the_guide_plans_none_and_no_picture_is_drawn() {
    let s = setup(&[planned()], &[]).await;
    let mut options = options();
    options.draw_pictures = false;
    s.guides.generate("o/r", 1, options).await.unwrap();
    let state = settled(&s.guides).await;
    assert!(
        state.guide.as_option().unwrap().sections[0]
            .picture
            .as_option()
            .is_none()
    );
    let prompts = read_lines(&s.prompts);
    assert_eq!(prompts.len(), 1);
    assert!(
        !prompts[0]["prompt"]
            .as_str()
            .unwrap()
            .contains("diagramBrief")
    );
}

#[tokio::test]
async fn pictures_are_drawn_one_after_another_in_section_order() {
    let two = answer(json!({
        "title": "Retry three times",
        "intent": "Uploads retry.",
        "sections": [
            {"title": "Retry count", "overview": "Three.", "diffs": [{"file": "src/main.ts"}],
             "diagramBrief": {"question": "First?", "takeaway": "One."}},
            {"title": "Housekeeping", "overview": "Formatting.", "diffs": [{"file": "src/fmt.ts"}],
             "diagramBrief": {"question": "Second?", "takeaway": "Two."}}
        ],
        "unplacedFiles": []
    }));
    let pic = marked(json!({"svgIllustration": sample_picture()}));
    let ok = marked(json!({"verdict": "accept", "findings": []}));
    let s = setup(&[two, pic.clone(), ok.clone(), pic, ok], &[]).await;
    s.guides.generate("o/r", 1, with_pictures()).await.unwrap();
    settled(&s.guides).await;
    picture_of(&s.guides, 1).await;
    let prompts = read_lines(&s.prompts);
    let order: Vec<&str> = prompts
        .iter()
        .filter_map(|p| p["prompt"].as_str())
        .skip(1)
        .map(|p| {
            if p.starts_with("{\"illustration\"") {
                "critic"
            } else if p.contains("First?") {
                "writer 1"
            } else {
                "writer 2"
            }
        })
        .collect();
    assert_eq!(order, ["writer 1", "critic", "writer 2", "critic"]);
}

#[tokio::test]
async fn a_failed_regenerate_leaves_no_picture_drawing_forever() {
    use anvil_server::proto::anvil::v1::picture::State as P;
    // Slow replies keep the first picture's writer running while the guide is generated again; its answers are
    // unreadable twice, so the new guide fails and the old one stays on the page.
    let s = setup(
        &[
            planned(),
            marked(json!({"svgIllustration": sample_picture()})),
            "not json".into(),
            "still not".into(),
            marked(json!({"svgIllustration": sample_picture()})),
            marked(json!({"verdict": "accept", "findings": []})),
        ],
        &[("FAKE_PI_DELAY_MS", "300")],
    )
    .await;
    s.guides.generate("o/r", 1, with_pictures()).await.unwrap();
    let state = settled(&s.guides).await;
    let drawing = |g: &WatchGuideResponse| {
        matches!(
            g.guide
                .as_option()
                .and_then(|g| g.sections[0].picture.as_option())
                .and_then(|p| p.state.as_ref()),
            Some(P::Drawing(_))
        )
    };
    assert!(drawing(&state), "the picture is being drawn");
    // The fake hands out its answers in order as prompts arrive: wait until the picture's writer has taken the second,
    // or the new guide could take it (a picture, read as a guide) and succeed (bug 01d2612e).
    let taken = s.replies.with_file_name("replies.n");
    tokio::time::timeout(Duration::from_secs(20), async {
        while std::fs::read_to_string(&taken)
            .ok()
            .and_then(|n| n.trim().parse::<u32>().ok())
            < Some(2)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the picture's writer asked");
    s.guides.generate("o/r", 1, with_pictures()).await.unwrap();
    let state = settled(&s.guides).await;
    assert!(
        matches!(state.state, Some(State::Failed(_))),
        "{:?}",
        state.state
    );
    assert_eq!(
        state.guide.as_option().unwrap().sections[0]
            .picture
            .as_option()
            .and_then(|p| p.state.clone()),
        Some(P::Omitted("Drawing stopped before it finished.".into()))
    );
    // The failed regenerate does not block Draw again for the guide still showing.
    s.guides.draw_again("o/r", 1).await.unwrap();
    let Some(P::Ready(_)) = picture_of(&s.guides, 0).await.state else {
        panic!("not drawn again")
    };
}

/// A picture whose drawing never finished (Anvil stopped mid-drawing: nothing stored) shows as stopped after a restart,
/// and Draw again draws it, only it, through the same pipeline. With nothing left, Draw again is refused.
#[tokio::test]
async fn a_picture_stopped_by_a_restart_is_drawn_again_on_request() {
    use anvil_server::proto::anvil::v1::picture::State as P;
    let pic = marked(json!({"svgIllustration": sample_picture()}));
    let ok = marked(json!({"verdict": "accept", "findings": []}));
    let s = setup(&[planned(), pic.clone(), ok.clone(), pic, ok], &[]).await;
    s.guides.generate("o/r", 1, with_pictures()).await.unwrap();
    settled(&s.guides).await;
    picture_of(&s.guides, 0).await;
    // As if Anvil had stopped before the picture was saved, then started again.
    sqlx::query("DELETE FROM guide_pictures WHERE pr = 'o/r#1'")
        .execute(&s.a.actors.pool)
        .await
        .unwrap();
    let (restarted, _tree) = Guides::start(
        s.a.actors.pool.clone(),
        s.agent.clone(),
        s.a.actors.pr.clone(),
    )
    .await
    .unwrap();
    let stopped = picture_of(&restarted, 0).await;
    assert!(stopped.stopped, "{stopped:?}");
    assert!(
        settled(&restarted)
            .await
            .guide
            .as_option()
            .unwrap()
            .sections[1]
            .picture
            .as_option()
            .is_none(),
        "no brief, nothing to draw"
    );

    // Two clicks at once: one draws, the other is refused (no second drawing out of Stop's reach).
    let (a, b) = tokio::join!(
        restarted.draw_again("o/r", 1),
        restarted.draw_again("o/r", 1)
    );
    assert!(a.is_ok() != b.is_ok(), "{a:?} {b:?}");
    let Some(P::Ready(_)) = picture_of(&restarted, 0).await.state else {
        panic!("not drawn again")
    };
    let writers = read_lines(&s.prompts)
        .iter()
        .filter(|p| {
            p["prompt"]
                .as_str()
                .is_some_and(|t| t.contains("Why three?"))
        })
        .count();
    assert_eq!(writers, 2, "the first drawing, then the one drawn again");
    let refused = restarted.draw_again("o/r", 1).await.unwrap_err();
    assert!(
        format!("{refused:?}").contains("No picture is left"),
        "nothing left to draw"
    );
}

/// A secret-looking value, built at run time so no scanner flags this file.
fn secret() -> String {
    ["AK", "IA", &"Q".repeat(16)].concat()
}

/// The PR also adds a `.env` and puts a key in a source file.
fn add_secrets(s: &Setup) {
    s.forge
        .lock()
        .unwrap()
        .diffs
        .get_mut(&key("o/r", 1))
        .unwrap()
        .push_str(
            &(file_diff(".env", "", "PASSWORD=hunter2\n").replacen(
                "index",
                "new file mode 100644\nindex",
                1,
            ) + &file_diff("src/key.ts", "a\n", &format!("{}\n", secret()))),
        );
}

fn assert_no_secret(s: &Setup) {
    let sent = std::fs::read_to_string(&s.prompts).unwrap();
    assert!(sent.contains("src/main.ts"), "the code is sent: {sent}");
    assert!(
        !sent.contains("hunter2") && !sent.contains(&secret()),
        "{sent}"
    );
}

#[tokio::test]
async fn a_forgejo_guide_never_sends_a_secret() {
    let s = setup(&[good()], &[]).await;
    add_secrets(&s);
    s.guides.generate("o/r", 1, options()).await.unwrap();
    let state = settled(&s.guides).await;
    assert!(state.state.is_none(), "{:?}", state.state);
    assert_no_secret(&s);
    let g = state.guide.as_option().unwrap();
    for (path, reason) in [
        (".env", "Secret-like file name (.env*)"),
        ("src/key.ts", "Has lines that look like an AWS access key"),
    ] {
        assert!(
            g.unplaced
                .iter()
                .any(|u| u.path == path && u.reason == reason),
            "{path}: {:?}",
            g.unplaced
        );
    }
}

/// A guide stored before remote PRs were screened can place a secret file in a section: its picture leaves it out.
#[tokio::test]
async fn a_picture_drawn_again_never_sends_a_secret() {
    let pic = marked(json!({"svgIllustration": sample_picture()}));
    let ok = marked(json!({"verdict": "accept", "findings": []}));
    let s = setup(&[planned(), pic.clone(), ok.clone(), pic, ok], &[]).await;
    add_secrets(&s);
    s.guides.generate("o/r", 1, with_pictures()).await.unwrap();
    settled(&s.guides).await;
    picture_of(&s.guides, 0).await;
    let pool = &s.a.actors.pool;
    let changed = sqlx::query(
        r#"UPDATE guides SET guide = replace(guide, '"src/main.ts"', '"src/key.ts"') WHERE pr = 'o/r#1'"#,
    )
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 1);
    sqlx::query("DELETE FROM guide_pictures WHERE pr = 'o/r#1'")
        .execute(pool)
        .await
        .unwrap();
    // A restart: the stored guide is read afresh.
    let (restarted, _tree) = Guides::start(pool.clone(), s.agent.clone(), s.a.actors.pr.clone())
        .await
        .unwrap();
    restarted.draw_again("o/r", 1).await.unwrap();
    picture_of(&restarted, 0).await;
    let sent = std::fs::read_to_string(&s.prompts).unwrap();
    assert!(sent.contains("diff --git a/src/key.ts"), "drawn: {sent}");
    assert_no_secret(&s);
}
