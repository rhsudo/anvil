use super::*;

use crate::itsaplan::{Itsaplan, MAX_SCOPES, Write};
use crate::local::ledger::Actor;
use crate::local::proposals::{Answer, ProposalKind};

pub struct ItsaplanSvc {
    pub itsaplan: Itsaplan,
    pub issues: crate::local::issues::Issues,
    /// One decision at a time: a second Approve finds the write made and its proposal gone, never writes twice.
    pub deciding: tokio::sync::Mutex<()>,
}

impl ItsaplanService for ItsaplanSvc {
    async fn get_status(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, GetStatusRequest>,
    ) -> ServiceResult<GetStatusResponse> {
        Response::ok(GetStatusResponse {
            status: self.itsaplan.status().await.map_err(app_error)?.into(),
            ..Default::default()
        })
    }

    async fn sign_in(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SignInRequest>,
    ) -> ServiceResult<SignInResponse> {
        let r = request.to_owned_message();
        let status = self.itsaplan.sign_in(&r.url, Secret(r.key)).await;
        Response::ok(SignInResponse {
            status: status.map_err(app_error)?.into(),
            ..Default::default()
        })
    }

    async fn sign_out(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, SignOutRequest>,
    ) -> ServiceResult<SignOutResponse> {
        Response::ok(SignOutResponse {
            status: self.itsaplan.sign_out().await.map_err(app_error)?.into(),
            ..Default::default()
        })
    }

    async fn list_projects(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ListProjectsRequest>,
    ) -> ServiceResult<ListProjectsResponse> {
        Response::ok(ListProjectsResponse {
            projects: self.itsaplan.projects().await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn get_project(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetProjectRequest>,
    ) -> ServiceResult<GetProjectResponse> {
        let key = request.to_owned_message().key;
        Response::ok(self.itsaplan.project(&key).await.map_err(app_error)?)
    }

    async fn get_itsaplan_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetItsaplanIssueRequest>,
    ) -> ServiceResult<GetItsaplanIssueResponse> {
        let id = request.to_owned_message().id;
        Response::ok(self.itsaplan.issue(id).await.map_err(app_error)?)
    }

    async fn track_itsaplan_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, TrackItsaplanIssueRequest>,
    ) -> ServiceResult<TrackItsaplanIssueResponse> {
        let id = request.to_owned_message().id;
        let tracked = self.itsaplan.tracked(id).await.map_err(app_error)?;
        Response::ok(TrackItsaplanIssueResponse {
            issue: Some(self.issues.track(tracked).await.map_err(app_error)?).into(),
            ..Default::default()
        })
    }

    async fn comment_itsaplan_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CommentItsaplanIssueRequest>,
    ) -> ServiceResult<CommentItsaplanIssueResponse> {
        let r = request.to_owned_message();
        self.itsaplan
            .comment(r.id, &r.body)
            .await
            .map_err(app_error)?;
        Response::ok(CommentItsaplanIssueResponse::default())
    }

