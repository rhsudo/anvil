//! The editor's token: what opens Anvil's five read-only tools to the workbench (`local::mcp::editor`). Kept in memory
//! alone, by one owner; made anew each time the workbench's server starts, so nothing an earlier one ran still has it.

use crate::forge::Secret;
use crate::local::mcp::same;
use crate::otp::{Ctx, GenServer, HandleCall, Reply};
use crate::{casts, requests};

/// The workbench's server starts: a new token.
pub struct Renew;
/// The token, for the page. Made here when there is none: this owner was restarted.
pub struct Token;
/// Whether this is the token now.
pub struct Opens(pub Secret);

mod protocol {
    use super::*;
    requests!(Editor, Call { Renew => (); Token => Secret; Opens => bool; });
    casts!(Editor, Cast {});
}

pub struct Editor {
    token: Option<Secret>,
}

fn new_token() -> Secret {
    Secret(crate::local::terminals::random_hex(32))
}

impl GenServer for Editor {
    type Args = ();
    type Call = protocol::Call;
    type Cast = protocol::Cast;
    type Info = ();
    async fn init(_: (), _: &Ctx<Self>) -> Result<Self, String> {
        Ok(Self { token: None })
    }
}

impl HandleCall<Renew> for Editor {
    async fn handle_call(&mut self, _: Renew, _: &Ctx<Self>) -> Reply<Self, Renew> {
        self.token = Some(new_token());
        Reply::now(())
    }
}

impl HandleCall<Token> for Editor {
    async fn handle_call(&mut self, _: Token, _: &Ctx<Self>) -> Reply<Self, Token> {
        Reply::now(self.token.get_or_insert_with(new_token).clone())
    }
}

impl HandleCall<Opens> for Editor {
    async fn handle_call(&mut self, Opens(shown): Opens, _: &Ctx<Self>) -> Reply<Self, Opens> {
        let opens = self.token.as_ref();
        Reply::now(opens.is_some_and(|t| same(t.0.as_bytes(), shown.0.as_bytes())))
    }
}
