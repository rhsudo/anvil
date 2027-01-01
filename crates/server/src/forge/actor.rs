//! `Forges`: resolves a repository to the forges it is on. It holds the Forgejo client, built from the base URL and
//! token the settings actor gives it, and checks both on every resolve so a sign-out or a new token counts at once.

use std::collections::HashMap;
use std::sync::Arc;

use anvil_core::host_access::access_message;
use anvil_core::pr::checks::NoRerun;
use tokio::sync::OnceCell;

use crate::actors::{AppError, ForgejoAccess, SettingsActor};
use crate::forge::Secret;
use crate::forgejo::{Client, host};
use crate::local::repos::Repos;
use crate::otp::{Ctx, GenServer, Handle, HandleCall, INFINITY, Reply};
use crate::{casts, requests};

use super::RepoForge;
use super::local::LocalForge;

pub struct Forges {
    settings: Handle<SettingsActor>,
    /// The Local forge's PRs.
    local: Handle<crate::local::prs::LocalPrs>,
    /// The Local forge's checks.
    checks: Handle<crate::local::checks::LocalChecks>,
    /// The added repositories, which keep "Keep pull requests in Anvil".
    repos: Repos,
    held: Option<Held>,
}

/// The Forgejo client and what was learnt through it: a new sign-in starts afresh.
struct Held {
    /// The base URL and token the client was built for.
    base: String,
    token: Secret,
    client: Client,
    /// Whether this Forgejo can run a job again, read once.
    serves_rerun: Arc<OnceCell<bool>>,
    /// The attempts of jobs it refused to run again, with why.
    refused: HashMap<Attempt, String>,
}

/// One attempt of a job in a repository.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Attempt {
    pub repo: String,
    pub job_id: i64,
    pub attempt: u32,
}

/// Which of these attempts, failed ones, their forge can't run again, and why.
pub struct NoReruns(pub Vec<Attempt>);

/// The forge refused to run it again, and would again.
pub struct RerunRefused(pub Attempt, pub String);

/// The forges a repository is on: a local key (`local:…`) is on Local, signed in or not; `owner/name` on Forgejo,
/// none when it is not configured.
pub struct ForRepo(pub String);

/// Every configured forge, for work that spans repositories (the queue's sync): Forgejo when signed in, then Local,
/// always.
pub struct Configured;

/// Forgejo's base URL while signed in (a base and a token kept); sign-out clears only the token.
pub struct SignedInBase;

/// The added repositories' handle: asked by the caller, never in this server's loop.
pub struct AddedRepos;

pub mod msg {
    use super::*;
    requests!(Forges, Call {
        ForRepo => Result<Vec<RepoForge>, AppError>;
        Configured => Result<Vec<RepoForge>, AppError>;
        SignedInBase => Result<Option<String>, AppError>;
        AddedRepos => Repos;
        NoReruns => HashMap<Attempt, NoRerun>, timeout = INFINITY;
        RerunRefused => ();
    });
    casts!(Forges, Cast {});
}

impl GenServer for Forges {
    type Args = (
        Handle<SettingsActor>,
        Handle<crate::local::prs::LocalPrs>,
        Handle<crate::local::checks::LocalChecks>,
        Repos,
    );
    type Call = msg::Call;
    type Cast = msg::Cast;
    type Info = ();

    async fn init(
        (settings, local, checks, repos): Self::Args,
        _: &Ctx<Self>,
    ) -> Result<Self, String> {
        Ok(Self {
            settings,
            local,
            checks,
            repos,
            held: None,
        })
    }
}

impl Forges {
    fn local_forge(&self) -> LocalForge {
        LocalForge {
            prs: self.local.clone(),
            checks: self.checks.clone(),
        }
    }

    async fn access(&self) -> Result<Option<(String, Secret)>, AppError> {
        let access = self.settings.send(ForgejoAccess).await;
        Ok(access
            .map_err(|_| AppError::Precondition("Anvil's settings are not running.".into()))??)
    }

