use super::*;
use crate::ai::pair::{ArchiveHit, Pair, Snapshot, Turn};
use crate::proto::anvil::v1 as pb;
use anvil_core::ai::pair::{Role, TurnState};

pub struct PairSvc {
    pub pair: Pair,
}

fn wire_role(role: Role) -> pb::PairRole {
    match role {
        Role::Reader => pb::PairRole::PAIR_ROLE_READER,
        Role::Pair => pb::PairRole::PAIR_ROLE_PAIR,
    }
}

fn wire_state(state: TurnState) -> pb::PairTurnState {
    match state {
        TurnState::Done => pb::PairTurnState::PAIR_TURN_STATE_DONE,
        TurnState::Running => pb::PairTurnState::PAIR_TURN_STATE_RUNNING,
        TurnState::Stopped => pb::PairTurnState::PAIR_TURN_STATE_STOPPED,
        TurnState::Error => pb::PairTurnState::PAIR_TURN_STATE_ERROR,
    }
}

fn wire_turn(t: &Turn) -> pb::PairTurn {
    pb::PairTurn {
        id: t.id.clone(),
        role: buffa::EnumValue::Known(wire_role(t.role)),
        text: t.text.clone(),
        attachments: t
            .attachments
            .iter()
            .map(|a| pb::PairAttachment {
                path: a.path.clone(),
                start_line: a.start_line,
                end_line: a.end_line,
                text: a.text.clone(),
                ..Default::default()
            })
            .collect(),
        sources: t
            .sources
            .iter()
            .map(|s| pb::PairSource {
                url: s.url.clone(),
                title: s.title.clone(),
                ..Default::default()
            })
            .collect(),
        links: t
            .links
            .iter()
            .map(|l| pb::PairLink {
                url: l.url.clone(),
                fetched: l.fetched,
                source_index: l.source_index,
                ..Default::default()
            })
            .collect(),
        unsourced: t.unsourced,
        state: buffa::EnumValue::Known(wire_state(t.state)),
        created_ms: t.created_ms,
        updated_ms: t.updated_ms,
        ..Default::default()
    }
}

fn wire_snapshot(s: &Snapshot) -> pb::WatchPairResponse {
    pb::WatchPairResponse {
        turns: s.turns.iter().map(wire_turn).collect(),
        running: s.running,
        error: s.error.clone(),
        ..Default::default()
    }
}

fn wire_hit(hit: &ArchiveHit) -> pb::PairArchiveHit {
    pb::PairArchiveHit {
        path: hit.path.clone(),
        turn_id: hit.turn_id.clone(),
        snippet: hit.snippet.clone(),
        created_ms: hit.created_ms,
        ..Default::default()
    }
}

impl PairService for PairSvc {
    async fn watch_pair(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, WatchPairRequest>,
    ) -> ServiceResult<ServiceStream<WatchPairResponse>> {
        let path = request.to_owned_message().path;
        let (initial, rx) = self.pair.watch(&path).await.map_err(app_error)?;
        let states = futures::stream::unfold((Some(initial), rx), |(first, mut rx)| async move {
            let snap = match first {
                Some(s) => s,
                None => {
                    if rx.changed().await.is_err() {
                        return None;
                    }
                    rx.borrow_and_update().clone()
                }
            };
            Some((Ok(wire_snapshot(&snap)), (None, rx)))
        });
        Response::stream_ok(states)
    }

    async fn ask(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, AskRequest>,
    ) -> ServiceResult<AskResponse> {
        let msg = request.to_owned_message();
        let attachments = msg
            .attachments
            .iter()
            .map(|a| anvil_core::ai::pair::Attachment {
                path: a.path.clone(),
                start_line: a.start_line,
                end_line: a.end_line,
                text: a.text.clone(),
            })
            .collect();
        let turn_id = self
            .pair
            .ask(&msg.path, &msg.text, attachments, &msg.model)
            .await
            .map_err(app_error)?;
        Response::ok(AskResponse {
            turn_id,
            ..Default::default()
        })
    }

    async fn stop_pair(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StopPairRequest>,
    ) -> ServiceResult<StopPairResponse> {
        let path = request.to_owned_message().path;
        self.pair.stop(&path).await.map_err(app_error)?;
        Response::ok(StopPairResponse::default())
    }

    async fn open_pair(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, OpenPairRequest>,
    ) -> ServiceResult<OpenPairResponse> {
        let msg = request.to_owned_message();
        let (chat_id, model) = self
            .pair
            .open(&msg.path, &msg.model)
            .await
            .map_err(app_error)?;
        Response::ok(OpenPairResponse {
            chat_id,
            model,
            ..Default::default()
        })
    }

    async fn clear_pair(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ClearPairRequest>,
    ) -> ServiceResult<ClearPairResponse> {
        let path = request.to_owned_message().path;
        self.pair.clear(&path).await.map_err(app_error)?;
        Response::ok(ClearPairResponse::default())
    }

    async fn search_archive(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SearchArchiveRequest>,
    ) -> ServiceResult<SearchArchiveResponse> {
        let query = request.to_owned_message().query;
        let hits = self.pair.search_archive(&query).await.map_err(app_error)?;
        Response::ok(SearchArchiveResponse {
            hits: hits.iter().map(wire_hit).collect(),
            ..Default::default()
        })
    }
}
