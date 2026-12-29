//! The way to a browser's push service (RFC 8030). It is outside this Mac, so an address on it or on its network, which
//! a browser could name to reach what only Anvil can, is refused.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use reqwest::redirect::Policy;
use url::{Host, Url};

use crate::search::fetch::{FetchError, SystemResolver, validated_addresses};

const TIMEOUT: Duration = Duration::from_secs(15);
/// A phone that is off this long misses the message; what waits is in the Inbox anyway.
const KEPT_S: u32 = 24 * 60 * 60;

/// One message, ready to send. No `Debug`: the address is the browser's.
pub struct Post {
    pub to: Url,
    pub authorization: String,
    pub body: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Taken,
    /// The address is no longer a browser's.
    Gone,
    /// Another try won't help; the service's status, if it answered.
    Refused(Option<u16>),
    /// Another try may help.
    Failed,
}

/// Hands messages to push services; the tests' stand-in keeps them.
pub trait Sender: Send + Sync + 'static {
    fn send(&self, post: Post) -> Pin<Box<dyn Future<Output = Outcome> + Send>>;
}

pub struct Https;

impl Sender for Https {
    fn send(&self, post: Post) -> Pin<Box<dyn Future<Output = Outcome> + Send>> {
        Box::pin(async move {
            tokio::time::timeout(TIMEOUT, https(post))
                .await
                .unwrap_or(Outcome::Failed)
        })
    }
}

/// What Anvil sends with: `Https`, unless a debug build is told where its test's stand-in listens.
pub fn usual() -> std::sync::Arc<dyn Sender> {
    #[cfg(debug_assertions)]
    if let Some(to) = std::env::var("ANVIL_PUSH_TO")
        .ok()
        .and_then(|to| Url::parse(&to).ok())
        .filter(|to| to.host_str() == Some("127.0.0.1"))
    {
        return std::sync::Arc::new(StandIn(to));
    }
    std::sync::Arc::new(Https)
}

/// Takes every message in place of the push services: the browser specs' own server (`e2e/notifications.spec.ts`).
#[cfg(debug_assertions)]
struct StandIn(Url);

#[cfg(debug_assertions)]
impl Sender for StandIn {
    fn send(&self, post: Post) -> Pin<Box<dyn Future<Output = Outcome> + Send>> {
        let to = reqwest::Client::new().post(self.0.clone());
        let sent = to.header("To", post.to.as_str()).body(post.body).send();
        Box::pin(async move {
            sent.await
                .map_or(Outcome::Failed, |a| outcome(a.status().as_u16()))
        })
    }
}

async fn https(post: Post) -> Outcome {
    if post.to.scheme() != "https" {
        return Outcome::Refused(None);
    }
    let addrs = match validated_addresses(&SystemResolver, &post.to).await {
        Ok(addrs) => addrs,
        Err(FetchError::ResolveFailed) => return Outcome::Failed,
        Err(_) => return Outcome::Refused(None),
    };
    let mut client = reqwest::Client::builder().redirect(Policy::none());
    if let Some(Host::Domain(name)) = post.to.host() {
        // Only the addresses checked above.
        client = client.resolve_to_addrs(name, &addrs);
    }
    let Ok(client) = client.build() else {
        return Outcome::Failed;
    };
    let sent = client
        .post(post.to)
        .header("Authorization", post.authorization)
        .header("Content-Encoding", "aes128gcm")
        .header("Content-Type", "application/octet-stream")
        .header("TTL", KEPT_S)
        .header("Urgency", "high")
        .body(post.body)
        .send();
    match sent.await {
        Ok(answer) => outcome(answer.status().as_u16()),
        Err(_) => Outcome::Failed,
    }
}

fn outcome(status: u16) -> Outcome {
    match status {
        200..=299 => Outcome::Taken,
        404 | 410 => Outcome::Gone,
        429 | 500..=599 => Outcome::Failed,
        _ => Outcome::Refused(Some(status)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_says_whether_to_try_again() {
        assert_eq!(outcome(201), Outcome::Taken);
        assert_eq!(outcome(410), Outcome::Gone);
        assert_eq!(outcome(404), Outcome::Gone);
        assert_eq!(outcome(429), Outcome::Failed);
        assert_eq!(outcome(503), Outcome::Failed);
        // A redirect leads somewhere unchecked.
        assert_eq!(outcome(307), Outcome::Refused(Some(307)));
        assert_eq!(outcome(403), Outcome::Refused(Some(403)));
    }
}
