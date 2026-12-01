//! The only module that talks to `forgejo_api`. An API bump touches this file alone.

use anvil_core::host_access::HostFailure;
use forgejo_api::{ApiErrorKind, Auth, Forgejo, ForgejoError};
use url::Url;

/// An access token. `Debug` is redacted and there is no `Display`, so it cannot reach a log by formatting.
#[derive(Clone)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// Parses a base URL as typed in settings: http(s) only, stored without a trailing slash.
pub fn base_url(raw: &str) -> Result<String, String> {
    let url = Url::parse(raw.trim()).map_err(|e| format!("Not a URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(
            "The Forgejo base URL must start with http:// or https:// and name a host.".into(),
        );
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

pub fn client(base: &str, token: &Secret) -> Result<Forgejo, HostFailure> {
    // shortcut: forgejo-api joins absolute "/api/v1/…" paths, so an instance under a sub-path (https://h/forgejo) is not reachable; fix in host.rs if one appears.
    let url = Url::parse(base).map_err(|_| HostFailure::Network)?;
    Forgejo::with_user_agent(
        Auth::Token(&token.0),
        url,
        concat!("anvil/", env!("CARGO_PKG_VERSION")),
    )
    .map_err(classify)
}

pub struct Identity {
    pub login: String,
    pub version: String,
}

/// Who the token belongs to, and which Forgejo answered.
pub async fn whoami(forgejo: &Forgejo) -> Result<Identity, HostFailure> {
    let user = forgejo.user_get_current().await.map_err(classify)?;
    let version = forgejo.get_version().await.map_err(classify)?;
    Ok(Identity {
        login: user.login.unwrap_or_default(),
        version: version.version.unwrap_or_default(),
    })
}

fn classify(e: ForgejoError) -> HostFailure {
    match e {
        ForgejoError::ApiError(api) => {
            let message = api.message().unwrap_or_default().to_owned();
            match api.error_kind() {
                ApiErrorKind::Unauthorized => HostFailure::Unauthorized,
                ApiErrorKind::Forbidden => HostFailure::from_status(403, &message),
                ApiErrorKind::NotFound { .. } => HostFailure::NotFound,
                ApiErrorKind::Other(s) => HostFailure::from_status(s.as_u16(), &message),
                _ => HostFailure::Other(0),
            }
        }
        ForgejoError::UnexpectedStatusCode(s) => HostFailure::from_status(s.as_u16(), ""),
        ForgejoError::ReqwestError(_) => HostFailure::Network,
        // A non-ASCII or oversized token cannot be sent at all: Forgejo would reject it anyway.
        ForgejoError::KeyNotAscii | ForgejoError::AuthTooLong => HostFailure::Unauthorized,
        _ => HostFailure::Other(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_debug_is_redacted() {
        assert_eq!(format!("{:?}", Secret("abc123".into())), "Secret(***)");
    }

    #[test]
    fn base_url_accepts_http_and_trims_the_slash() {
        assert_eq!(
            base_url("https://forge.example/").unwrap(),
            "https://forge.example"
        );
        assert_eq!(
            base_url(" http://127.0.0.1:3000 ").unwrap(),
            "http://127.0.0.1:3000"
        );
        assert!(base_url("ftp://x").is_err());
        assert!(base_url("not a url").is_err());
    }
}