    async fn resolve(&mut self) -> Result<Vec<RepoForge>, AppError> {
        let Some((base, token)) = self.access().await? else {
            self.held = None;
            return Ok(vec![]);
        };
        let same = matches!(&self.held, Some(h) if h.base == base && h.token.0 == token.0);
        if !same {
            let client = Client::new(&base, &token)
                .map_err(|f| AppError::Host(access_message(&f, None), f))?;
            self.held = Some(Held {
                base,
                token,
                client,
                serves_rerun: Arc::default(),
                refused: HashMap::new(),
            });
        }
        let held = self.held.as_ref().expect("held above");
        Ok(vec![RepoForge::Forgejo(held.client.clone())])
    }
}

impl HandleCall<ForRepo> for Forges {
    async fn handle_call(&mut self, ForRepo(repo): ForRepo, _: &Ctx<Self>) -> Reply<Self, ForRepo> {
        if crate::local::parse_key(&repo).is_some() {
            return Reply::now(Ok(vec![RepoForge::Local(self.local_forge())]));
        }
        // shortcut: every `owner/name` is on the one Forgejo. Match by remote once a GitHub forge stands beside it.
        Reply::now(self.resolve().await)
    }
}

impl HandleCall<Configured> for Forges {
    async fn handle_call(&mut self, _: Configured, _: &Ctx<Self>) -> Reply<Self, Configured> {
        let local = RepoForge::Local(self.local_forge());
        Reply::now(self.resolve().await.map(|mut set| {
            set.push(local);
            set
        }))
    }
}

impl HandleCall<SignedInBase> for Forges {
    async fn handle_call(&mut self, _: SignedInBase, _: &Ctx<Self>) -> Reply<Self, SignedInBase> {
        Reply::now(self.access().await.map(|a| a.map(|(base, _)| base)))
    }
}

impl HandleCall<AddedRepos> for Forges {
    async fn handle_call(&mut self, _: AddedRepos, _: &Ctx<Self>) -> Reply<Self, AddedRepos> {
        Reply::now(self.repos.clone())
    }
}

impl HandleCall<NoReruns> for Forges {
    async fn handle_call(
        &mut self,
        NoReruns(asked): NoReruns,
        _: &Ctx<Self>,
    ) -> Reply<Self, NoReruns> {
        let held = self.held.as_ref().filter(|_| !asked.is_empty());
        let Some((base, cell)) = held.map(|h| (h.base.clone(), h.serves_rerun.clone())) else {
            return Reply::now(HashMap::new());
        };
        Reply::then(async move {
            let served = *cell.get_or_init(|| host::serves_rerun(&base)).await;
            move |s: &mut Self| {
                let refused = s.held.as_ref().map(|h| &h.refused);
                let no = |at: &Attempt| match served {
                    false => Some(NoRerun::Unserved),
                    true => refused?.get(at).cloned().map(NoRerun::Refused),
                };
                asked
                    .into_iter()
                    .filter_map(|at| no(&at).map(|why| (at, why)))
                    .collect()
            }
        })
    }
}

impl HandleCall<RerunRefused> for Forges {
    async fn handle_call(
        &mut self,
        RerunRefused(at, why): RerunRefused,
        _: &Ctx<Self>,
    ) -> Reply<Self, RerunRefused> {
        if let Some(held) = &mut self.held {
            held.refused.insert(at, why);
        }
        Reply::now(())
    }
}

/// `SignedInBase`, asked.
pub async fn forgejo_signed_in(forges: &Handle<Forges>) -> Result<Option<String>, AppError> {
    forges
        .send(SignedInBase)
        .await
        .map_err(|_| AppError::Precondition("Anvil's forges are not running.".into()))?
}

