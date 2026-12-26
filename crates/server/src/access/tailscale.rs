//! The one part of Anvil that runs Tailscale: it puts Anvil on this machine's own HTTPS name, for the reader's other
//! devices. Only a release build looks for the installed program; a debug build uses the stand-in `ANVIL_TAILSCALE`
//! names (tests/fake-tailscale) or has none, so no test, demo or agent can change the reader's Tailscale.
//!
//! Anvil owns two entries, one for itself and one for VS Code's previews, and touches no other: it adds one only on a
//! port nobody uses, and removes one only while it is still what Anvil added.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Access, GetEntries, GetGround, Report};
use crate::otp::Handle;

/// How long a command may take. It has no input, so one that asks something ends here too.
const COMMAND_LIMIT: Duration = Duration::from_secs(20);
/// The first HTTPS call waits for Tailscale to get a certificate.
const CALL_LIMIT: Duration = Duration::from_secs(120);
const APP: &str = "/Applications/Tailscale.app/Contents/MacOS/Tailscale";

/// What an entry is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Anvil,
    /// VS Code's webview host.
    Previews,
}

impl What {
    pub fn as_str(self) -> &'static str {
        match self {
            What::Anvil => "anvil",
            What::Previews => "previews",
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        [What::Anvil, What::Previews]
            .into_iter()
            .find(|w| w.as_str() == text)
            .ok_or_else(|| format!("unknown Tailscale entry {text:?}"))
    }
}

/// One page of Tailscale's: `https://name:port/` answers with what `target` does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub what: What,
    pub name: String,
    pub port: u16,
    pub target: String,
}

impl Entry {
    pub fn url(&self) -> String {
        match self.port {
            443 => format!("https://{}", self.name),
            port => format!("https://{}:{port}", self.name),
        }
    }
}

/// What turning it on adds, as the reader sees it and agrees to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub anvil: String,
    pub previews: String,
}

/// What Anvil is doing with Tailscale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Adding,
    Connecting,
    Removing,
}

/// The program, if this Anvil has one.
#[derive(Clone, Debug, Default)]
pub struct Tailscale(Option<PathBuf>);

/// Tailscale's serve configuration (`ipn.ServeConfig`), as much of it as Anvil reads. Go leaves an empty map out, or
/// writes it as null.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Config {
    #[serde(rename = "TCP")]
    tcp: Option<HashMap<String, Value>>,
    /// By `name:port`.
    #[serde(rename = "Web")]
    web: Option<HashMap<String, Pages>>,
    /// The `name:port`s open to the whole internet, kept apart from what is on them.
    #[serde(rename = "AllowFunnel")]
    funnel: Option<HashMap<String, bool>>,
    /// The same again for each `tailscale serve` still running in a terminal.
    #[serde(rename = "Foreground")]
    foreground: Option<HashMap<String, Config>>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Pages {
    #[serde(rename = "Handlers")]
    handlers: Option<HashMap<String, Value>>,
}

impl Config {
    /// Whether anything is on `port`, or would be public there.
    fn uses(&self, port: u16) -> bool {
        let end = format!(":{port}");
        let on = |key: &String| key.ends_with(&end);
        self.tcp.iter().flatten().any(|(p, _)| *p == end[1..])
            || self.web.iter().flatten().any(|(key, _)| on(key))
            || self.funnel.iter().flatten().any(|(key, _)| on(key))
            || self.foreground.iter().flatten().any(|(_, c)| c.uses(port))
    }

    /// Whether `entry` is there, exactly as Anvil adds it.
    fn has(&self, entry: &Entry) -> bool {
        let pages = self.web.iter().flatten();
        let page = pages
            .filter(|(key, _)| **key == format!("{}:{}", entry.name, entry.port))
            .find_map(|(_, pages)| pages.handlers.as_ref()?.get("/"));
        page == Some(&json!({ "Proxy": entry.target }))
    }
}

