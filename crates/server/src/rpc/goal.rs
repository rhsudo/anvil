use super::*;
use anvil_core::local::goal::{Prs, SetupBy};

pub struct GoalSvc {
    pub goals: crate::local::goals::Goals,
    pub inbox: crate::local::inbox::Inbox,
    pub notify: crate::local::notify::Notify,
    /// Quiet mode refuses every session start here, before the goal is touched.
    pub terminals: crate::local::terminals::Terminals,
}

/// The choice as sent; `None` when unset.
fn prs(p: Option<GoalPrs>) -> Option<Prs> {
    match p? {
        GoalPrs::GOAL_PRS_PER_GROUP => Some(Prs::PerGroup),
        GoalPrs::GOAL_PRS_WHOLE_GOAL => Some(Prs::WholeGoal),
        GoalPrs::GOAL_PRS_UNSPECIFIED => None,
    }
}

impl GoalService for GoalSvc {
    async fn start_setup(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StartSetupRequest>,
    ) -> ServiceResult<StartSetupResponse> {
        self.terminals.refuse_ai_start().map_err(app_error)?;
        let r = request.to_owned_message();
        let (goal, session_id) = self
            .goals
            .start_setup(&r.issue_id, &r.kind, &r.model, SetupBy::WorkSession)
            .await
            .map_err(app_error)?;
        Response::ok(StartSetupResponse {
            goal: Some(goal).into(),
            session_id,
            ..Default::default()
        })
    }

    async fn start_lane_setup(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StartLaneSetupRequest>,
    ) -> ServiceResult<StartLaneSetupResponse> {
        self.terminals.refuse_ai_start().map_err(app_error)?;
        let r = request.to_owned_message();
        let (goal, session_id) = self
            .goals
            .start_lane_setup(r.lane_id, &r.kind, &r.model)
            .await
            .map_err(app_error)?;
        Response::ok(StartLaneSetupResponse {
            goal: Some(goal).into(),
            session_id,
            ..Default::default()
        })
    }

