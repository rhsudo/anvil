use super::*;

pub fn model_proto(m: &crate::ai::agent::Model) -> Model {
    Model {
        id: m.id.clone(),
        name: m.name.clone(),
        thinking: m.thinking.clone(),
        context_window: m.context_window,
        max_tokens: m.max_tokens,
        ..Default::default()
    }
}

pub struct AgentSvc {
    pub agent: crate::ai::agent::Agent,
    pub pool: sqlx::SqlitePool,
}

/// What a worktree's chat is told before the conversation: the review's changes.
fn review_prompt(c: &local::ReviewContext) -> String {
    format!(
        "You help a reader review code changes in Anvil, a code review tool. Answer questions about the changes \
         below; you cannot read other files or run commands, so say when a question needs more than you were \
         shown.\n\n{}",
        local::context_text(c)
    )
}

fn agent_error(m: String) -> ConnectError {
    ConnectError::failed_precondition(m)
}

fn chat_event(out: crate::ai::agent::Out) -> ChatEvent {
    use crate::proto::anvil::v1::__buffa::oneof::chat_event::Kind;
    use anvil_core::ai::pi_events::ChatEvent as E;
    let kind = match out {
        crate::ai::agent::Out::TextHtml { text, html } => TextDone {
            text,
            html,
            ..Default::default()
        }
        .into(),
        crate::ai::agent::Out::Event(e) => match e {
            E::Started => Started::default().into(),
            E::Waiting { ahead } => Waiting {
                ahead,
                ..Default::default()
            }
            .into(),
            E::UserMessage(text) => Kind::UserMessage(text),
            E::Queue {
                steering,
                follow_up,
            } => Queue {
                steering,
                follow_up,
                ..Default::default()
            }
            .into(),
            E::TextDelta(d) => Kind::TextDelta(d),
            E::ThinkingDelta(d) => Kind::ThinkingDelta(d),
            // Rendered before it reaches here; kept for completeness.
            E::TextDone(text) => TextDone {
                text,
                ..Default::default()
            }
            .into(),
            E::ToolCall {
                id,
                name,
                args_json,
            } => ToolCall {
                id,
                name,
                args_json,
                ..Default::default()
            }
            .into(),
            E::ToolResult { id, text, is_error } => ToolResult {
                id,
                text,
                is_error,
                ..Default::default()
            }
            .into(),
            E::Finished { stopped } => Finished {
                stopped,
                ..Default::default()
            }
            .into(),
            E::Error { message } => ChatError {
                message,
                ..Default::default()
            }
            .into(),
        },
    };
    ChatEvent {
        kind: Some(kind),
        ..Default::default()
    }
}

fn turn(shown: crate::ai::agent::Shown) -> Turn {
    let t = shown.turn;
    Turn {
        user: t.user,
        text: t.text,
        html: shown.html,
        thinking: t.thinking,
        tools: t
            .tools
            .into_iter()
            .map(|x| Tool {
                id: x.id,
                name: x.name,
                args_json: x.args_json,
                done: x.result.is_some(),
                result: x.result.unwrap_or_default(),
                is_error: x.is_error,
                ..Default::default()
            })
            .collect(),
        error: t.error.unwrap_or_default(),
        ..Default::default()
    }
}

impl AgentService for AgentSvc {
    async fn list_models(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ListModelsRequest>,
    ) -> ServiceResult<ListModelsResponse> {
        let response = match self.agent.models().await {
            Ok(models) => ListModelsResponse {
                models: models.into_iter().map(|m| model_proto(&m)).collect(),
                ..Default::default()
            },
            Err(unavailable) => ListModelsResponse {
                unavailable,
                ..Default::default()
            },
        };
        Response::ok(response)
    }

    async fn open_chat(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, OpenChatRequest>,
    ) -> ServiceResult<OpenChatResponse> {
        let r = request.to_owned_message();
        let Some(w) = r.workspace.as_option() else {
            let chat_id = self
                .agent
                .open_chat(&r.chat_id, &r.model, &r.thinking)
                .await
                .map_err(agent_error)?;
            return Response::ok(OpenChatResponse {
                chat_id,
                ..Default::default()
            });
        };
        // One chat per worktree, kept across restarts: pi resumes its saved session.
        let lr = local::local_ref(w).map_err(app_error)?;
        let top = local::top_level(&lr.path).await.map_err(app_error)?;
        let context = local::review_context(&lr).await.map_err(app_error)?;
        let known = local::chat_of(&self.pool, &top).await.map_err(app_error)?;
        let id = known.as_ref().map(|(id, _)| id.clone()).unwrap_or_default();
        let fresh = id.is_empty() || !self.agent.is_open(&id).await.map_err(agent_error)?;
        let chat_id = self
            .agent
            .open_chat_with(&id, &r.model, &r.thinking, Some(review_prompt(&context)))
            .await
            .map_err(agent_error)?;
        // A chat started here is told the review as it is now; one already open keeps what it was told.
        if fresh {
            local::save_chat(&self.pool, &top, &chat_id, &context.key)
                .await
                .map_err(app_error)?;
        }
        Response::ok(OpenChatResponse {
            chat_id,
            context: Some(local::context_proto(&context)).into(),
            ..Default::default()
        })
    }

