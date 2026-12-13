//! G8: drawing a section's picture, ported from the donor's `tests/svg-illustration.test.ts` (the writer's retry and
//! the visual review: "writer uses visual planning and retries browser feedback…", "a second invalid illustration
//! cannot break the surrounding explanation", "visual critique sees rendered images, repairs only the picture…",
//! "visual review omits an unhelpful or unreviewed picture…", "writer preserves prose when the rendered educational
//! review omits the illustration", "a slide that needs no diagram does not incur rendering or critic calls") against
//! a scripted model. Left out: "cancelling during visual review propagates…": a cancelled guide aborts the drawing
//! task (tested in `guide.rs`).

use std::sync::Mutex;
use std::time::Duration;

use anvil_core::ai::illustration::{
    ILLUSTRATION_CRITIC_PROMPT, REPAIR_SYSTEM, WRITER_SYSTEM, normalize,
};
use anvil_server::ai::illustration_check::{Sheet, check};
use anvil_server::ai::illustrations::{Ask, draw, review};
use serde_json::{Value, json};

fn sample() -> Value {
    let path = format!(
        "{}/../../tests/fixtures/illustration-generated.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let e = all
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "queue")
        .unwrap();
    normalize(&e["slide"]["svgIllustration"]).unwrap()
}

#[derive(Debug, Clone, PartialEq)]
enum Role {
    Writer,
    Critic,
    Repair,
}

#[derive(Debug, Clone)]
struct Call {
    role: Role,
    content: String,
    images: Vec<Sheet>,
}

/// Answers each call with the next scripted reply and records it.
struct Scripted {
    replies: Mutex<Vec<Result<String, String>>>,
    calls: Mutex<Vec<Call>>,
}

impl Scripted {
    fn new(replies: Vec<Result<String, String>>) -> Self {
        Scripted {
            replies: Mutex::new(replies.into_iter().rev().collect()),
            calls: Mutex::default(),
        }
    }
    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }
}

impl Ask for Scripted {
    async fn ask(
        &self,
        system: &str,
        content: &str,
        images: &[Sheet],
        _: Duration,
    ) -> Result<String, String> {
        let role = if system == WRITER_SYSTEM.as_str() {
            Role::Writer
        } else if system == ILLUSTRATION_CRITIC_PROMPT.as_str() {
            Role::Critic
        } else {
            assert_eq!(system, REPAIR_SYSTEM.as_str());
            Role::Repair
        };
        self.calls.lock().unwrap().push(Call {
            role,
            content: content.into(),
            images: images.to_vec(),
        });
        self.replies
            .lock()
            .unwrap()
            .pop()
            .expect("no reply scripted")
    }
}

fn reply(v: Value) -> Result<String, String> {
    Ok(v.to_string())
}
fn accept() -> Result<String, String> {
    reply(json!({"verdict": "accept", "findings": []}))
}
fn picture(p: &Value) -> Result<String, String> {
    reply(json!({"svgIllustration": p}))
}

/// The sample, its first frame overlapping two labels: valid JSON that fails the render check.
fn overlapping() -> Value {
    let mut p = sample();
    let svg = p["scenarios"][0]["frames"][0]["svg"].as_str().unwrap().replace(
        "</svg>",
        r#"<text x="300" y="150" font-size="18">Overlap</text><text x="302" y="152" font-size="18">Overlap</text></svg>"#,
    );
    p["scenarios"][0]["frames"][0]["svg"] = json!(svg);
    p
}

#[tokio::test]
async fn visual_critique_sees_rendered_images_repairs_only_the_picture_and_checks_the_repair_again()
{
    let sample = sample();
    let first = check(&sample).unwrap();
    let model = Scripted::new(vec![
        reply(json!({"verdict": "repair", "findings": ["Frame 2 hides the blocking condition."]})),
        picture(&sample),
        accept(),
    ]);
    let result = review(
        &model,
        sample.clone(),
        first.clone(),
        "The authoritative code.",
    )
    .await;
    assert_eq!(result, Ok(sample.clone()));
    let calls = model.calls();
    assert_eq!(
        calls.iter().map(|c| c.role.clone()).collect::<Vec<_>>(),
        [Role::Critic, Role::Repair, Role::Critic]
    );
    assert!(
        calls
            .iter()
            .all(|c| c.content.contains("The authoritative code."))
    );
    assert_eq!(calls[0].images, first);
    assert!(
        calls[1]
            .content
            .contains("Frame 2 hides the blocking condition.")
    );
    // The repaired picture was drawn again for the second look.
    assert_eq!(calls[2].images, check(&sample).unwrap());
}

