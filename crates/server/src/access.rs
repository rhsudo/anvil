//! Who may use Anvil over HTTP. The access server owns the sign-ins; so far only the desktop's VS Code pane has one.
//! The pane is a page on loopback HTTP inside the app's window: the window asks for a ticket over IPC, and the pane's
//! first request trades it for a cookie. Tickets and sign-ins are never logged and live in memory only.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use tokio::time::Instant;

use crate::local::terminals::random_hex;
use crate::otp::{Ctx, GenServer, Handle, HandleCall, Reply};
use crate::{casts, requests};

const TICKET_LIFE: Duration = Duration::from_secs(60);
/// The cookie that holds the desktop pane's sign-in.
pub const PANE_COOKIE: &str = "anvil_pane";

#[derive(Default)]
pub struct Access {
    /// The tickets not traded yet, and when each was given out.
    tickets: HashMap<String, Instant>,
    panes: HashSet<String>,
}

/// A ticket for one load of the desktop's pane. Only the app's window may ask, over IPC.
pub struct PaneTicket;
/// Trades a ticket for a pane sign-in; `None` when it is unknown, used or too old.
pub struct TradeTicket(pub String);
/// Whether this is a pane's sign-in.
pub struct IsPane(pub String);

requests!(Access, Call {
    PaneTicket => String;
    TradeTicket => Option<String>;
    IsPane => bool;
});
casts!(Access, Cast {});

impl GenServer for Access {
    type Args = ();
    type Call = Call;
    type Cast = Cast;
    type Info = ();

    async fn init(_: (), _: &Ctx<Self>) -> Result<Self, String> {
        Ok(Self::default())
    }
}

impl HandleCall<PaneTicket> for Access {
    async fn handle_call(&mut self, _: PaneTicket, _: &Ctx<Self>) -> Reply<Self, PaneTicket> {
        self.tickets
            .retain(|_, given| given.elapsed() < TICKET_LIFE);
        let ticket = random_hex(32);
        self.tickets.insert(ticket.clone(), Instant::now());
        Reply::now(ticket)
    }
}

impl HandleCall<TradeTicket> for Access {
    async fn handle_call(
        &mut self,
        TradeTicket(ticket): TradeTicket,
        _: &Ctx<Self>,
    ) -> Reply<Self, TradeTicket> {
        let given = self.tickets.remove(&ticket);
        Reply::now(given.filter(|g| g.elapsed() < TICKET_LIFE).map(|_| {
            let pane = random_hex(32);
            self.panes.insert(pane.clone());
            pane
        }))
    }
}

impl HandleCall<IsPane> for Access {
    async fn handle_call(&mut self, IsPane(pane): IsPane, _: &Ctx<Self>) -> Reply<Self, IsPane> {
        Reply::now(self.panes.contains(&pane))
    }
}

/// `GET /workbench`: the workbench's page. With `?ticket=…`, trades it for the pane's cookie and redirects to the same
/// address without it. A ticket that is no good gets the redirect and no cookie.
pub async fn workbench_page(access: Handle<Access>, uri: Uri) -> Response {
    let (tickets, rest): (Vec<_>, Vec<_>) =
        url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
            .into_owned()
            .partition(|(key, _)| key == "ticket");
    let Some((_, ticket)) = tickets.into_iter().next() else {
        return crate::ui(uri).await.into_response();
    };
    let rest = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(rest)
        .finish();
    let to = format!("{}?{rest}", uri.path());
    let back = (
        StatusCode::SEE_OTHER,
        [
            (header::LOCATION, to),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
    );
    match access.send(TradeTicket(ticket)).await {
        // WebKit sends a framed page's cookie back only when it is `Partitioned`, which needs `Secure` and
        // `SameSite=None`; it accepts `Secure` on http://127.0.0.1.
        Ok(Some(pane)) => (
            [(
                header::SET_COOKIE,
                format!(
                    "{PANE_COOKIE}={pane}; Path=/; HttpOnly; Secure; SameSite=None; Partitioned"
                ),
            )],
            back,
        )
            .into_response(),
        Ok(None) => back.into_response(),
        Err(e) => {
            eprintln!("anvil: trading a workbench ticket: {e}");
            back.into_response()
        }
    }
}
