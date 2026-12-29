//! AI sessions, driven by pi. The rest of Anvil talks to "a session", never to a pi process, and nothing assumes
//! every session speaks JSON: a future interactive terminal kind (a PTY shown in the page) slots in beside these.

pub mod gate;
pub mod pi;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub use anvil_core::ai::model_queue::{Place, Priority, QueueCall, Snapshot};
use anvil_core::ai::pi_events::{ChatEvent, Turn, map, transcript};
use anvil_core::ai::provider_limits::THINKING_LEVELS;
use anvil_core::markdown::{Links, render};
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};

use crate::otp::{
    CallError, ChildSpec, Ctx, Flags, Flow, GenServer, Handle, HandleCall, HandleCast, INFINITY,
    Reason, Reply, Restart, Root, Strategy, Supervisor,
};
use crate::{casts, requests};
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

/// The events of the message pi is writing (its saved messages come from `get_messages`), for a page that starts
/// watching mid-reply.
#[derive(Default)]
struct Replay {
    events: Vec<Out>,
}

impl Replay {
    /// Keeps an event; a delta joins the one before it of its kind, so a late watcher gets one piece, not every token.
    fn push(&mut self, o: &Out) {
        use ChatEvent::{TextDelta, ThinkingDelta};
        match (self.events.last_mut(), o) {
            (Some(Out::Event(TextDelta(so_far))), Out::Event(TextDelta(d)))
            | (Some(Out::Event(ThinkingDelta(so_far))), Out::Event(ThinkingDelta(d))) => {
                so_far.push_str(d);
            }
            _ => self.events.push(o.clone()),
        }
    }
}

/// One isolated run (`Agent::quick`): the prompt, images pi sees with it (`{type: "image", data, mimeType}`), and
/// how the model queue names it and where its work shows.
pub struct Quick<'a> {
    pub prompt: &'a str,
    pub images: Vec<Value>,
    pub system: &'a str,
    pub model: &'a str,
    pub thinking: &'a str,
    pub limit: Duration,
    pub call: QueueCall,
    pub priority: Priority,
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

/// The agent: a cheap handle to `agent_sup`, its registry of chats and the model queue.
///
/// The tree (`child_spec`), one_for_all so the registry and the chats it names never disagree:
/// ```text
/// agent_sup
/// ├── chats    dynamic: one `chat:<id>` (ChatServer, transient) per open chat
/// └── agent    AgentServer: which chats are open
/// ```
#[derive(Clone)]
pub struct Agent {
    config: PiConfig,
    /// Every model call takes a slot for its model here first (G8): one at a time per model unless Settings says more.
    /// A semaphore with a line, shared by every caller; not a server's state.
    gate: Arc<Gate>,
    next: Arc<AtomicU64>,
    server: Handle<AgentServer>,
    chats: Handle<Supervisor>,
    sup: Handle<Supervisor>,
    /// Quiet mode refuses every model call (Settings' pushed copy; never written here).
    mode: watch::Receiver<crate::actors::Mode>,
}

/// A chat that crashes this often within the period takes the chats supervisor, and so every chat, down with it.
const CHAT_FLAGS: Flags = Flags {
    strategy: Strategy::OneForOne,
    intensity: 3,
    period: Duration::from_secs(60),
};

/// The agent or the chat stopped (a restart, or Anvil shutting down): the call is refused, not lost.
fn down(e: CallError) -> String {
    format!("the agent is unavailable: {e}")
}

impl Agent {
    /// The handle; nothing runs until `child_spec` is started (under the root, or by `start`).
    pub fn new(config: PiConfig) -> Self {
        Self {
            config,
            gate: Gate::new(1),
            next: Arc::default(),
            server: Handle::new(),
            chats: Handle::new(),
            sup: Handle::new(),
            mode: watch::channel(crate::actors::Mode::Assistant).1,
        }
    }

