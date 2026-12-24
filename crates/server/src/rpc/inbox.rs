use super::*;
use crate::local::inbox::Message;
use crate::local::ledger::Actor;

pub struct InboxSvc {
    pub inbox: crate::local::inbox::Inbox,
}

impl InboxService for InboxSvc {
    async fn watch_inbox(
        &self,
        _: RequestContext,
        _: ServiceRequest<'_, WatchInboxRequest>,
    ) -> ServiceResult<ServiceStream<WatchInboxResponse>> {
        let lists =
            futures::stream::unfold((self.inbox.watch(), true), |(mut rx, first)| async move {
                if !first {
                    rx.changed().await.ok()?;
                }
                let r = rx.borrow_and_update().clone();
                Some((Ok(r), (rx, false)))
            });
        Response::stream_ok(lists)
    }

    async fn start_thread(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StartThreadRequest>,
    ) -> ServiceResult<StartThreadResponse> {
        let r = request.to_owned_message();
        let message = Message {
            actor: Actor::Reader,
            body: r.body,
            tags: r.tags,
            questions: vec![],
            info: false,
        };
        let sent = self
            .inbox
            .start_thread(&r.repo, None, &r.subject, message)
            .await
            .map_err(app_error)?;
        Response::ok(StartThreadResponse {
            thread_id: sent.thread_id,
            ..Default::default()
        })
    }

    async fn send_message(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SendMessageRequest>,
    ) -> ServiceResult<SendMessageResponse> {
        let r = request.to_owned_message();
        let message = Message {
            actor: Actor::Reader,
            body: r.body,
            tags: r.tags,
            questions: vec![],
            info: false,
        };
        let sent = self
            .inbox
            .send(&r.thread_id, message)
            .await
            .map_err(app_error)?;
        Response::ok(SendMessageResponse {
            message_id: sent.message_id,
            ..Default::default()
        })
    }

    async fn answer_questions(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, AnswerQuestionsRequest>,
    ) -> ServiceResult<AnswerQuestionsResponse> {
        let r = request.to_owned_message();
        let answers = r
            .answers
            .into_iter()
            .map(|a| (a.question_id, a.option_ids))
            .collect();
        self.inbox
            .answer(&r.message_id, answers)
            .await
            .map_err(app_error)?;
        Response::ok(AnswerQuestionsResponse::default())
    }

    async fn release_message(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, ReleaseMessageRequest>,
    ) -> ServiceResult<ReleaseMessageResponse> {
        let r = request.to_owned_message();
        self.inbox.release(&r.message_id).await.map_err(app_error)?;
        Response::ok(ReleaseMessageResponse::default())
    }

    async fn close_thread(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CloseThreadRequest>,
    ) -> ServiceResult<CloseThreadResponse> {
        let r = request.to_owned_message();
        self.inbox.close(&r.thread_id).await.map_err(app_error)?;
        Response::ok(CloseThreadResponse::default())
    }

    async fn rerun_ci(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, RerunCiRequest>,
    ) -> ServiceResult<RerunCiResponse> {
        let r = request.to_owned_message();
        let how = self.inbox.rerun_ci(&r.id).await.map_err(app_error)?;
        Response::ok(RerunCiResponse {
            how,
            ..Default::default()
        })
    }
}
