use super::*;
use crate::search::actor::{Fetch, Search, SearchActor};
use crate::search::fetch::FetchError;
use anvil_core::search::SearchResponse as CoreSearchResponse;

pub struct SearchSvc {
    pub actor: Handle<SearchActor>,
}

impl SearchService for SearchSvc {
    async fn search(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, SearchRequest>,
    ) -> ServiceResult<SearchResponse> {
        let query = request.to_owned_message().query;
        let response = self
            .actor
            .send(Search { query })
            .await
            .map_err(unavailable)?
            .map_err(app_error)?;
        Response::ok(convert_response(response))
    }

    async fn fetch(
        &self,
        _: RequestContext,
        request: ServiceRequest<'_, FetchRequest>,
    ) -> ServiceResult<FetchResponse> {
        use crate::proto::anvil::v1::__buffa::oneof::fetch_response::Outcome;
        let urls = vec![request.to_owned_message().url];
        let fetched = self
            .actor
            .send(Fetch { urls })
            .await
            .map_err(unavailable)?
            .pop()
            .ok_or_else(|| internal("no page returned"))?;
        let outcome = match fetched.result {
            Ok(page) => {
                let url = url::Url::parse(&page.url).map_err(internal)?;
                let html = anvil_core::markdown::render_page(&page.markdown, &url, 3);
                Outcome::from(FetchedPage {
                    title: page.title,
                    url: page.url,
                    markdown: page.markdown,
                    html,
                    thin: page.thin,
                    ..Default::default()
                })
            }
            Err(error) => Outcome::from(FetchFailure {
                message: error.to_string(),
                reason: buffa::EnumValue::Known(wire_failure(&error)),
                ..Default::default()
            }),
        };
        Response::ok(FetchResponse {
            outcome: Some(outcome),
            ..Default::default()
        })
    }
}

fn convert_response(response: CoreSearchResponse) -> SearchResponse {
    SearchResponse {
        results: response
            .results
            .into_iter()
            .map(|r| SearchResult {
                title: r.title,
                url: r.url,
                snippet: r.snippet,
                engines: r
                    .engines
                    .into_iter()
                    .map(|engine| buffa::EnumValue::Known(wire_engine(engine)))
                    .collect(),
                ..Default::default()
            })
            .collect(),
        answered: response
            .answered
            .into_iter()
            .map(|engine| buffa::EnumValue::Known(wire_engine(engine)))
            .collect(),
        benched: response
            .benched
            .into_iter()
            .map(|b| BenchedEngine {
                engine: buffa::EnumValue::Known(wire_engine(b.engine)),
                reason: buffa::EnumValue::Known(wire_reason(b.reason)),
                retry_seconds: b.retry_seconds.try_into().unwrap_or(u32::MAX),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

fn wire_engine(engine: anvil_core::search::Engine) -> crate::proto::anvil::v1::Engine {
    use crate::proto::anvil::v1::Engine as Wire;
    match engine {
        anvil_core::search::Engine::Bing => Wire::ENGINE_BING,
        anvil_core::search::Engine::RightDao => Wire::ENGINE_RIGHTDAO,
        anvil_core::search::Engine::DuckDuckGo => Wire::ENGINE_DUCKDUCKGO,
    }
}

fn wire_reason(reason: anvil_core::search::BenchReason) -> crate::proto::anvil::v1::BenchReason {
    use crate::proto::anvil::v1::BenchReason as Wire;
    match reason {
        anvil_core::search::BenchReason::Captcha => Wire::BENCH_REASON_CAPTCHA,
        anvil_core::search::BenchReason::Refused => Wire::BENCH_REASON_REFUSED,
        anvil_core::search::BenchReason::RateLimited => Wire::BENCH_REASON_RATE_LIMITED,
        anvil_core::search::BenchReason::Unreachable => Wire::BENCH_REASON_UNREACHABLE,
    }
}

fn wire_failure(error: &FetchError) -> FetchFailureReason {
    use FetchFailureReason as Wire;
    match error {
        FetchError::InvalidUrl => Wire::FETCH_FAILURE_REASON_INVALID_URL,
        FetchError::UnsupportedScheme => Wire::FETCH_FAILURE_REASON_UNSUPPORTED_SCHEME,
        FetchError::RefusedHost => Wire::FETCH_FAILURE_REASON_REFUSED_HOST,
        FetchError::RefusedAddress => Wire::FETCH_FAILURE_REASON_REFUSED_ADDRESS,
        FetchError::ResolveFailed => Wire::FETCH_FAILURE_REASON_RESOLVE_FAILED,
        FetchError::TooManyRedirects => Wire::FETCH_FAILURE_REASON_TOO_MANY_REDIRECTS,
        FetchError::Timeout => Wire::FETCH_FAILURE_REASON_TIMEOUT,
        FetchError::TooLarge => Wire::FETCH_FAILURE_REASON_TOO_LARGE,
        FetchError::NotText => Wire::FETCH_FAILURE_REASON_NOT_TEXT,
        FetchError::HttpStatus(_) => Wire::FETCH_FAILURE_REASON_HTTP_STATUS,
        FetchError::Transport => Wire::FETCH_FAILURE_REASON_TRANSPORT,
    }
}