    async fn watch_chat(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, WatchChatRequest>,
    ) -> ServiceResult<ServiceStream<WatchChatResponse>> {
        let (history, running, replayed, rx) = self
            .agent
            .watch(&request.to_owned_message().chat_id)
            .await
            .map_err(agent_error)?;
        let first = WatchChatResponse {
            history: history.into_iter().map(turn).collect(),
            running,
            ..Default::default()
        };
        // A watcher that falls behind skips what it missed rather than ending.
        let live = futures::stream::unfold(rx, |mut rx| async move {
            loop {
                match rx.recv().await {
                    Ok(out) => return Some((out, rx)),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                }
            }
        })
        .map(|out| {
            Ok(WatchChatResponse {
                event: chat_event(out).into(),
                ..Default::default()
            })
        });
        // A reply in progress: what pi sent of it so far, as if watched from the start.
        let replayed = futures::stream::iter(replayed.into_iter().map(|out| {
            Ok(WatchChatResponse {
                event: chat_event(out).into(),
                ..Default::default()
            })
        }));
        Response::stream_ok(
            futures::stream::once(async move { Ok(first) })
                .chain(replayed)
                .chain(live),
        )
    }

    async fn send(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SendRequest>,
    ) -> ServiceResult<SendResponse> {
        let r = request.to_owned_message();
        self.agent
            .send(&r.chat_id, &r.text, r.follow_up)
            .await
            .map_err(agent_error)?;
        Response::ok(SendResponse::default())
    }

    async fn stop(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StopRequest>,
    ) -> ServiceResult<StopResponse> {
        self.agent
            .stop(&request.to_owned_message().chat_id)
            .await
            .map_err(agent_error)?;
        Response::ok(StopResponse::default())
    }

    async fn update_chat_context(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, UpdateChatContextRequest>,
    ) -> ServiceResult<UpdateChatContextResponse> {
        let r = request.to_owned_message();
        let w = r
            .workspace
            .as_option()
            .ok_or_else(|| ConnectError::invalid_argument("Name the local review."))?;
        let lr = local::local_ref(w).map_err(app_error)?;
        let top = local::top_level(&lr.path).await.map_err(app_error)?;
        match local::chat_of(&self.pool, &top).await.map_err(app_error)? {
            Some((id, _)) if id == r.chat_id => {}
            _ => {
                return Err(ConnectError::failed_precondition(
                    "This chat is not this worktree's.",
                ));
            }
        }
        let context = local::review_context(&lr).await.map_err(app_error)?;
        let text = format!(
            "The changes under review were updated. Read them as they are now; reply briefly that you have.\n\n{}",
            local::context_text(&context)
        );
        self.agent
            .send(&r.chat_id, &text, true)
            .await
            .map_err(agent_error)?;
        local::save_chat(&self.pool, &top, &r.chat_id, &context.key)
            .await
            .map_err(app_error)?;
        Response::ok(UpdateChatContextResponse {
            context: Some(local::context_proto(&context)).into(),
            ..Default::default()
        })
    }

    async fn get_chat_context(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetChatContextRequest>,
    ) -> ServiceResult<GetChatContextResponse> {
        let r = request.to_owned_message();
        let w = r
            .workspace
            .as_option()
            .ok_or_else(|| ConnectError::invalid_argument("Name the local review."))?;
        let lr = local::local_ref(w).map_err(app_error)?;
        let top = local::top_level(&lr.path).await.map_err(app_error)?;
        let context = local::review_context(&lr).await.map_err(app_error)?;
        let chat_key = local::chat_of(&self.pool, &top)
            .await
            .map_err(app_error)?
            .map(|(_, k)| k)
            .unwrap_or_default();
        Response::ok(GetChatContextResponse {
            context: Some(local::context_proto(&context)).into(),
            chat_key,
            ..Default::default()
        })
    }

    async fn close_chat(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CloseChatRequest>,
    ) -> ServiceResult<CloseChatResponse> {
        self.agent
            .close(&request.to_owned_message().chat_id)
            .await
            .map_err(agent_error)?;
        Response::ok(CloseChatResponse::default())
    }

