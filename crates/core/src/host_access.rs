//! Why a Forgejo request failed, in words the user can act on. Never includes request headers or credentials.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostFailure {
    /// 401: token missing, expired or revoked.
    Unauthorized,
    /// 403. `missing_scope`: Forgejo said the token lacks a required scope.
    Forbidden {
        missing_scope: bool,
    },
    NotFound,
    /// No HTTP answer: DNS, refused connection, TLS, timeout.
    Network,
    /// Any other status; 0 when the answer could not be read.
    Other(u16),
}

impl HostFailure {
    /// Classify an HTTP status and Forgejo's error message.
    pub fn from_status(status: u16, message: &str) -> Self {
        match status {
            401 => Self::Unauthorized,
            403 => Self::Forbidden {
                missing_scope: message.to_ascii_lowercase().contains("required scope"),
            },
            404 => Self::NotFound,
            s => Self::Other(s),
        }
    }
}

pub fn access_message(failure: &HostFailure, repository: Option<&str>) -> String {
    let in_repo = repository.map(|r| format!(" in {r}")).unwrap_or_default();
    let to_repo = repository.map(|r| format!(" to {r}")).unwrap_or_default();
    match failure {
        HostFailure::Unauthorized => {
            "Forgejo rejected the token: it is invalid, expired or revoked. Enter a new access token.".into()
        }
        HostFailure::Forbidden { missing_scope: true } => {
            "Forgejo denied access: the token lacks a required scope. Create a token with scope all and enter it again.".into()
        }
        HostFailure::Forbidden { missing_scope: false } => format!(
            "Forgejo denied access{to_repo}. Check that your account can read this repository."
        ),
        HostFailure::NotFound => format!(
            "Forgejo could not find the PR or code revision{in_repo}. It may no longer exist, or your account may not have access. Check the URL and your access."
        ),
        HostFailure::Network => {
            "Could not reach Forgejo. Check the base URL and your connection, then try again.".into()
        }
        // 0: Forgejo answered, but not in a shape we can read.
        HostFailure::Other(0) => "Forgejo answered with an unexpected error. Please try again.".into(),
        HostFailure::Other(status) => format!(
            "Forgejo answered with an unexpected error ({status}). Please try again."
        ),
    }
}
