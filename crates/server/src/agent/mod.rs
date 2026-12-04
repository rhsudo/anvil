//! AI sessions, driven by pi. The rest of Anvil talks to "a session", never to a pi process, and nothing assumes
//! every session speaks JSON: a future interactive terminal kind (a PTY shown in the page) slots in beside these.

pub mod gate;
pub mod pi;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use anvil_core::markdown::{Links, render};
pub use anvil_core::model_queue::{Priority, Snapshot};
use anvil_core::pi_events::{ChatEvent, Turn, map, transcript};
use anvil_core::provider_limits::THINKING_LEVELS;
use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast, watch};

use gate::{Gate, Permit};

pub use pi::{Pi, PiConfig, Profile};

/// The kinds of session Anvil runs. A future interactive terminal kind goes here; it is not built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionKind {
    /// A long-lived pi process per chat, on a saved session; restarted on it after a Stop or a restart.
    Chat,
    /// One isolated pi run that returns the final text.
    OneShot,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    /// `provider/id`, as pi's `--model` takes it.
    pub id: String,
    pub name: String,
    /// The thinking levels the model accepts, lowest first; `["off"]` without reasoning.
    pub thinking: Vec<String>,
    /// The context window and the longest answer, in tokens (`contextWindow`, `maxTokens`); 0 when not stated.
    pub context_window: u64,
    pub max_tokens: u64,
}

/// What a chat's stream carries: a pi event, with a finished text block rendered.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    Event(ChatEvent),
    TextHtml { text: String, html: String },
}

/// A saved turn, its reply rendered.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub turn: Turn,
    pub html: String,
}

struct Chat {
    model: String,
    thinking: String,
    /// What pi is told before the conversation (a local review's changes); pi's own prompt when none.
    system: Option<String>,
    profile: Profile,
    pi: Option<Pi>,
    /// Which start of pi is current, so an old process's exit cannot clear a newer one.
    start: u64,
    running: bool,
    /// Set by Stop, so the exit that follows reads as stopped rather than failed.
    stopping: Arc<AtomicBool>,
    /// Everything pi does in this chat, for every page watching it.
    out: broadcast::Sender<Out>,
    /// What pi sent since it last saved a message, for a page that starts watching mid-reply.
    replay: Arc<std::sync::Mutex<Replay>>,
    /// The model-queue slot of the turn in progress: held from the message that starts a turn until pi settles,
    /// errs or exits. While held, steering and follow-ups take no second slot.
    permit: Option<Permit>,
    /// How the model queue names this chat's turns.
    label: String,
}

/// The events of the message pi is writing (its saved messages come from `get_messages`), and a count of the saves, so a
/// watcher can tell whether one fell between reading the history and taking these.
#[derive(Default)]
struct Replay {
    events: Vec<Out>,
    saves: u64,
}

#[derive(Clone)]
pub struct Agent {
    config: PiConfig,
    chats: Arc<Mutex<HashMap<String, Arc<Mutex<Chat>>>>>,
    next: Arc<AtomicU64>,
    /// Every model call takes a slot for its model here first (G8): one at a time per model unless Settings says more.
    gate: Arc<Gate>,
}

/// One isolated run (`Agent::quick`): the prompt, images pi sees with it (`{type: "image", data, mimeType}`), and
/// how the model queue names it.
pub struct Quick<'a> {
    pub prompt: &'a str,
    pub images: Vec<Value>,
    pub system: &'a str,
    pub model: &'a str,
    pub thinking: &'a str,
    pub limit: Duration,
    pub label: &'a str,
    pub priority: Priority,
}

/// Sends a chat event to its watchers and keeps it for one that starts watching mid-reply.
fn emit(replay: &std::sync::Mutex<Replay>, out: &broadcast::Sender<Out>, o: Out) {
    let mut r = replay.lock().expect("replay");
    r.events.push(o.clone());
    let _ = out.send(o);
}