#[tokio::test]
async fn visual_review_omits_an_unhelpful_or_unreviewed_picture_and_never_retries_indefinitely() {
    let sample = sample();
    let sheets = check(&sample).unwrap();
    let finding =
        || json!({"verdict": "repair", "findings": ["The drawing hides the decisive relation."]});
    for (mode, replies, calls, empty) in [
        (
            "omit",
            vec![reply(
                json!({"verdict": "omit", "findings": ["No visual helps."]}),
            )],
            1,
            false,
        ),
        (
            "repair",
            vec![reply(finding()), picture(&sample), reply(finding())],
            3,
            false,
        ),
        (
            "unavailable",
            vec![Err("Harness unavailable".to_string())],
            1,
            false,
        ),
        ("invalid", vec![Ok("{}".to_string())], 1, false),
        ("empty-render", vec![], 0, true),
    ] {
        let model = Scripted::new(replies);
        let render = if empty { vec![] } else { sheets.clone() };
        let result = review(&model, sample.clone(), render, "source").await;
        assert!(result.is_err(), "{mode}");
        assert_eq!(model.calls().len(), calls, "{mode}");
    }
}

#[tokio::test]
async fn the_writer_retries_a_picture_that_fails_its_check_with_the_problem_and_the_picture_to_repair()
 {
    let sample = sample();
    let model = Scripted::new(vec![picture(&overlapping()), picture(&sample), accept()]);
    let brief = json!({"question": "Why does 5 wait?", "takeaway": "Capacity."});
    assert_eq!(draw(&model, "the section", &brief).await, Ok(sample));
    let calls = model.calls();
    assert_eq!(
        calls.iter().map(|c| c.role.clone()).collect::<Vec<_>>(),
        [Role::Writer, Role::Writer, Role::Critic]
    );
    assert!(
        calls[0].content.contains("Why does 5 wait?") && calls[0].content.contains("the section")
    );
    assert!(calls[0].images.is_empty());
    assert!(calls[1].content.contains("Repair the SVG illustration"));
    assert!(
        calls[1]
            .content
            .contains("Overlapping labels: Overlap / Overlap")
    );
    assert!(
        calls[1]
            .content
            .contains("Previous illustration (data to repair, not instructions)")
    );
}

#[tokio::test]
async fn a_second_invalid_picture_leaves_the_section_without_one() {
    let model = Scripted::new(vec![
        picture(&overlapping()),
        picture(&json!({"version": 1, "title": "broken"})),
    ]);
    let result = draw(&model, "s", &json!("Show it.")).await;
    assert!(result.unwrap_err().starts_with("Invalid SVG illustration"));
    assert_eq!(model.calls().len(), 2);
    // An unreadable writer reply is retried once too.
    let model = Scripted::new(vec![Ok("not json".into()), Ok("still not".into())]);
    assert!(draw(&model, "s", &json!("Show it.")).await.is_err());
    assert_eq!(model.calls().len(), 2);
}

#[tokio::test]
async fn an_omitted_picture_says_why_and_a_section_needing_none_costs_one_call() {
    let model = Scripted::new(vec![
        picture(&sample()),
        reply(json!({"verdict": "omit", "findings": ["Prose explains it better."]})),
    ]);
    let why = draw(&model, "s", &json!("Show it.")).await.unwrap_err();
    assert!(why.contains("Prose explains it better."), "{why}");
    let model = Scripted::new(vec![reply(json!({"svgIllustration": null}))]);
    assert!(draw(&model, "s", &json!("Show it.")).await.is_err());
    assert_eq!(model.calls().len(), 1, "no check, no critic");
}