/// Whether the repository `cwd` is in keeps its new pull requests in Anvil.
pub async fn keeps_prs(forges: &Handle<Forges>, cwd: &str) -> Result<bool, AppError> {
    let repos = forges
        .send(AddedRepos)
        .await
        .map_err(|_| AppError::Precondition("Anvil's forges are not running.".into()))?;
    repos.keeps_prs(cwd).await
}

/// The forge `repo` is on, or the sign-in precondition when there is none.
pub async fn forge_for(forges: &Handle<Forges>, repo: &str) -> Result<RepoForge, AppError> {
    let set = forges
        .send(ForRepo(repo.to_owned()))
        .await
        .map_err(|_| AppError::Precondition("Anvil's forges are not running.".into()))??;
    set.into_iter()
        .next()
        .ok_or_else(|| AppError::Precondition("Sign in to Forgejo to open pull requests.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::otp::{ChildSpec, Root};

    async fn start() -> (tempfile::TempDir, sqlx::SqlitePool, Root, Handle<Forges>) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::open_db(&dir.path().join("anvil.db")).await.unwrap();
        let (settings, forges) = (Handle::<SettingsActor>::new(), Handle::<Forges>::new());
        let local = Handle::<crate::local::prs::LocalPrs>::new();
        let root = Root::start(
            crate::ROOT_FLAGS,
            vec![
                ChildSpec::worker(
                    "settings",
                    &settings,
                    (
                        pool.clone(),
                        tokio::sync::watch::channel(crate::actors::Mode::Assistant).0,
                        tokio::sync::watch::channel(crate::flags::Flags::default()).0,
                        crate::local::ledger::Ledger::default(),
                    ),
                ),
                ChildSpec::worker(
                    "forges",
                    &forges,
                    (
                        settings.clone(),
                        local,
                        Handle::<crate::local::checks::LocalChecks>::new(),
                        Repos::default(),
                    ),
                ),
            ],
        )
        .await
        .unwrap();
        (dir, pool, root, forges)
    }

    async fn configured(forges: &Handle<Forges>) -> Vec<RepoForge> {
        forges.send(Configured).await.unwrap().unwrap()
    }

    #[tokio::test]
    async fn none_configured_asks_to_sign_in() {
        let (_dir, _pool, mut root, forges) = start().await;
        assert!(matches!(
            configured(&forges).await[..],
            [RepoForge::Local(_)]
        ));
        match forge_for(&forges, "o/r").await {
            Err(AppError::Precondition(m)) => {
                assert_eq!(m, "Sign in to Forgejo to open pull requests.")
            }
            other => panic!("expected the sign-in precondition, got {other:?}"),
        }
        root.shutdown().await;
    }

    #[tokio::test]
    async fn forgejo_configured_resolves_one() {
        let (dir, pool, mut root, forges) = start().await;
        crate::actors::put(&pool, "forgejo_base_url", "https://forge.example")
            .await
            .unwrap();
        std::fs::write(dir.path().join(crate::state_file::FILE), "t0k3n").unwrap();
        let set = configured(&forges).await;
        assert_eq!(set.len(), 2, "Forgejo, then Local");
        assert!(matches!(set[1], RepoForge::Local(_)));
        let RepoForge::Forgejo(c) = &set[0] else {
            panic!("expected Forgejo, got {:?}", set[0]);
        };
        assert_eq!(c.base(), "https://forge.example");
        assert!(forge_for(&forges, "o/r").await.is_ok());
        root.shutdown().await;
    }

    #[tokio::test]
    async fn cleared_token_resolves_none() {
        let (dir, pool, mut root, forges) = start().await;
        crate::actors::put(&pool, "forgejo_base_url", "https://forge.example")
            .await
            .unwrap();
        std::fs::write(dir.path().join(crate::state_file::FILE), "t0k3n").unwrap();
        assert_eq!(configured(&forges).await.len(), 2);
        std::fs::remove_file(dir.path().join(crate::state_file::FILE)).unwrap();
        assert!(matches!(
            configured(&forges).await[..],
            [RepoForge::Local(_)]
        ));
        root.shutdown().await;
    }
}