/// A chat reply rendered on its own: relative links stay as written (no PR to resolve them against).
fn html(text: &str) -> String {
    render(text, &Links::default(), 3)
}

/// The models in a pi `models.json` (`providers.<name>.models[]`). Keys and URLs are not read.
pub fn models_in(file: &Value) -> Vec<Model> {
    let mut out = vec![];
    for (provider, p) in file["providers"].as_object().into_iter().flatten() {
        for m in p["models"].as_array().into_iter().flatten() {
            let Some(id) = m["id"].as_str() else { continue };
            let levels = m["thinkingLevelMap"].as_object();
            let thinking = THINKING_LEVELS
                .iter()
                .filter(|l| match levels {
                    Some(map) => map.contains_key(**l),
                    // pi's default for a reasoning model without a map stops at high.
                    None => {
                        **l == "off" || (m["reasoning"] == true && !matches!(**l, "xhigh" | "max"))
                    }
                })
                .map(|l| l.to_string())
                .collect();
            out.push(Model {
                id: format!("{provider}/{id}"),
                name: m["name"].as_str().unwrap_or(id).to_string(),
                thinking,
                context_window: m["contextWindow"].as_u64().unwrap_or(0),
                max_tokens: m["maxTokens"].as_u64().unwrap_or(0),
            });
        }
    }
    out
}

/// A chat id goes into pi's arguments and a file name: letters, digits and dashes only.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

impl Agent {
    pub fn new(config: PiConfig) -> Self {
        Self {
            config,
            chats: Arc::default(),
            next: Arc::default(),
            gate: Gate::new(1),
        }
    }

    /// How many calls to each model may run at once (Settings › Calls at once per model; 0 means 1). Running calls finish.
    pub fn set_model_calls(&self, limit: u32) {
        self.gate.set_limit(limit);
    }

    /// The model queue: what runs and what waits, now and on each change.
    pub fn model_queue(&self) -> watch::Receiver<Snapshot> {
        self.gate.watch()
    }

    /// How the model queue names a chat's turns ("Guide · team/app#12").
    pub async fn set_label(&self, id: &str, label: &str) {
        if let Ok(chat) = self.chat(id).await {
            chat.lock().await.label = label.to_string();
        }
    }

    /// The models in the `models.json` pi reads (the user's, linked into Anvil's pi config dir).
    pub async fn models(&self) -> Result<Vec<Model>, String> {
        self.config.prepare()?;
        let none = || "pi has no models: add them in ~/.pi/agent/models.json".to_string();
        let text = std::fs::read_to_string(self.config.agent_dir.join("models.json"))
            .map_err(|_| none())?;
        let file: Value = serde_json::from_str(&text)
            .map_err(|e| format!("~/.pi/agent/models.json is not valid JSON: {e}"))?;
        let models = models_in(&file);
        if models.is_empty() {
            return Err(none());
        }
        Ok(models)
    }

    /// A model pi lists, and a thinking level it accepts (empty: its lowest). An unknown id fails loudly.
    async fn checked(&self, model: &str, thinking: &str) -> Result<(String, String), String> {
        let models = self.models().await?;
        let Some(m) = models.iter().find(|m| m.id == model) else {
            let listed: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
            return Err(format!(
                "pi has no model {model:?}; it lists {}",
                listed.join(", ")
            ));
        };
        let thinking = if thinking.is_empty() {
            m.thinking[0].clone()
        } else {
            thinking.to_string()
        };
        if !m.thinking.contains(&thinking) {
            return Err(format!("{model} has no thinking level {thinking:?}"));
        }
        Ok((m.id.clone(), thinking))
    }

    /// A new chat, or one reopened by id: pi continues its saved session (`--session-id`) when it starts.
    pub async fn open_chat(&self, id: &str, model: &str, thinking: &str) -> Result<String, String> {
        self.open_chat_with(id, model, thinking, None).await
    }

    /// Whether the chat is open in this process (its pi may or may not be running).
    pub async fn is_open(&self, id: &str) -> bool {
        self.chats.lock().await.contains_key(id)
    }