    async fn get_lane_goal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetLaneGoalRequest>,
    ) -> ServiceResult<GetLaneGoalResponse> {
        let r = request.to_owned_message();
        Response::ok(self.goals.lane_goal(r.lane_id).await.map_err(app_error)?)
    }

    async fn decide_goal_proposal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, DecideGoalProposalRequest>,
    ) -> ServiceResult<DecideGoalProposalResponse> {
        let r = request.to_owned_message();
        let decision = r.decision.as_known().unwrap_or_default();
        self.goals
            .decide(crate::local::goals::goal::Decide {
                session: r.session_id,
                decision,
                feedback: r.feedback,
                result: r.json,
                conditions: r.conditions,
                prs: prs(r.prs.as_known()),
                by: crate::local::ledger::Actor::Reader,
            })
            .await
            .map_err(app_error)?;
        Response::ok(DecideGoalProposalResponse::default())
    }

    async fn list_goals(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, ListGoalsRequest>,
    ) -> ServiceResult<ListGoalsResponse> {
        let goals = self.goals.list().await.map_err(app_error)?;
        Response::ok(ListGoalsResponse {
            goals,
            ..Default::default()
        })
    }

    async fn get_goal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetGoalRequest>,
    ) -> ServiceResult<GetGoalResponse> {
        let mut got = self
            .goals
            .get(&request.to_owned_message().id)
            .await
            .map_err(app_error)?;
        // The goal page shows goal_status's rule, kept in one place.
        let inbox = self.inbox.watch().borrow().clone();
        got.waits_on_thread = crate::local::mcp::waiting_thread(&got, &inbox.threads)
            .map(|t| t.id.clone())
            .unwrap_or_default();
        Response::ok(got)
    }

    async fn check_goal_merges(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CheckGoalMergesRequest>,
    ) -> ServiceResult<CheckGoalMergesResponse> {
        self.goals
            .check_merges(&request.to_owned_message().id)
            .await
            .map_err(app_error)?;
        Response::ok(CheckGoalMergesResponse::default())
    }

    async fn end_goal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, EndGoalRequest>,
    ) -> ServiceResult<EndGoalResponse> {
        let r = request.to_owned_message();
        let goal = self
            .goals
            .end(&r.id, &r.reason, None)
            .await
            .map_err(app_error)?;
        Response::ok(EndGoalResponse {
            goal: Some(goal).into(),
            ..Default::default()
        })
    }

    async fn start_group(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StartGroupRequest>,
    ) -> ServiceResult<StartGroupResponse> {
        self.terminals.refuse_ai_start().map_err(app_error)?;
        let r = request.to_owned_message();
        let session_id = self
            .goals
            .start_group(&r.goal_id, i64::from(r.n), &r.kind, r.model, true)
            .await
            .map_err(app_error)?;
        Response::ok(StartGroupResponse {
            session_id,
            ..Default::default()
        })
    }

    async fn set_goal_prs(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetGoalPrsRequest>,
    ) -> ServiceResult<SetGoalPrsResponse> {
        let r = request.to_owned_message();
        let choice = prs(r.prs.as_known()).ok_or_else(|| {
            app_error(AppError::Invalid(
                "Choose one pull request per group, or one for the whole goal.".into(),
            ))
        })?;
        let goal = self
            .goals
            .set_prs(&r.goal_id, choice)
            .await
            .map_err(app_error)?;
        Response::ok(SetGoalPrsResponse {
            goal: Some(goal).into(),
            ..Default::default()
        })
    }

    async fn accept_correction(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, AcceptCorrectionRequest>,
    ) -> ServiceResult<AcceptCorrectionResponse> {
        let r = request.to_owned_message();
        self.goals
            .accept_correction(&r.goal_id, &r.issue_id)
            .await
            .map_err(app_error)?;
        Response::ok(AcceptCorrectionResponse::default())
    }

    async fn tick_step(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, TickStepRequest>,
    ) -> ServiceResult<TickStepResponse> {
        let r = request.to_owned_message();
        let session = self
            .goals
            .tick_step(&r.goal_id, &r.step_id, &r.reason)
            .await
            .map_err(app_error)?;
        if let Some(session) = session {
            self.notify.ticked(&session, &r.step_id, false);
        }
        Response::ok(TickStepResponse::default())
    }

    async fn stop_finish(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StopFinishRequest>,
    ) -> ServiceResult<StopFinishResponse> {
        let r = request.to_owned_message();
        self.goals
            .stop_finish(&r.goal_id)
            .await
            .map_err(app_error)?;
        Response::ok(StopFinishResponse::default())
    }

    async fn group_done(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GroupDoneRequest>,
    ) -> ServiceResult<GroupDoneResponse> {
        let r = request.to_owned_message();
        self.goals
            .group_done(&r.goal_id, i64::from(r.n))
            .await
            .map_err(app_error)?;
        Response::ok(GroupDoneResponse::default())
    }

    async fn continue_goal(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ContinueGoalRequest>,
    ) -> ServiceResult<ContinueGoalResponse> {
        self.terminals.refuse_ai_start().map_err(app_error)?;
        let r = request.to_owned_message();
        let (goal, session_id) = self
            .goals
            .continue_from(&r.id, &r.kind, &r.model)
            .await
            .map_err(app_error)?;
        Response::ok(ContinueGoalResponse {
            goal: Some(goal).into(),
            session_id,
            ..Default::default()
        })
    }

    async fn add_correction(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, AddCorrectionRequest>,
    ) -> ServiceResult<AddCorrectionResponse> {
        let r = request.to_owned_message();
        self.goals
            .add_correction(&r.id, &r.text, &r.replaces)
            .await
            .map_err(app_error)?;
        Response::ok(AddCorrectionResponse::default())
    }

    async fn one_shot(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, OneShotRequest>,
    ) -> ServiceResult<OneShotResponse> {
        self.terminals.refuse_ai_start().map_err(app_error)?;
        let r = request.to_owned_message();
        let (goal, session_id) = self
            .goals
            .one_shot(&r.issue_id, &r.kind, &r.model, r.open_pr)
            .await
            .map_err(app_error)?;
        Response::ok(OneShotResponse {
            goal: Some(goal).into(),
            session_id,
            ..Default::default()
        })
    }
}