    /// The same agent, following the mode Settings pushes.
    pub fn with_mode(&self, mode: watch::Receiver<crate::actors::Mode>) -> Self {
        Self {
            mode,
            ..self.clone()
        }
    }

    /// Refused in Pair or Quiet mode for a non-Pair AI start (chat, review, guide, briefing, `quick`).
    pub fn refuse_ai_start(&self) -> Result<(), String> {
        match self.mode.borrow().ai_start_refusal() {
            Some(refusal) => Err(refusal.to_owned()),
            None => Ok(()),
        }
    }

    /// Refused in Quiet mode for Pair's own start; allowed in Assistant and Pair.
    pub fn refuse_pair_start(&self) -> Result<(), String> {
        match self.mode.borrow().pair_start_refusal() {
            Some(refusal) => Err(refusal.to_owned()),
            None => Ok(()),
        }
    }

    /// `agent_sup`: the chats supervisor first, since the agent starts its children.
    pub fn child_spec(&self) -> ChildSpec {
        ChildSpec::supervisor(
            "agent_sup",
            &self.sup,
            Flags {
                strategy: Strategy::OneForAll,
                intensity: 3,
                period: Duration::from_secs(60),
            },
            vec![
                ChildSpec::supervisor("chats", &self.chats, CHAT_FLAGS, vec![]),
                ChildSpec::worker("agent", &self.server, self.chats.clone()),
            ],
        )
    }

    /// An agent on its own tree, outside Anvil's root (tests, tools). Dropping the `Root` stops it.
    pub async fn start(config: PiConfig) -> Result<(Self, Root), String> {
        let agent = Self::new(config);
        let root = Root::start(crate::ROOT_FLAGS, vec![agent.child_spec()]).await?;
        Ok((agent, root))
    }

    /// The same running agent and model queue; chats it opens from now on run pi with `config`.
    pub fn with_config(&self, config: PiConfig) -> Self {
        Self {
            config,
            ..self.clone()
        }
    }

    /// How many calls to each model may run at once (Settings › Calls at once per model; 0 means 1). Running calls finish.
    pub fn set_model_calls(&self, limit: u32) {
        self.gate.set_limit(limit);
    }

    /// The model queue: what runs and what waits, now and on each change.
    pub fn model_queue(&self) -> watch::Receiver<Snapshot<QueueCall>> {
        self.gate.watch()
    }

    async fn lookup(&self, id: &str) -> Result<(Handle<ChatServer>, bool), String> {
        self.server
            .send(registry::Lookup(id.to_owned()))
            .await
            .map_err(down)?
            .ok_or_else(|| format!("no chat {id}"))
    }

    async fn chat(&self, id: &str) -> Result<Handle<ChatServer>, String> {
        Ok(self.lookup(id).await?.0)
    }