    /// As `open_chat`, with a system prompt pi gets each time it starts. A chat already open keeps its own.
    pub async fn open_chat_with(
        &self,
        id: &str,
        model: &str,
        thinking: &str,
        system: Option<String>,
    ) -> Result<String, String> {
        self.open_chat_in(id, model, thinking, system, Profile::Isolated)
            .await
    }

    /// As `open_chat_with`, under a pi profile (an AI review runs in a checkout).
    pub async fn open_chat_in(
        &self,
        id: &str,
        model: &str,
        thinking: &str,
        system: Option<String>,
        profile: Profile,
    ) -> Result<String, String> {
        if !id.is_empty() && !valid_id(id) {
            return Err(format!("not a chat id: {id:?}"));
        }
        if let Some(_open) = self.chats.lock().await.get(id) {
            return Ok(id.to_string());
        }
        let (model, thinking) = self.checked(model, thinking).await?;
        let id = if id.is_empty() {
            let millis = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis());
            format!(
                "chat-{millis:x}-{}",
                self.next.fetch_add(1, Ordering::Relaxed)
            )
        } else {
            id.to_string()
        };
        let chat = Chat {
            model,
            thinking,
            system,
            profile,
            pi: None,
            start: 0,
            running: false,
            stopping: Arc::default(),
            out: broadcast::channel(4096).0,
            replay: Arc::default(),
            permit: None,
            label: format!("Chat · {id}"),
        };
        self.chats
            .lock()
            .await
            .entry(id.clone())
            .or_insert_with(|| Arc::new(Mutex::new(chat)));
        Ok(id)
    }

    async fn chat(&self, id: &str) -> Result<Arc<Mutex<Chat>>, String> {
        self.chats
            .lock()
            .await
            .get(id)
            .cloned()
            .ok_or_else(|| format!("no chat {id}"))
    }

    /// Starts the chat's pi if it isn't running, and forwards everything it does to the chat's watchers.
    async fn ensure(&self, id: &str, chat: &Arc<Mutex<Chat>>, c: &mut Chat) -> Result<(), String> {
        if c.pi.is_some() {
            return Ok(());
        }
        // Every chat is saved in Anvil's own sessions dir (a review too, so its log can be read after the run; never
        // in the reader's pi history). A saved one reopens by its file: pi finds `--session-id` only among sessions
        // started in the same cwd, and a review ran in its checkout, not here.
        let dir = self.config.sessions();
        let mut args: Vec<String> = vec!["--session-dir".into(), dir.display().to_string()];
        match saved_session(&dir, id) {
            Some(file) => args.extend(["--session".into(), file.display().to_string()]),
            None => args.extend(["--session-id".into(), id.into()]),
        }
        args.extend([
            "--model".into(),
            c.model.clone(),
            "--thinking".into(),
            c.thinking.clone(),
        ]);
        if let Some(system) = &c.system {
            args.extend(["--system-prompt".into(), system.clone()]);
        }
        let pi = Pi::spawn(&self.config, &c.profile, &args).await?;
        let mut events = pi.subscribe().await;
        c.pi = Some(pi);
        c.start += 1;
        c.stopping.store(false, Ordering::SeqCst);
        *c.replay.lock().expect("replay") = Replay::default();
        let (start, stopping, out, chat, replay) = (
            c.start,
            c.stopping.clone(),
            c.out.clone(),
            chat.clone(),
            c.replay.clone(),
        );
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                if event["type"] == "process_exited" {
                    let end = if stopping.load(Ordering::SeqCst) {
                        ChatEvent::Finished { stopped: true }
                    } else {
                        ChatEvent::Error {
                            message: event["message"].as_str().unwrap_or("pi exited").into(),
                        }
                    };
                    // A process that died is dropped, so the next message starts pi again on the saved session.
                    let mut c = chat.lock().await;
                    if c.start == start {
                        c.pi = None;
                        if c.running {
                            let _ = out.send(Out::Event(end));
                        }
                        c.running = false;
                        c.permit = None;
                    }
                    break;
                }
                let mut saved = event["type"] == "message_end";
                for e in map(&event) {
                    match &e {
                        ChatEvent::Started => chat.lock().await.running = true,
                        ChatEvent::Finished { .. } | ChatEvent::Error { .. } => {
                            let mut c = chat.lock().await;
                            c.running = false;
                            // The turn is over: its model-queue slot passes on.
                            c.permit = None;
                            saved = true;
                        }
                        _ => {}
                    }
                    let o = match e {
                        ChatEvent::TextDone(text) => Out::TextHtml {
                            html: html(&text),
                            text,
                        },
                        e => Out::Event(e),
                    };
                    // Kept and sent under one lock, so a new watcher gets each event once: kept, or live.
                    emit(&replay, &out, o);
                }
                // Saved (or the run is over): it is in the history now.
                if saved {
                    let mut r = replay.lock().expect("replay");
                    r.events.clear();
                    r.saves += 1;
                }
            }
        });
        Ok(())
    }

    /// The chat so far (from pi's own record) and whether pi is answering, then everything it does next.
    pub async fn watch(
        &self,
        id: &str,
    ) -> Result<(Vec<Shown>, bool, Vec<Out>, broadcast::Receiver<Out>), String> {
        let chat = self.chat(id).await?;
        let mut c = chat.lock().await;
        self.ensure(id, &chat, &mut c).await?;
        // The saved history, then what pi sent since its last save, then live; read again if pi saved in between.
        let (messages, replayed, rx) = loop {
            let saves = c.replay.lock().expect("replay").saves;
            let messages =
                c.pi.as_ref()
                    .expect("started")
                    .request(json!({"type": "get_messages"}), self.config.timeout)
                    .await?;
            let r = c.replay.lock().expect("replay");
            if r.saves == saves {
                break (messages, r.events.clone(), c.out.subscribe());
            }
        };
        let history = transcript(&messages["messages"])
            .into_iter()
            .map(|turn| Shown {
                html: if turn.user {
                    String::new()
                } else {
                    html(&turn.text)
                },
                turn,
            })
            .collect();
        Ok((history, c.running, replayed, rx))
    }

    /// A message: it starts a reply, or, while pi answers, steers it (taken in before pi's next step) or follows up
    /// once it finishes. pi decides which applies; the chat's watchers see it taken in.
    ///
    /// A message that starts a turn first takes a model-queue slot (interactive: ahead of pictures and briefings);
    /// while it waits, the chat's watchers see `Waiting`. The wait happens outside the chat's lock.
    pub async fn send(&self, id: &str, text: &str, follow_up: bool) -> Result<(), String> {
        let chat = self.chat(id).await?;
        let (idle, out, replay, label, model) = {
            let c = chat.lock().await;
            (
                c.permit.is_none(),
                c.out.clone(),
                c.replay.clone(),
                c.label.clone(),
                c.model.clone(),
            )
        };
        let permit = if idle {
            let (out, replay) = (out.clone(), replay.clone());
            Some(
                self.gate
                    .acquire(Priority::Interactive, &model, &label, move |ahead| {
                        let ahead = ahead as u32;
                        emit(&replay, &out, Out::Event(ChatEvent::Waiting { ahead }));
                    })
                    .await,
            )
        } else {
            None
        };
        let mut c = chat.lock().await;
        // Two messages raced for the slot: the first keeps it, the second's goes back.
        let took = permit.is_some() && c.permit.is_none();
        if took {
            c.permit = permit;
        }
        let sent = async {
            self.ensure(id, &chat, &mut c).await?;
            let behavior = if follow_up { "followUp" } else { "steer" };
            let command = json!({"type": "prompt", "message": text, "streamingBehavior": behavior});
            c.pi.as_ref()
                .expect("started")
                .request(command, self.config.timeout)
                .await
                .map(drop)
        }
        .await;
        if sent.is_err() && took {
            c.permit = None;
        }
        sent
    }

    /// Stops the reply by ending the pi process; the next message restarts it on the same session.
    pub async fn stop(&self, id: &str) -> Result<(), String> {
        let chat = self.chat(id).await?;
        let mut c = chat.lock().await;
        c.stopping.store(true, Ordering::SeqCst);
        if let Some(mut pi) = c.pi.take() {
            pi.kill().await;
        }
        Ok(())
    }

    /// Ends the chat's process. The saved session stays on disk; the chat can be reopened by its id.
    pub async fn close(&self, id: &str) -> Result<(), String> {
        let chat = self
            .chats
            .lock()
            .await
            .remove(id)
            .ok_or_else(|| format!("no chat {id}"))?;
        let mut c = chat.lock().await;
        c.stopping.store(true, Ordering::SeqCst);
        if let Some(mut pi) = c.pi.take() {
            pi.kill().await;
        }
        Ok(())
    }

    /// The pid of a chat's running pi, if any (tests).
    pub async fn pid(&self, id: &str) -> Option<u32> {
        self.chat(id)
            .await
            .ok()?
            .lock()
            .await
            .pi
            .as_ref()
            .and_then(Pi::pid)
    }

    /// One isolated run: no saved session, the user's resources off; returns the final text. Bounded by `limit`
    /// (`provider_limits::briefing_model_timeout_ms` for a briefing); dropping the future ends pi. A background call
    /// in the model queue (a briefing).
    pub async fn quick(
        &self,
        prompt: &str,
        system: &str,
        model: &str,
        thinking: &str,
        limit: Duration,
    ) -> Result<String, String> {
        self.quick_run(Quick {
            prompt,
            images: vec![],
            system,
            model,
            thinking,
            limit,
            label: "Briefing",
            priority: Priority::Background,
        })
        .await
    }

    /// As `quick`, with images and a place in the model queue. The wait for a slot does not count against `limit`.
    pub async fn quick_run(&self, q: Quick<'_>) -> Result<String, String> {
        let Quick {
            prompt,
            images,
            system,
            model,
            thinking,
            limit,
            label,
            priority,
        } = q;
        let (model, thinking) = self.checked(model, thinking).await?;
        let _slot = self.gate.acquire(priority, &model, label, |_| {}).await;
        let args: Vec<String> = vec![
            "--no-session".into(),
            "--model".into(),
            model,
            "--thinking".into(),
            thinking.clone(),
            "--system-prompt".into(),
            system.into(),
        ];
        let mut pi = Pi::spawn(&self.config, &Profile::Isolated, &args).await?;
        let mut events = pi.subscribe().await;
        let run = async {
            let mut command = json!({"type": "prompt", "message": prompt});
            if !images.is_empty() {
                command["images"] = Value::Array(images);
            }
            pi.request(command, self.config.timeout).await?;
            let mut text = String::new();
            while let Some(event) = events.recv().await {
                if event["type"] == "process_exited" {
                    return Err(event["message"].as_str().unwrap_or("pi exited").to_string());
                }
                for e in map(&event) {
                    match e {
                        ChatEvent::TextDone(t) => text.push_str(&t),
                        ChatEvent::Error { message } => return Err(message),
                        ChatEvent::Finished { .. } => return Ok(text.trim().to_string()),
                        _ => {}
                    }
                }
            }
            Err("pi exited".into())
        };
        let result = tokio::time::timeout(limit, run)
            .await
            .unwrap_or_else(|_| Err(format!("pi did not finish within {} s", limit.as_secs())));
        pi.kill().await;
        result
    }
}

/// A chat's saved session file in `dir`: pi names it `<timestamp>_<id>.jsonl`.
fn saved_session(dir: &std::path::Path, id: &str) -> Option<std::path::PathBuf> {
    let suffix = format!("_{id}.jsonl");
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(&suffix) || n == format!("{id}.jsonl"))
        })
}
