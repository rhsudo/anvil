use super::*;

pub struct GuideSvc {
    pub guides: crate::ai::guide::Guides,
}

impl GuideService for GuideSvc {
    async fn get_setup(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GetSetupRequest>,
    ) -> ServiceResult<GetSetupResponse> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        let response = self.guides.setup(&repo, number).await.map_err(app_error)?;
        Response::ok(response)
    }

    async fn watch_guide(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, WatchGuideRequest>,
    ) -> ServiceResult<ServiceStream<WatchGuideResponse>> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        let rx = self.guides.watch(&repo, number).await.map_err(app_error)?;
        // The state now, then each change (a fast run of changes arrives as its latest).
        let states = futures::stream::unfold((rx, true), |(mut rx, first)| async move {
            if !first && rx.changed().await.is_err() {
                return None;
            }
            let state = rx.borrow_and_update().clone();
            Some((Ok(state), (rx, false)))
        });
        Response::stream_ok(states)
    }

    async fn generate(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, GenerateRequest>,
    ) -> ServiceResult<GenerateResponse> {
        let r = request.to_owned_message();
        let (repo, number) = pr_ref(r.pr.as_option())?;
        let options =
            crate::ai::guide::options_of(r.options.as_option().unwrap_or(&GuideOptions::default()));
        self.guides
            .generate(&repo, number, options)
            .await
            .map_err(app_error)?;
        Response::ok(GenerateResponse::default())
    }

    async fn cancel(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, CancelRequest>,
    ) -> ServiceResult<CancelResponse> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        self.guides.cancel(&repo, number).await.map_err(app_error)?;
        Response::ok(CancelResponse::default())
    }

    async fn draw_pictures(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, DrawPicturesRequest>,
    ) -> ServiceResult<DrawPicturesResponse> {
        let (repo, number) = pr_ref(request.to_owned_message().pr.as_option())?;
        self.guides
            .draw_again(&repo, number)
            .await
            .map_err(app_error)?;
        Response::ok(DrawPicturesResponse::default())
    }

    async fn set_reviewed(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SetReviewedRequest>,
    ) -> ServiceResult<SetReviewedResponse> {
        let r = request.to_owned_message();
        let (repo, number) = pr_ref(r.pr.as_option())?;
        self.guides
            .set_reviewed(&repo, number, r.section as usize, r.reviewed)
            .await
            .map_err(app_error)?;
        Response::ok(SetReviewedResponse::default())
    }
}
