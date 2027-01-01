use super::*;
use crate::local::issues::{LaneEdit, MilestoneEdit, due_day};
use crate::local::ledger::Actor;
use anvil_core::local::issue::Evidence;

pub struct IssueSvc {
    pub issues: crate::local::issues::Issues,
    pub terminals: crate::local::terminals::Terminals,
    /// Anvil's data folder (beside the database): Start work's worktrees go in it.
    pub data: std::path::PathBuf,
    pub held_ups: crate::local::held_up::HeldUps,
}

impl IssueSvc {
    /// The reader's change to lane `id`: the lane after it.
    async fn edit_lane(&self, id: i64, edit: LaneEdit) -> Result<Lane, ConnectError> {
        let lanes = self
            .issues
            .edit_lane(Actor::Reader, id, edit)
            .await
            .map_err(app_error)?;
        Ok(lanes.into_iter().find(|l| l.id == id).unwrap_or_default())
    }
}

impl IssueService for IssueSvc {
    async fn watch_proposals(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, WatchProposalsRequest>,
    ) -> ServiceResult<ServiceStream<WatchProposalsResponse>> {
        let rx = self.issues.watch();
        let lists = futures::stream::unfold((rx, true), |(mut rx, first)| async move {
            if !first && rx.changed().await.is_err() {
                return None;
            }
            let r = rx.borrow_and_update().clone();
            Some((Ok(r), (rx, false)))
        });
        Response::stream_ok(lists)
    }