/// The first `tailscale` on `path` that can run, else the Mac app's own.
fn installed(path: &OsStr, app: PathBuf) -> Option<PathBuf> {
    std::env::split_paths(path)
        .map(|dir| dir.join("tailscale"))
        .chain([app])
        .find(|program| {
            program
                .metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

impl Tailscale {
    pub fn at(program: PathBuf) -> Self {
        Self(Some(program))
    }

    /// Looked for once, as Anvil starts.
    pub fn of_this_build() -> Self {
        if cfg!(debug_assertions) {
            return Self(std::env::var_os("ANVIL_TAILSCALE").map(PathBuf::from));
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        Self(installed(&path, APP.into()))
    }

    async fn run(&self, args: &[&str], limit: Duration) -> Result<String, String> {
        let Some(program) = &self.0 else {
            return Err(if cfg!(debug_assertions) {
                "This is a debug build of Anvil, which never looks for Tailscale. Use the app (`just app`)."
            } else {
                "Tailscale isn't installed on this machine."
            }
            .into());
        };
        let run = tokio::process::Command::new(program)
            .args(args)
            // The Mac app's program is the app itself, unless told so.
            .env("TAILSCALE_BE_CLI", "1")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let out = tokio::time::timeout(limit, run)
            .await
            .map_err(|_| format!("Tailscale gave no answer in {} seconds.", limit.as_secs()))?
            .map_err(|e| format!("Tailscale could not be started: {e}."))?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let said = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(match said.is_empty() {
            true => format!("Tailscale failed: {}.", out.status),
            false => format!("Tailscale said: {said}"),
        })
    }

    async fn read<T: serde::de::DeserializeOwned>(&self, args: &[&str]) -> Result<T, String> {
        let answer = self.run(args, COMMAND_LIMIT).await?;
        serde_json::from_str(&answer).map_err(|e| {
            format!("Anvil can't read what Tailscale answers, so it changes nothing: {e}.")
        })
    }

    async fn config(&self) -> Result<Config, String> {
        let config: Option<Config> = self.read(&["serve", "status", "--json"]).await?;
        Ok(config.unwrap_or_default())
    }

    /// This machine's name on the reader's Tailscale network, once HTTPS can work there.
    async fn name(&self) -> Result<String, String> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Status {
            backend_state: String,
            #[serde(rename = "Self")]
            me: Option<Me>,
            cert_domains: Option<Vec<String>>,
        }
        #[derive(serde::Deserialize)]
        struct Me {
            #[serde(rename = "DNSName")]
            name: String,
        }
        let status: Status = self.read(&["status", "--json"]).await?;
        let name = status.me.map(|me| me.name).unwrap_or_default();
        let name = name.trim_end_matches('.').to_lowercase();
        if status.backend_state != "Running" || name.is_empty() {
            return Err(
                "Tailscale isn't connected on this machine. Connect it, then try again.".into(),
            );
        }
        // Without this, `serve` would stop to ask.
        if !status.cert_domains.unwrap_or_default().contains(&name) {
            return Err("HTTPS is off for your Tailscale network. Turn it on in Tailscale's admin console, under \
                        DNS, HTTPS Certificates, then try again."
                .into());
        }
        Ok(name)
    }

    /// Asks for `url` over HTTPS, so Tailscale gets the certificate now, and makes sure that Anvil answers.
    async fn call(&self, url: &str) -> Result<(), String> {
        if cfg!(debug_assertions) {
            // Only the stand-in knows its made-up name.
            return self.run(&["call", url], CALL_LIMIT).await.map(drop);
        }
        let failed = |e: reqwest::Error| format!("The first connection to {url} failed: {e}.");
        let answer = reqwest::Client::builder()
            .timeout(CALL_LIMIT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(failed)?
            .get(url)
            .send()
            .await
            .map_err(failed)?;
        match answer.headers().contains_key(super::http::SIGN_IN_FIRST) {
            true => Ok(()),
            false => Err(format!(
                "{url} answers, but not with Anvil: {}.",
                answer.status()
            )),
        }
    }
}

/// The two entries Anvil would add now. A port in use is skipped for the next free one; what is left of Anvil's own
/// (`ours`) goes first, so it doesn't count.
async fn entries(access: &Handle<Access>) -> Result<[Entry; 2], String> {
    let ground = access.send(GetGround).await.map_err(|e| e.to_string())?;
    let (Some(anvil), Some(webview)) = (ground.anvil, ground.webview) else {
        return Err("Anvil isn't serving on this machine, so there is nothing to connect.".into());
    };
    let name = ground.tailscale.name().await?;
    let config = ground.tailscale.config().await?;
    let ours = |port| {
        ground
            .entries
            .iter()
            .any(|e| e.port == port && config.has(e))
    };
    let mut free = [443]
        .into_iter()
        .chain(8443..8500)
        .filter(|port| ours(*port) || !config.uses(*port));
    let mut entry = |what, target: std::net::SocketAddr| {
        let port = free
            .next()
            .ok_or("Tailscale has no free port for Anvil from 8443 to 8499.")?;
        Ok::<_, String>(Entry {
            what,
            name: name.clone(),
            port,
            target: format!("http://{target}"),
        })
    };
    Ok([entry(What::Anvil, anvil)?, entry(What::Previews, webview)?])
}

fn offered([anvil, previews]: &[Entry; 2]) -> Offer {
    Offer {
        anvil: anvil.url(),
        previews: previews.url(),
    }
}

/// What turning it on would add. Changes nothing.
pub async fn offer(access: &Handle<Access>) -> Result<Offer, String> {
    entries(access).await.map(|e| offered(&e))
}

async fn report(access: &Handle<Access>, report: Report) -> Result<(), Stopped> {
    access.send(report).await.map_err(|e| e.to_string())?
}

/// Why it went no further; `None` when the reader turned access off meanwhile.
pub struct Stopped(pub Option<String>);

impl From<String> for Stopped {
    fn from(why: String) -> Self {
        Stopped(Some(why))
    }
}

/// Adds what the reader agreed to and nothing else, or leaves Tailscale as it was. The access server runs one at a
/// time, beside its loop, and hears of each step.
pub(super) async fn turn_on(access: Handle<Access>, tailscale: Tailscale, agreed: Offer) {
    let done: Result<(), Stopped> = async {
        // What an Anvil that stopped half-way left.
        take_down(&access, &tailscale).await?;
        let entries = entries(&access).await?;
        if offered(&entries) != agreed {
            return Err(String::from(
                "Tailscale's setup changed since you looked, so Anvil added nothing. Look again at what it will add.",
            )
            .into());
        }
        // Kept before it is there: an Anvil that stops here still knows what to remove.
        report(&access, Report::Adding(entries.to_vec())).await?;
        for e in &entries {
            let port = format!("--https={}", e.port);
            tailscale
                .run(&["serve", "--bg", &port, &e.target], COMMAND_LIMIT)
                .await?;
        }
        let config = tailscale.config().await?;
        if let Some(e) = entries.iter().find(|e| !config.has(e)) {
            return Err(format!("Tailscale took {}, but doesn't show it.", e.url()).into());
        }
        report(&access, Report::Connecting).await?;
        tailscale.call(&entries[0].url()).await?;
        report(&access, Report::On).await
    }
    .await;
    if let Err(Stopped(why)) = done {
        clean_up(access, tailscale, why).await;
    }
}

/// Removes what is left of Anvil's entries, then says what went wrong, if anything.
pub(super) async fn clean_up(access: Handle<Access>, tailscale: Tailscale, why: Option<String>) {
    let why = match take_down(&access, &tailscale).await {
        Err(Stopped(Some(left))) => {
            let left = format!("Anvil could not remove what it added to Tailscale. {left}");
            Some(why.map_or(left.clone(), |why| format!("{why} {left}")))
        }
        _ => why,
    };
    if let Err(Stopped(Some(e))) = report(&access, Report::Ended(why)).await {
        eprintln!("anvil: ending the Tailscale set-up: {e}");
    }
}

/// Removes each of Anvil's entries that is still exactly what it added; one that someone changed is theirs now.
async fn take_down(access: &Handle<Access>, tailscale: &Tailscale) -> Result<(), Stopped> {
    let entries = access.send(GetEntries).await.map_err(|e| e.to_string())?;
    for e in entries {
        // Read again for each: the moment between looking and removing stays short.
        if tailscale.config().await?.has(&e) {
            let port = format!("--https={}", e.port);
            // Its own path only: the port's other pages, if any, are someone else's.
            tailscale
                .run(&["serve", &port, "--set-path=/", "off"], COMMAND_LIMIT)
                .await?;
        }
        report(access, Report::Removed(e.what)).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only looks at files of its own: nothing here runs.
    #[test]
    fn a_file_that_cannot_run_does_not_hide_the_installed_program() {
        let dir = tempfile::tempdir().unwrap();
        let put = |name: &str, mode| {
            let program = dir.path().join(name).join("tailscale");
            std::fs::create_dir(program.parent().unwrap()).unwrap();
            std::fs::write(&program, "").unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(mode)).unwrap();
            program
        };
        let (notes, real, app) = (put("notes", 0o644), put("bin", 0o755), put("app", 0o755));
        let path = |programs: &[&PathBuf]| {
            std::env::join_paths(programs.iter().map(|p| p.parent().unwrap())).unwrap()
        };
        let found = |programs: &[&PathBuf]| installed(&path(programs), app.clone());
        assert_eq!(found(&[&notes, &real]), Some(real.clone()));
        assert_eq!(found(&[&notes]), Some(app.clone()));
        assert_eq!(installed(&path(&[&notes]), dir.path().join("none")), None);
    }
}