    async fn watch_model_queue(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, WatchModelQueueRequest>,
    ) -> ServiceResult<ServiceStream<WatchModelQueueResponse>> {
        let rx = self.agent.model_queue();
        let states = futures::stream::unfold((rx, true), |(mut rx, first)| async move {
            if !first && rx.changed().await.is_err() {
                return None;
            }
            let s = rx.borrow_and_update().clone();
            let r = WatchModelQueueResponse {
                limit: s.limit,
                running: s.running.iter().map(|c| c.label.clone()).collect(),
                waiting: s.waiting.iter().map(|c| c.label.clone()).collect(),
                running_calls: s.running.iter().map(queue_call).collect(),
                waiting_calls: s.waiting.iter().map(queue_call).collect(),
                ..Default::default()
            };
            Some((Ok(r), (rx, false)))
        });
        Response::stream_ok(states)
    }
}

/// A queued call as the status bar links it: the kind of work, and its PR (or local review), chat or repository.
pub(super) fn queue_call(c: &crate::ai::agent::QueueCall) -> QueueCall {
    use crate::ai::agent::Place;
    let (kind, pr, chat_id) = match &c.place {
        Place::Chat(id) => ("chat", None, id.clone()),
        Place::Guide { repo, number } => ("guide", Some(review_ref(repo, *number)), String::new()),
        Place::Review { repo, number } => {
            ("review", Some(review_ref(repo, *number)), String::new())
        }
        Place::Briefing => ("briefing", None, String::new()),
        Place::Overview => ("overview", None, String::new()),
        Place::Pair { .. } => ("pair", None, String::new()),
    };
    let repo = match &c.place {
        Place::Pair { repo } => repo.clone(),
        _ => String::new(),
    };
    QueueCall {
        label: c.label.clone(),
        kind: kind.into(),
        pr: pr.into(),
        chat_id,
        repo,
        ..Default::default()
    }
}

/// A review key (`owner/name`, or a local review's key) and number as the client's `PrRef`.
fn review_ref(repo: &str, number: u64) -> PrRef {
    match local::parse_key(repo) {
        Some(l) => PrRef {
            local: LocalRef {
                path: l.path,
                mode: l.mode,
                base: l.base,
                ..Default::default()
            }
            .into(),
            // A Local PR's number; 0 for a local review.
            index: u32::try_from(number).unwrap_or(u32::MAX),
            ..Default::default()
        },
        None => {
            let (owner, name) = repo.split_once('/').unwrap_or(("", repo));
            PrRef {
                owner: owner.into(),
                repo: name.into(),
                // A PR number past u32 does not occur on Forgejo; such a link would go to the last PR, not crash.
                index: u32::try_from(number).unwrap_or(u32::MAX),
                ..Default::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::agent::{Place, QueueCall as Call};

    fn call(place: Place) -> QueueCall {
        queue_call(&Call {
            label: "x".into(),
            place,
        })
    }

    #[test]
    fn a_queued_call_names_where_its_work_shows() {
        let chat = call(Place::Chat("c1".into()));
        assert_eq!((chat.kind.as_str(), chat.chat_id.as_str()), ("chat", "c1"));
        assert!(chat.pr.as_option().is_none());
        assert!(chat.repo.is_empty());

        let guide = call(Place::Guide {
            repo: "team/app".into(),
            number: 12,
        });
        let pr = guide.pr.as_option().unwrap();
        assert_eq!(guide.kind, "guide");
        assert_eq!(
            (pr.owner.as_str(), pr.repo.as_str(), pr.index),
            ("team", "app", 12)
        );
        assert!(pr.local.as_option().is_none());

        let key = local::LocalRef {
            path: "/work/app".into(),
            mode: "staged".into(),
            base: "main".into(),
        }
        .key();
        let review = call(Place::Review {
            repo: key,
            number: 0,
        });
        let local = review.pr.as_option().unwrap().local.as_option().unwrap();
        assert_eq!(review.kind, "review");
        assert_eq!(
            (
                local.path.as_str(),
                local.mode.as_str(),
                local.base.as_str()
            ),
            ("/work/app", "staged", "main")
        );

        assert_eq!(call(Place::Briefing).kind, "briefing");
        assert_eq!(call(Place::Overview).kind, "overview");
        let pair = call(Place::Pair {
            repo: "/work/app".into(),
        });
        assert_eq!(
            (pair.kind.as_str(), pair.repo.as_str()),
            ("pair", "/work/app")
        );
        assert!(pair.chat_id.is_empty());
        assert!(pair.pr.as_option().is_none());
    }
}
