//! Drawing a Guide section's picture (G8): the donor's writer → render check → critic → one repair loop
//! (`generateSlide`'s illustration path and `reviewIllustration` in `lib/illustration-review.ts`), as background model
//! calls through the model queue. Any failure leaves the section without a picture, with the reason, and its prose
//! as it was.
//!
//! Differences from the donor: the writer draws only the picture (the guide's prose is already written); each call
//! has its own time limit (the donor's 240 s budget covered the whole critique loop, but here a call may first wait
//! its turn in the model queue).

use std::future::Future;
use std::time::Duration;

use anvil_core::ai::guide::{extract_tagged, tagged};
use anvil_core::ai::illustration::{
    ILLUSTRATION_CRITIC_PROMPT, REPAIR_SYSTEM, Verdict, WRITER_SYSTEM, normalize, parse_critique,
    parse_object, retry_note,
};
use base64::Engine;
use serde_json::{Value, json};

use crate::ai::agent::{Agent, Priority, Quick};
use crate::ai::illustration_check::{Sheet, check};

/// The writer may take as long as a guide's section needs; a critique or a repair, the donor's 240 s.
const WRITE_LIMIT: Duration = Duration::from_secs(60 * 60);
const REVIEW_LIMIT: Duration = Duration::from_secs(60 * 60);

/// One model call: a system prompt, the content, and images (PNG) the model sees with it; the reply's JSON text.
pub trait Ask {
    fn ask(
        &self,
        system: &str,
        content: &str,
        images: &[Sheet],
        limit: Duration,
    ) -> impl Future<Output = Result<String, String>> + Send;
}

/// A section's picture: drawn and accepted, or why not.
pub type Drawn = Result<Value, String>;

/// Draws the picture for a section: `source` is what the writer and the critic both read (the section's prose and
/// patches), `brief` the planner's teaching contract.
pub async fn draw(model: &impl Ask, source: &str, brief: &Value) -> Drawn {
    let content = json!({"brief": brief, "source": source}).to_string();
    match attempt(model, source, &content).await {
        Ok(drawn) => drawn,
        // The donor's one retry, with what went wrong and the picture to repair.
        Err((problem, previous)) => {
            let extra = retry_note(&problem, previous.as_ref());
            match attempt(model, source, &format!("{content}{extra}")).await {
                Ok(drawn) => drawn,
                Err((problem, _)) => Err(problem),
            }
        }
    }
}

/// One writer attempt. `Err` asks for the retry: what was wrong, and the picture when there was one.
async fn attempt(
    model: &impl Ask,
    source: &str,
    content: &str,
) -> Result<Drawn, (String, Option<Value>)> {
    let reply = model
        .ask(&WRITER_SYSTEM, content, &[], WRITE_LIMIT)
        .await
        .map_err(|e| (e, None))?;
    let raw = parse_object(&reply)
        .map_err(|e| (format!("Writer JSON parse failed: {e}"), None))?
        .remove("svgIllustration")
        .unwrap_or(Value::Null);
    if raw.is_null() {
        return Ok(Err(
            "The writer found no picture that would help here.".into()
        ));
    }
    let Some(picture) = normalize(&raw) else {
        return Err((
            "Invalid SVG illustration: check plan, scenarios, frame fields and size limits".into(),
            None,
        ));
    };
    let sheets = check(&picture).map_err(|e| {
        (
            format!("Invalid SVG illustration: {e}"),
            Some(picture.clone()),
        )
    })?;
    Ok(review(model, picture, sheets, source).await)
}

/// `reviewIllustration`: the critic sees the drawn frames and accepts, asks for one repair, or omits. A repair is
/// checked and critiqued again; a second repair request omits. Anything unreadable omits: an unreviewed picture is
/// never shown.
pub async fn review(
    model: &impl Ask,
    mut picture: Value,
    mut sheets: Vec<Sheet>,
    source: &str,
) -> Drawn {
    for round in 0..2 {
        if sheets.is_empty() {
            return Err("No rendered frames for the visual review.".into());
        }
        let content = json!({"source": source, "illustration": picture}).to_string();
        let critique = parse_critique(
            &model
                .ask(&ILLUSTRATION_CRITIC_PROMPT, &content, &sheets, REVIEW_LIMIT)
                .await
                .map_err(|e| format!("The visual review failed: {e}"))?,
        )
        .map_err(|e| format!("The visual review was not readable: {e}"))?;
        match critique.verdict {
            Verdict::Accept => return Ok(picture),
            Verdict::Omit => {
                return Err(format!(
                    "The visual review left it out: {}",
                    critique.findings.join(" ")
                ));
            }
            Verdict::Repair if round == 1 => {
                return Err(format!(
                    "Still not right after one repair: {}",
                    critique.findings.join(" ")
                ));
            }
            Verdict::Repair => {}
        }
        let content =
            json!({"source": source, "illustration": picture, "findings": critique.findings})
                .to_string();
        let repaired = parse_object(
            &model
                .ask(&REPAIR_SYSTEM, &content, &sheets, REVIEW_LIMIT)
                .await
                .map_err(|e| format!("The repair failed: {e}"))?,
        )
        .map_err(|e| format!("The repair was not readable: {e}"))?;
        let candidate = repaired
            .get("svgIllustration")
            .and_then(normalize)
            .ok_or("The repair returned no valid picture.")?;
        sheets =
            check(&candidate).map_err(|e| format!("The repaired picture failed its check: {e}"))?;
        picture = candidate;
    }
    unreachable!("the second round returns")
}

/// The model calls through pi: isolated `quick` runs in the model queue's background line, each answer between
/// markers (as the guide's), with the contact sheets as images.
pub struct PiAsk {
    pub agent: Agent,
    pub model: String,
    pub thinking: String,
    /// How the model queue names these calls ("Pictures · owner/repo#12").
    pub call: crate::ai::agent::QueueCall,
}

impl Ask for PiAsk {
    async fn ask(
        &self,
        system: &str,
        content: &str,
        images: &[Sheet],
        limit: Duration,
    ) -> Result<String, String> {
        let nonce = crate::ai::guide::nonce();
        let (open, close) = tagged("anvil-picture", &nonce);
        let prompt = format!(
            "{content}\n\nReturn the JSON object between {open} and {close}, exactly once, as the last thing in your \
             reply."
        );
        let images = images
            .iter()
            .map(|png| {
                json!({"type": "image", "mimeType": "image/png",
                       "data": base64::engine::general_purpose::STANDARD.encode(png)})
            })
            .collect();
        let answer = self
            .agent
            .quick_run(Quick {
                prompt: &prompt,
                images,
                system,
                model: &self.model,
                thinking: &self.thinking,
                limit,
                call: self.call.clone(),
                priority: Priority::Background,
            })
            .await?;
        extract_tagged(&answer, "anvil-picture", &nonce)
            .ok_or_else(|| "no complete marked JSON block".to_string())
    }
}