    /// How the model queue names a chat's turns ("Guide · team/app#12") and where they show.
    pub async fn set_call(&self, id: &str, call: QueueCall) {
        if let Ok(chat) = self.chat(id).await
            && let Err(e) = chat.send(chat::SetCall(call)).await
        {
            eprintln!("anvil: naming chat {id} failed: {e}");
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
    /// An unavailable agent is an error, never "not open": a caller deciding whether a chat is fresh must not guess.
    pub async fn is_open(&self, id: &str) -> Result<bool, String> {
        let found = self.server.send(registry::Lookup(id.to_owned())).await;
        Ok(found.map_err(down)?.is_some())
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
        let refusal = match &profile {
            Profile::Pair { .. } => self.mode.borrow().pair_start_refusal(),
            _ => self.mode.borrow().ai_start_refusal(),
        };
        if let Some(refusal) = refusal {
            return Err(refusal.to_owned());
        }
        if !id.is_empty() && !valid_id(id) {
            return Err(format!("not a chat id: {id:?}"));
        }
        if !id.is_empty() && self.is_open(id).await? {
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
        let args = ChatArgs {
            id: id.clone(),
            config: self.config.clone(),
            model,
            thinking,
            system,
            profile,
        };
        self.server
            .send(registry::Open(args))
            .await
            .map_err(down)??;
        Ok(id)
    }

    /// The chat so far (from pi's own record) and whether pi is answering, then everything it does next.
    pub async fn watch(
        &self,
        id: &str,
    ) -> Result<(Vec<Shown>, bool, Vec<Out>, broadcast::Receiver<Out>), String> {
        self.chat(id).await?.send(chat::Watch).await.map_err(down)?
    }

    /// A message: it starts a reply, or, while pi answers, steers it (taken in before pi's next step) or follows up
    /// once it finishes. pi decides which applies; the chat's watchers see it taken in.
    ///
    /// A message that starts a turn first takes a model-queue slot (interactive: ahead of pictures and briefings);
    /// while it waits, the chat's watchers see `Waiting`, and the chat goes on answering other calls.
    ///
    /// The slot is waited for in the caller's future: a caller that goes away (a cancelled run, a closed page) drops it
    /// with its place in the line, and nothing is sent.
    pub async fn send(&self, id: &str, text: &str, follow_up: bool) -> Result<(), String> {
        let (chat, pair) = self.lookup(id).await?;
        let mode = *self.mode.borrow();
        let refusal = match pair {
            true => mode.pair_start_refusal(),
            false => mode.ai_start_refusal(),
        };
        if let Some(refusal) = refusal {
            return Err(refusal.to_owned());
        }
        let begin = chat::Begin {
            text: text.to_owned(),
            follow_up,
        };
        let (model, call) = match chat.send(begin).await.map_err(down)?? {
            chat::Begun::Sent => return Ok(()),
            chat::Begun::NeedsSlot { model, call } => (model, call),
        };
        let waiting = chat.clone();
        let permit = self
            .gate
            .acquire(Priority::Interactive, &model, call, move |ahead| {
                // Fails only when the chat has stopped; the `Prompt` below then reports it.
                let _ = waiting.cast(chat::Waiting(ahead));
            })
            .await;
        let prompt = chat::Prompt {
            text: text.to_owned(),
            follow_up,
            permit,
        };
        chat.send(prompt).await.map_err(down)?
    }

    /// Stops the reply by ending the pi process; the next message restarts it on the same session.
    pub async fn stop(&self, id: &str) -> Result<(), String> {
        self.chat(id).await?.send(chat::Stop).await.map_err(down)
    }

    /// Stops every chat's turn in progress: Pair chats are skipped when `keep_pair` (Pair mode keeps Pair's answer;
    /// Quiet mode stops it too). Its reply so far is dropped; what pi saved stays.
    pub async fn stop_all(&self, keep_pair: bool) -> Result<(), String> {
        self.server
            .send(registry::StopAll { keep_pair })
            .await
            .map_err(down)
    }

    /// Ends the chat's process. The saved session stays on disk; the chat can be reopened by its id.
    pub async fn close(&self, id: &str) -> Result<(), String> {
        self.server
            .send(registry::Close(id.to_owned()))
            .await
            .map_err(down)?
    }

    /// Moves a closed chat's saved session aside (renamed `<file>.cleared-<ms>`, never deleted), so its id starts a
    /// fresh session the next time it opens. No saved session is nothing to move.
    pub fn set_aside_session(&self, id: &str) -> Result<(), String> {
        let Some(file) = saved_session(&self.config.sessions(), id) else {
            return Ok(());
        };
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let mut aside = file.clone().into_os_string();
        aside.push(format!(".cleared-{millis}"));
        std::fs::rename(&file, &aside)
            .map_err(|e| format!("moving the chat's saved session aside failed: {e}"))
    }

    /// The pid of a chat's running pi, if any (tests).
    pub async fn pid(&self, id: &str) -> Option<u32> {
        self.chat(id).await.ok()?.send(chat::Pid).await.ok()?
    }

    /// One isolated run: no saved session, the user's resources off; returns the final text. Bounded by `limit`
    /// (`provider_limits::briefing_model_timeout_ms` for a briefing); dropping the future ends pi. A background call
    /// in the model queue (a briefing), named by `call`.
    pub async fn quick(
        &self,
        prompt: &str,
        system: &str,
        model: &str,
        thinking: &str,
        limit: Duration,
        call: QueueCall,
    ) -> Result<String, String> {
        self.quick_run(Quick {
            prompt,
            images: vec![],
            system,
            model,
            thinking,
            limit,
            call,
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
            call,
            priority,
        } = q;
        if let Some(refusal) = self.mode.borrow().ai_start_refusal() {
            return Err(refusal.to_owned());
        }
        let (model, thinking) = self.checked(model, thinking).await?;
        let _slot = self.gate.acquire(priority, &model, call, |_| {}).await;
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
        // Going into Pair or Quiet mode ends the run at once, its partial text dropped.
        let mut mode = self.mode.clone();
        let result = tokio::select! {
            r = tokio::time::timeout(limit, run) => {
                r.unwrap_or_else(|_| Err(format!("pi did not finish within {} s", limit.as_secs())))
            }
            Ok(m) = mode.wait_for(|m| m.pauses_ai()) => {
                let refusal = (*m).ai_start_refusal().unwrap_or(crate::actors::PAIR_REFUSAL);
                Err(refusal.to_owned())
            }
        };
        pi.kill().await;
        result
    }
}

/// What a chat starts from, and again after a crash: pi then starts on the saved session at the next message.
#[derive(Clone)]
pub struct ChatArgs {
    id: String,
    config: PiConfig,
    model: String,
    thinking: String,
    /// What pi is told before the conversation (a local review's changes); pi's own prompt when none.
    system: Option<String>,
    profile: Profile,
}

/// The `agent` server: which chats are open, each a `chat:<id>` child of `chats`.
pub struct AgentServer {
    chats: Handle<Supervisor>,
    /// Each open chat, its child's id under `chats`, and whether it is Pair's chat.
    open: HashMap<String, (Handle<ChatServer>, String, bool)>,
    /// Numbers the children, so a chat reopened while its old run still shuts down gets another child id.
    started: u64,
}

pub mod registry {
    use super::*;

    pub struct Open(pub ChatArgs);
    pub struct Lookup(pub String);
    pub struct Close(pub String);
    pub struct StopAll {
        pub keep_pair: bool,
    }

    requests!(AgentServer, Call {
        Open => Result<(), String>;
        Lookup => Option<(Handle<ChatServer>, bool)>;
        // Waits for the chat to end its pi.
        Close => Result<(), String>, timeout = INFINITY;
        // Waits for every chat to stop its turn.
        StopAll => (), timeout = INFINITY;
    });
    casts!(AgentServer, Cast {});
}

impl GenServer for AgentServer {
    type Args = Handle<Supervisor>;
    type Call = registry::Call;
    type Cast = registry::Cast;
    type Info = ();

    async fn init(chats: Self::Args, _: &Ctx<Self>) -> Result<Self, String> {
        Ok(Self {
            chats,
            open: HashMap::new(),
            started: 0,
        })
    }
}

impl HandleCall<registry::Open> for AgentServer {
    async fn handle_call(
        &mut self,
        registry::Open(args): registry::Open,
        _: &Ctx<Self>,
    ) -> Reply<Self, registry::Open> {
        if self.open.contains_key(&args.id) {
            return Reply::now(Ok(()));
        }
        self.started += 1;
        let pair = matches!(&args.profile, Profile::Pair { .. });
        let (id, chat) = (args.id.clone(), Handle::<ChatServer>::new());
        let child = format!("chat:{id}:{}", self.started);
        let spec = ChildSpec::worker(child.clone(), &chat, args).restart(Restart::Transient);
        let started = self.chats.start_child(spec).await;
        if started.is_ok() {
            self.open.insert(id, (chat, child, pair));
        }
        Reply::now(started)
    }
}

impl HandleCall<registry::Lookup> for AgentServer {
    async fn handle_call(
        &mut self,
        registry::Lookup(id): registry::Lookup,
        _: &Ctx<Self>,
    ) -> Reply<Self, registry::Lookup> {
        Reply::now(
            self.open
                .get(&id)
                .map(|(chat, _, pair)| (chat.clone(), *pair)),
        )
    }
}

impl HandleCall<registry::Close> for AgentServer {
    async fn handle_call(
        &mut self,
        registry::Close(id): registry::Close,
        _: &Ctx<Self>,
    ) -> Reply<Self, registry::Close> {
        let Some((_, child, _)) = self.open.remove(&id) else {
            return Reply::now(Err(format!("no chat {id}")));
        };
        // Off the loop: a chat busy in a pi request finishes it first (up to its shutdown timeout), and other chats'
        // lookups must not wait for that. Its `terminate` ends pi.
        let chats = self.chats.clone();
        Reply::off(async move { chats.terminate_child(&child).await })
    }
}

impl HandleCall<registry::StopAll> for AgentServer {
    async fn handle_call(
        &mut self,
        registry::StopAll { keep_pair }: registry::StopAll,
        _: &Ctx<Self>,
    ) -> Reply<Self, registry::StopAll> {
        // Off the loop, as `Close`: a chat busy in a pi request answers when it's done.
        let chats: Vec<Handle<ChatServer>> = self
            .open
            .values()
            .filter(|(_, _, pair)| !keep_pair || !*pair)
            .map(|(h, _, _)| h.clone())
            .collect();
        Reply::off(async move {
            for chat in chats {
                // A chat that stopped meanwhile has nothing to stop.
                let _ = chat.send(chat::Stop).await;
            }
        })
    }
}

/// One chat: its pi process and everything it does, for every page watching it. pi's events arrive as casts from a
/// task reading the process, so a watcher's history, replay and subscription are taken in one handler.
pub struct ChatServer {
    args: ChatArgs,
    pi: Option<Pi>,
    /// Which start of pi is current, so an old process's events (its exit too) cannot touch a newer one.
    start: u64,
    running: bool,
    /// Set by Stop, so the exit that follows reads as stopped rather than failed.
    stopping: bool,
    /// Everything pi does in this chat, for every page watching it.
    out: broadcast::Sender<Out>,
    /// What pi sent since it last saved a message, for a page that starts watching mid-reply.
    replay: Replay,
    /// The model-queue slot of the turn in progress: held from the message that starts a turn until pi settles,
    /// errs or exits. While held, steering and follow-ups take no second slot.
    permit: Option<Permit>,
    /// How the model queue names this chat's turns, and where they show.
    call: QueueCall,
}

pub mod chat {
    use super::*;

    pub struct Watch;
    /// A message: sent at once while a turn runs (it steers or follows up), else the caller is told to take a slot.
    pub struct Begin {
        pub text: String,
        pub follow_up: bool,
    }
    pub enum Begun {
        Sent,
        NeedsSlot { model: String, call: QueueCall },
    }
    /// The message, with the slot its caller took.
    pub struct Prompt {
        pub text: String,
        pub follow_up: bool,
        pub permit: Permit,
    }
    pub struct Stop;
    pub struct SetCall(pub QueueCall);
    pub struct Pid;

    pub type Watched = Result<(Vec<Shown>, bool, Vec<Out>, broadcast::Receiver<Out>), String>;

    // Infinity: pi's requests have their own timeout (`PiConfig::timeout`), and every call may queue behind one that
    // asks pi.
    requests!(ChatServer, Call {
        Watch => Watched, timeout = INFINITY;
        Begin => Result<Begun, String>, timeout = INFINITY;
        Prompt => Result<(), String>, timeout = INFINITY;
        Stop => (), timeout = INFINITY;
        SetCall => (), timeout = INFINITY;
        Pid => Option<u32>, timeout = INFINITY;
    });

    /// One record from the pi process started `start`-th.
    pub struct PiEvent {
        pub start: u64,
        pub event: Value,
    }
    /// The waiting message's place in the model queue.
    pub struct Waiting(pub usize);

    casts!(ChatServer, Cast { PiEvent, Waiting });
}

impl GenServer for ChatServer {
    type Args = ChatArgs;
    type Call = chat::Call;
    type Cast = chat::Cast;
    type Info = ();

    async fn init(args: Self::Args, _: &Ctx<Self>) -> Result<Self, String> {
        Ok(Self {
            call: QueueCall {
                label: format!("Chat · {}", args.id),
                place: Place::Chat(args.id.clone()),
            },
            args,
            pi: None,
            start: 0,
            running: false,
            stopping: false,
            out: broadcast::channel(4096).0,
            replay: Replay::default(),
            permit: None,
        })
    }

    async fn terminate(&mut self, _: &Reason) {
        self.kill().await;
    }
}

impl ChatServer {
    /// Sends a chat event to its watchers and keeps it for one that starts watching mid-reply.
    fn emit(&mut self, o: Out) {
        self.replay.push(&o);
        // Fails only when nobody watches: the replay keeps it for the next one.
        let _ = self.out.send(o);
    }

    async fn kill(&mut self) {
        self.stopping = true;
        if let Some(mut pi) = self.pi.take() {
            pi.kill().await;
        }
    }

    /// Starts the chat's pi if it isn't running; a task casts everything it does to this server.
    async fn ensure(&mut self, me: &Ctx<Self>) -> Result<&Pi, String> {
        if self.pi.is_none() {
            let a = &self.args;
            // Every chat is saved in Anvil's own sessions dir (a review too, so its log can be read after the run;
            // never in the reader's pi history). A saved one reopens by its file: pi finds `--session-id` only among
            // sessions started in the same cwd, and a review ran in its checkout, not here.
            let dir = a.config.sessions();
            let mut argv: Vec<String> = vec!["--session-dir".into(), dir.display().to_string()];
            match saved_session(&dir, &a.id) {
                Some(file) => argv.extend(["--session".into(), file.display().to_string()]),
                None => argv.extend(["--session-id".into(), a.id.clone()]),
            }
            argv.extend([
                "--model".into(),
                a.model.clone(),
                "--thinking".into(),
                a.thinking.clone(),
            ]);
            if let Some(system) = &a.system {
                argv.extend(["--system-prompt".into(), system.clone()]);
            }
            let pi = Pi::spawn_for(&a.config, &a.profile, &argv, Some(&a.id)).await?;
            let mut events = pi.subscribe().await;
            self.start += 1;
            self.stopping = false;
            self.replay = Replay::default();
            let (start, me) = (self.start, me.handle());
            tokio::spawn(async move {
                while let Some(event) = events.recv().await {
                    // The chat has stopped: nobody is left to tell.
                    if me.cast(chat::PiEvent { start, event }).is_err() {
                        break;
                    }
                }
            });
            self.pi = Some(pi);
        }
        self.pi
            .as_ref()
            .ok_or_else(|| "pi is not running".to_string())
    }

    /// Sends the message to pi (started on the saved session if it isn't running).
    async fn prompt(&mut self, text: &str, follow_up: bool, me: &Ctx<Self>) -> Result<(), String> {
        let timeout = self.args.config.timeout;
        let behavior = if follow_up { "followUp" } else { "steer" };
        let command = json!({"type": "prompt", "message": text, "streamingBehavior": behavior});
        self.ensure(me)
            .await?
            .request(command, timeout)
            .await
            .map(drop)
    }
}

impl HandleCall<chat::Watch> for ChatServer {
    async fn handle_call(&mut self, _: chat::Watch, me: &Ctx<Self>) -> Reply<Self, chat::Watch> {
        let timeout = self.args.config.timeout;
        // History, replay and subscription in one handler: no event of pi's can fall between them.
        let messages = match self.ensure(me).await {
            Ok(pi) => pi.request(json!({"type": "get_messages"}), timeout).await,
            Err(e) => Err(e),
        };
        let messages = match messages {
            Ok(m) => m,
            Err(e) => return Reply::now(Err(e)),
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
        Reply::now(Ok((
            history,
            self.running,
            self.replay.events.clone(),
            self.out.subscribe(),
        )))
    }
}

impl HandleCall<chat::Begin> for ChatServer {
    async fn handle_call(&mut self, m: chat::Begin, me: &Ctx<Self>) -> Reply<Self, chat::Begin> {
        if self.permit.is_none() {
            return Reply::now(Ok(chat::Begun::NeedsSlot {
                model: self.args.model.clone(),
                call: self.call.clone(),
            }));
        }
        let sent = self.prompt(&m.text, m.follow_up, me).await;
        Reply::now(sent.map(|()| chat::Begun::Sent))
    }
}

impl HandleCall<chat::Prompt> for ChatServer {
    async fn handle_call(&mut self, m: chat::Prompt, me: &Ctx<Self>) -> Reply<Self, chat::Prompt> {
        // Two messages raced for the slot: the first keeps it, the second's goes back.
        let took = self.permit.is_none();
        if took {
            self.permit = Some(m.permit);
        }
        let sent = self.prompt(&m.text, m.follow_up, me).await;
        if sent.is_err() && took {
            self.permit = None;
        }
        Reply::now(sent)
    }
}

impl HandleCall<chat::Stop> for ChatServer {
    async fn handle_call(&mut self, _: chat::Stop, _: &Ctx<Self>) -> Reply<Self, chat::Stop> {
        self.kill().await;
        Reply::now(())
    }
}

impl HandleCall<chat::SetCall> for ChatServer {
    async fn handle_call(
        &mut self,
        chat::SetCall(call): chat::SetCall,
        _: &Ctx<Self>,
    ) -> Reply<Self, chat::SetCall> {
        self.call = call;
        Reply::now(())
    }
}

impl HandleCall<chat::Pid> for ChatServer {
    async fn handle_call(&mut self, _: chat::Pid, _: &Ctx<Self>) -> Reply<Self, chat::Pid> {
        Reply::now(self.pi.as_ref().and_then(Pi::pid))
    }
}

impl HandleCast<chat::PiEvent> for ChatServer {
    async fn handle_cast(&mut self, e: chat::PiEvent, _: &Ctx<Self>) -> Flow {
        if e.start != self.start {
            return Flow::Continue;
        }
        let event = e.event;
        if event["type"] == "process_exited" {
            let end = if self.stopping {
                ChatEvent::Finished { stopped: true }
            } else {
                ChatEvent::Error {
                    message: event["message"].as_str().unwrap_or("pi exited").into(),
                }
            };
            // A process that died is dropped, so the next message starts pi again on the saved session.
            self.pi = None;
            if self.running {
                // Fails only when nobody watches: the next watcher reads the end from pi's saved history.
                let _ = self.out.send(Out::Event(end));
            }
            self.running = false;
            self.permit = None;
            return Flow::Continue;
        }
        let mut saved = event["type"] == "message_end";
        for e in map(&event) {
            match &e {
                ChatEvent::Started => self.running = true,
                ChatEvent::Finished { .. } | ChatEvent::Error { .. } => {
                    self.running = false;
                    // The turn is over: its model-queue slot passes on.
                    self.permit = None;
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
            self.emit(o);
        }
        // Saved (or the run is over): it is in the history now.
        if saved {
            self.replay.events.clear();
        }
        Flow::Continue
    }
}

impl HandleCast<chat::Waiting> for ChatServer {
    async fn handle_cast(&mut self, chat::Waiting(ahead): chat::Waiting, _: &Ctx<Self>) -> Flow {
        self.emit(Out::Event(ChatEvent::Waiting {
            ahead: ahead as u32,
        }));
        Flow::Continue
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