    async fn decide_proposal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, DecideProposalRequest>,
    ) -> ServiceResult<DecideProposalResponse> {
        let r = request.to_owned_message();
        let decision = r.decision.as_known().unwrap_or_default();
        self.issues
            .decide(
                &r.session_id,
                &r.card,
                decision,
                &r.feedback,
                crate::local::ledger::Actor::Reader,
            )
            .await
            .map_err(app_error)?;
        Response::ok(DecideProposalResponse::default())
    }

    async fn list_issues(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ListIssuesRequest>,
    ) -> ServiceResult<ListIssuesResponse> {
        let r = request.to_owned_message();
        let issues = self.issues.list(r.archived).await.map_err(app_error)?;
        Response::ok(ListIssuesResponse {
            issues,
            ..Default::default()
        })
    }

    async fn get_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetIssueRequest>,
    ) -> ServiceResult<GetIssueResponse> {
        let r = request.to_owned_message();
        let mut got = self.issues.get(&r.id).await.map_err(app_error)?;
        self.held_ups.fill(&mut got).await;
        Response::ok(got)
    }

    async fn save_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SaveIssueRequest>,
    ) -> ServiceResult<SaveIssueResponse> {
        let r = request.to_owned_message();
        let issue = self.issues.save(&r.id).await.map_err(app_error)?;
        Response::ok(SaveIssueResponse {
            issue: Some(issue).into(),
            ..Default::default()
        })
    }

    async fn set_issue_lane(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetIssueLaneRequest>,
    ) -> ServiceResult<SetIssueLaneResponse> {
        let r = request.to_owned_message();
        let priority = crate::local::issues::priority(&r.priority).map_err(app_error)?;
        let issue = self
            .issues
            .set_lane(Actor::Reader, &r.id, r.lane_id, priority)
            .await
            .map_err(app_error)?;
        Response::ok(SetIssueLaneResponse {
            issue: Some(issue).into(),
            ..Default::default()
        })
    }

    async fn list_milestones(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ListMilestonesRequest>,
    ) -> ServiceResult<ListMilestonesResponse> {
        Response::ok(ListMilestonesResponse {
            milestones: self.issues.milestones().await.map_err(app_error)?,
            ..Default::default()
        })
    }

    async fn create_milestone(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CreateMilestoneRequest>,
    ) -> ServiceResult<CreateMilestoneResponse> {
        let r = request.to_owned_message();
        let milestone = self
            .issues
            .create_milestone(Actor::Reader, &r.name)
            .await
            .map_err(app_error)?;
        Response::ok(CreateMilestoneResponse {
            milestone: Some(milestone).into(),
            ..Default::default()
        })
    }

    async fn update_milestone(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, UpdateMilestoneRequest>,
    ) -> ServiceResult<UpdateMilestoneResponse> {
        use crate::proto::anvil::v1::__buffa::oneof::update_milestone_request::Change;
        let r = request.to_owned_message();
        let edit = match r.change {
            Some(Change::Name(name)) => MilestoneEdit::Rename(name),
            Some(Change::Goal(goal)) => MilestoneEdit::Goal(goal),
            Some(Change::Due(day)) => MilestoneEdit::Due(due_day(&day).map_err(app_error)?),
            Some(Change::Position(to)) => MilestoneEdit::Move(to),
            Some(Change::Completed(true)) => MilestoneEdit::Complete,
            Some(Change::Completed(false)) => MilestoneEdit::Reopen,
            None => {
                return Err(app_error(AppError::Invalid(
                    "Say what to change: its name, goal, due day, place, or whether it is completed.".into(),
                )));
            }
        };
        let milestones = self
            .issues
            .edit_milestone(Actor::Reader, r.id, edit)
            .await
            .map_err(app_error)?;
        Response::ok(UpdateMilestoneResponse {
            milestones,
            ..Default::default()
        })
    }

    async fn set_issue_milestone(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetIssueMilestoneRequest>,
    ) -> ServiceResult<SetIssueMilestoneResponse> {
        let r = request.to_owned_message();
        let issue = self
            .issues
            .set_milestone(Actor::Reader, &r.id, r.milestone_id)
            .await
            .map_err(app_error)?;
        Response::ok(SetIssueMilestoneResponse {
            issue: Some(issue).into(),
            ..Default::default()
        })
    }

    async fn list_lanes(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ListLanesRequest>,
    ) -> ServiceResult<ListLanesResponse> {
        let r = request.to_owned_message();
        let lanes = self
            .issues
            .lanes(&r.cwd, r.archived, true)
            .await
            .map_err(app_error)?;
        Response::ok(ListLanesResponse {
            lanes,
            ..Default::default()
        })
    }

    async fn create_lane(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CreateLaneRequest>,
    ) -> ServiceResult<CreateLaneResponse> {
        let r = request.to_owned_message();
        let lane = self
            .issues
            .create_lane(Actor::Reader, &r.cwd, &r.name)
            .await
            .map_err(app_error)?;
        Response::ok(CreateLaneResponse {
            lane: Some(lane).into(),
            ..Default::default()
        })
    }

    async fn get_lane(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetLaneRequest>,
    ) -> ServiceResult<GetLaneResponse> {
        let r = request.to_owned_message();
        Response::ok(self.issues.lane(r.id).await.map_err(app_error)?)
    }

    async fn rename_lane(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, RenameLaneRequest>,
    ) -> ServiceResult<RenameLaneResponse> {
        let r = request.to_owned_message();
        let lane = self.edit_lane(r.id, LaneEdit::Rename(r.name)).await?;
        Response::ok(RenameLaneResponse {
            lane: Some(lane).into(),
            ..Default::default()
        })
    }

    async fn set_lane_goal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetLaneGoalRequest>,
    ) -> ServiceResult<SetLaneGoalResponse> {
        let r = request.to_owned_message();
        let lane = self.edit_lane(r.id, LaneEdit::Goal(r.goal)).await?;
        Response::ok(SetLaneGoalResponse {
            lane: Some(lane).into(),
            ..Default::default()
        })
    }

    async fn move_lane(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, MoveLaneRequest>,
    ) -> ServiceResult<MoveLaneResponse> {
        let r = request.to_owned_message();
        let lanes = self
            .issues
            .edit_lane(Actor::Reader, r.id, LaneEdit::Move(r.position))
            .await
            .map_err(app_error)?;
        Response::ok(MoveLaneResponse {
            lanes,
            ..Default::default()
        })
    }

    async fn archive_lane(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ArchiveLaneRequest>,
    ) -> ServiceResult<ArchiveLaneResponse> {
        let r = request.to_owned_message();
        let lane = self.edit_lane(r.id, LaneEdit::Archive).await?;
        Response::ok(ArchiveLaneResponse {
            lane: Some(lane).into(),
            ..Default::default()
        })
    }

    async fn restore_lane(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, RestoreLaneRequest>,
    ) -> ServiceResult<RestoreLaneResponse> {
        let r = request.to_owned_message();
        let lane = self.edit_lane(r.id, LaneEdit::Restore).await?;
        Response::ok(RestoreLaneResponse {
            lane: Some(lane).into(),
            ..Default::default()
        })
    }

    async fn set_issue_state(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetIssueStateRequest>,
    ) -> ServiceResult<SetIssueStateResponse> {
        let r = request.to_owned_message();
        let evidence = match r.evidence_kind.as_str() {
            "" => None,
            "note" => Some(Evidence::Note(r.evidence)),
            "pr" => Some(Evidence::Pr(r.evidence)),
            k => {
                return Err(app_error(AppError::Invalid(format!(
                    "No evidence kind {k}."
                ))));
            }
        };
        let issue = self
            .issues
            .set_state(Actor::Reader, &r.id, &r.state, &r.reason, evidence)
            .await
            .map_err(app_error)?;
        Response::ok(SetIssueStateResponse {
            issue: Some(issue).into(),
            ..Default::default()
        })
    }

    async fn add_issue_comment(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, AddIssueCommentRequest>,
    ) -> ServiceResult<AddIssueCommentResponse> {
        let r = request.to_owned_message();
        self.issues
            .comment(Actor::Reader, &r.id, &r.body)
            .await
            .map_err(app_error)?;
        Response::ok(AddIssueCommentResponse::default())
    }

    async fn set_issue_ready(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetIssueReadyRequest>,
    ) -> ServiceResult<SetIssueReadyResponse> {
        let r = request.to_owned_message();
        let issue = self
            .issues
            .set_ready(&r.id, r.ready)
            .await
            .map_err(app_error)?;
        Response::ok(SetIssueReadyResponse {
            issue: Some(issue).into(),
            ..Default::default()
        })
    }

    async fn set_issue_type(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetIssueTypeRequest>,
    ) -> ServiceResult<SetIssueTypeResponse> {
        let r = request.to_owned_message();
        let issue = self
            .issues
            .set_type(&r.id, &r.r#type)
            .await
            .map_err(app_error)?;
        Response::ok(SetIssueTypeResponse {
            issue: Some(issue).into(),
            ..Default::default()
        })
    }

    async fn edit_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, EditIssueRequest>,
    ) -> ServiceResult<EditIssueResponse> {
        let r = request.to_owned_message();
        let issue = self
            .issues
            .edit(Actor::Reader, &r.id, r.title, r.body)
            .await
            .map_err(app_error)?;
        Response::ok(EditIssueResponse {
            issue: Some(issue).into(),
            ..Default::default()
        })
    }

    async fn create_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CreateIssueRequest>,
    ) -> ServiceResult<CreateIssueResponse> {
        let r = request.to_owned_message();
        if r.body.trim().is_empty() {
            return Err(app_error(AppError::Invalid(
                "The issue needs a body.".into(),
            )));
        }
        if !std::path::Path::new(&r.cwd).is_dir() {
            return Err(app_error(AppError::Invalid(format!(
                "Not a folder: {}",
                r.cwd
            ))));
        }
        let issue = self
            .issues
            .create(crate::local::issues::NewIssue {
                actor: Actor::Reader,
                session: String::new(),
                kind: String::new(),
                cwd: r.cwd,
                r#type: r.r#type,
                title: r.title,
                body: r.body,
                goal: String::new(),
                replaces: String::new(),
            })
            .await
            .map_err(app_error)?;
        Response::ok(CreateIssueResponse {
            issue: Some(issue).into(),
            ..Default::default()
        })
    }

    async fn archive_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ArchiveIssueRequest>,
    ) -> ServiceResult<ArchiveIssueResponse> {
        let r = request.to_owned_message();
        let issue = self
            .issues
            .set_archived(&r.id, true)
            .await
            .map_err(app_error)?;
        Response::ok(ArchiveIssueResponse {
            issue: Some(issue).into(),
            ..Default::default()
        })
    }

    async fn unarchive_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, UnarchiveIssueRequest>,
    ) -> ServiceResult<UnarchiveIssueResponse> {
        let r = request.to_owned_message();
        let issue = self
            .issues
            .set_archived(&r.id, false)
            .await
            .map_err(app_error)?;
        Response::ok(UnarchiveIssueResponse {
            issue: Some(issue).into(),
            ..Default::default()
        })
    }

    async fn watch_issue(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, WatchIssueRequest>,
    ) -> ServiceResult<ServiceStream<WatchIssueResponse>> {
        let id = request.to_owned_message().id;
        // Subscribed before the first read: a change committed during it wakes the stream for one more read.
        let rx = self.issues.changes();
        // The first read fails here, as a plain error, for an issue that doesn't exist.
        let first = self.issues.get(&id).await.map_err(app_error)?;
        // Opening an issue checks its linked PRs; a close it makes reaches this stream.
        let (check, at) = (self.issues.clone(), id.clone());
        tokio::spawn(async move {
            if let Err(e) = check.check_links(&at).await {
                eprintln!("anvil: checking an issue's linked PRs failed: {e:?}");
            }
        });
        let of = (self.issues.clone(), self.held_ups.clone());
        let reads = futures::stream::unfold(
            (of, rx, id, Some(first)),
            |(of, mut rx, id, first)| async move {
                let mut got = match first {
                    Some(g) => Ok(g),
                    None => {
                        rx.changed().await.ok()?;
                        rx.borrow_and_update();
                        of.0.get(&id).await.map_err(app_error)
                    }
                };
                if let Ok(got) = &mut got {
                    of.1.fill(got).await;
                }
                let item = got.map(|g| WatchIssueResponse {
                    issue: Some(g).into(),
                    ..Default::default()
                });
                Some((item, (of, rx, id, None)))
            },
        );
        Response::stream_ok(reads)
    }

    async fn link_issue_pr(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, LinkIssuePrRequest>,
    ) -> ServiceResult<LinkIssuePrResponse> {
        let r = request.to_owned_message();
        self.issues
            .link_url(Actor::Reader, &r.id, &r.url)
            .await
            .map_err(app_error)?;
        Response::ok(LinkIssuePrResponse::default())
    }

    async fn start_work(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StartWorkRequest>,
    ) -> ServiceResult<StartWorkResponse> {
        let r = request.to_owned_message();
        let s = crate::local::issues::start::start_work(
            &self.issues,
            &self.terminals,
            &self.data,
            &r.id,
        )
        .await
        .map_err(app_error)?;
        Response::ok(StartWorkResponse {
            issue: Some(s.issue).into(),
            session_id: s.session_id,
            branch: s.branch,
            worktree: s.worktree,
            ..Default::default()
        })
    }
    async fn list_anvil_projects(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ListAnvilProjectsRequest>,
    ) -> ServiceResult<ListAnvilProjectsResponse> {
        let projects = self.issues.projects().await.map_err(app_error)?;
        Response::ok(ListAnvilProjectsResponse {
            projects,
            ..Default::default()
        })
    }

    async fn create_project(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CreateProjectRequest>,
    ) -> ServiceResult<CreateProjectResponse> {
        let r = request.to_owned_message();
        let project = self
            .issues
            .create_project(Actor::Reader, &r.name, &r.prefix)
            .await
            .map_err(app_error)?;
        Response::ok(CreateProjectResponse {
            project: Some(project).into(),
            ..Default::default()
        })
    }

    async fn link_project_repo(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, LinkProjectRepoRequest>,
    ) -> ServiceResult<LinkProjectRepoResponse> {
        let r = request.to_owned_message();
        let project = self
            .issues
            .link_repo(Actor::Reader, r.project_id, &r.path)
            .await
            .map_err(app_error)?;
        Response::ok(LinkProjectRepoResponse {
            project: Some(project).into(),
            ..Default::default()
        })
    }

    async fn unlink_project_repo(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, UnlinkProjectRepoRequest>,
    ) -> ServiceResult<UnlinkProjectRepoResponse> {
        let r = request.to_owned_message();
        self.issues
            .unlink_repo(Actor::Reader, &r.path)
            .await
            .map_err(app_error)?;
        Response::ok(UnlinkProjectRepoResponse::default())
    }
}