    async fn move_itsaplan_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, MoveItsaplanIssueRequest>,
    ) -> ServiceResult<MoveItsaplanIssueResponse> {
        let r = request.to_owned_message();
        self.itsaplan
            .move_issue(r.id, r.column_id)
            .await
            .map_err(app_error)?;
        Response::ok(MoveItsaplanIssueResponse::default())
    }

    async fn decide_itsaplan_proposal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, DecideItsaplanProposalRequest>,
    ) -> ServiceResult<DecideItsaplanProposalResponse> {
        let r = request.to_owned_message();
        let decision = r.decision.as_known().unwrap_or_default();
        let _turn = self.deciding.lock().await;
        let board = self.issues.board();
        let p = board
            .get(&r.session_id)
            .await
            .map_err(app_error)?
            .filter(|p| ProposalKind::of(p) == Some(ProposalKind::Itsaplan));
        let Some(p) = p else {
            return Err(ConnectError::failed_precondition(
                "No itsaplan write is waiting in that session.",
            ));
        };
        let write: Write = serde_json::from_str(&p.json)
            .map_err(|e| ConnectError::internal(format!("The waiting write is unreadable: {e}")))?;
        let (made, note): (String, Option<Vec<(i64, serde_json::Value)>>) = match decision {
            Decision::DECISION_DENY => (String::new(), None),
            Decision::DECISION_APPROVE | Decision::DECISION_APPROVE_WITH_FEEDBACK => {
                // A refusal by itsaplan leaves the proposal waiting, for the reader to try again or deny.
                let (touched, made) = self.itsaplan.apply(&write).await.map_err(app_error)?;
                let notes = touched
                    .into_iter()
                    .map(|(id, key)| {
                        (
                            id,
                            serde_json::json!({ "write": write, "key": key, "made": made }),
                        )
                    })
                    .collect();
                (made, Some(notes))
            }
            _ => return Err(ConnectError::invalid_argument("Choose a decision.")),
        };
        // Answered as soon as the write is made: a proposal left waiting would be approved, and written, twice.
        let answer = Answer::Decided {
            decision,
            feedback: r.feedback.trim().to_owned(),
            json: made,
        };
        board
            .answer(&r.session_id, p.n, answer)
            .await
            .map_err(app_error)?;
        for (id, to) in note.unwrap_or_default() {
            let actor = Actor::Session(r.session_id.clone());
            // The write stands either way; only its line in the Anvil issue's history is missing.
            if let Err(e) = self.issues.note_itsaplan(actor, id, to).await {
                eprintln!("anvil: noting an itsaplan write in its issue's history failed: {e:?}");
            }
        }
        Response::ok(DecideItsaplanProposalResponse::default())
    }

    async fn get_document(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetDocumentRequest>,
    ) -> ServiceResult<GetDocumentResponse> {
        let r = request.to_owned_message();
        let (title, html, version) = self
            .itsaplan
            .document(&r.project, r.id)
            .await
            .map_err(app_error)?;
        Response::ok(GetDocumentResponse {
            title,
            html,
            version,
            ..Default::default()
        })
    }

    async fn suggest_link(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SuggestLinkRequest>,
    ) -> ServiceResult<SuggestLinkResponse> {
        let path = request.to_owned_message().path;
        let (projects, matched) = self.itsaplan.suggest(&path).await.map_err(app_error)?;
        Response::ok(SuggestLinkResponse {
            projects,
            matched,
            ..Default::default()
        })
    }

    async fn link_repository(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, LinkRepositoryRequest>,
    ) -> ServiceResult<LinkRepositoryResponse> {
        let r = request.to_owned_message();
        Response::ok(LinkRepositoryResponse {
            link: self
                .itsaplan
                .link(&r.path, &r.project)
                .await
                .map_err(app_error)?
                .into(),
            ..Default::default()
        })
    }

    async fn unlink_repository(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, UnlinkRepositoryRequest>,
    ) -> ServiceResult<UnlinkRepositoryResponse> {
        let path = request.to_owned_message().path;
        self.itsaplan.unlink(&path).await.map_err(app_error)?;
        Response::ok(UnlinkRepositoryResponse::default())
    }

    async fn list_links(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ListLinksRequest>,
    ) -> ServiceResult<ListLinksResponse> {
        Response::ok(ListLinksResponse {
            links: self.itsaplan.links().await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn list_assigned(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ListAssignedRequest>,
    ) -> ServiceResult<ListAssignedResponse> {
        Response::ok(ListAssignedResponse {
            issues: self.itsaplan.assigned().await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn watch_itsaplan(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, WatchItsaplanRequest>,
    ) -> ServiceResult<ServiceStream<WatchItsaplanResponse>> {
        let scopes = request.to_owned_message().scopes;
        if scopes.is_empty() || scopes.len() > MAX_SCOPES {
            return Err(ConnectError::invalid_argument(format!(
                "Watch 1 to {MAX_SCOPES} scopes."
            )));
        }
        // Signed out, a refusal (not a stream that just ends), so the page stops asking.
        self.itsaplan.ready().await.map_err(app_error)?;
        let changes = self.itsaplan.watch(scopes).map(|changed| {
            Ok(WatchItsaplanResponse {
                changed,
                ..Default::default()
            })
        });
        Response::stream_ok(changes)
    }
}
