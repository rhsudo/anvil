use super::*;

pub struct AiReviewSvc {
    pub reviews: crate::ai::review::AiReviews,
}

impl AiReviewService for AiReviewSvc {
    async fn get_ai_review_setup(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetAiReviewSetupRequest>,
    ) -> ServiceResult<GetAiReviewSetupResponse> {
        let (repo, _) = pr_ref(request.to_owned_message().pr.as_option())?;
        Response::ok(self.reviews.setup(&repo).await.map_err(app_error)?)
    }

    async fn watch_ai_review(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, WatchAiReviewRequest>,
    ) -> ServiceResult<ServiceStream<WatchAiReviewResponse>> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        let (_, rx) = self.reviews.watch(&repo, number).await.map_err(app_error)?;
        let states = futures::stream::unfold((rx, true), |(mut rx, first)| async move {
            if !first && rx.changed().await.is_err() {
                return None;
            }
            let state = rx.borrow_and_update().clone();
            Some((Ok(state), (rx, false)))
        });
        Response::stream_ok(states)
    }

    async fn start_ai_review(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, StartAiReviewRequest>,
    ) -> ServiceResult<StartAiReviewResponse> {
        let r = request.to_owned_message();
        let (repo, number) = pr_ref(r.pr.as_option())?;
        let o = r.options.as_option().cloned().unwrap_or_default();
        let options = crate::ai::review::Options {
            model: o.model,
            thinking: o.thinking,
            prompt: o.prompt,
        };
        self.reviews
            .start(&repo, number, options, "")
            .await
            .map_err(app_error)?;
        Response::ok(StartAiReviewResponse::default())
    }

    async fn cancel_ai_review(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CancelAiReviewRequest>,
    ) -> ServiceResult<CancelAiReviewResponse> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        self.reviews
            .cancel(&repo, number)
            .await
            .map_err(app_error)?;
        Response::ok(CancelAiReviewResponse::default())
    }

    async fn get_review_markdown(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetReviewMarkdownRequest>,
    ) -> ServiceResult<GetReviewMarkdownResponse> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        let text = self
            .reviews
            .markdown(&repo, number)
            .await
            .map_err(app_error)?;
        Response::ok(GetReviewMarkdownResponse {
            text,
            ..Default::default()
        })
    }
}
