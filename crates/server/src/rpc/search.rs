use super::*;
use crate::search::actor::{Search, SearchActor};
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
