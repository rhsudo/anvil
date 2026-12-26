//! Who may use Anvil over HTTP (`anvil_server::access`).

use std::time::Duration;

use anvil_server::access::{IsPane, PANE_COOKIE, PaneTicket};
use reqwest::Response;
use reqwest::header::{LOCATION, SET_COOKIE};

use crate::support;

#[tokio::test]
async fn a_pane_ticket_works_once() {
    let dir = tempfile::tempdir().unwrap();
    let anvil = support::anvil(
        &dir.path().join("anvil.db"),
        anvil_server::review::queue::system_clock(),
    )
    .await;
    let access = &anvil.actors.access;
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let open = async |ticket: &str| -> Response {
        http.get(format!("{}/workbench", anvil.base))
            .query(&[("path", "/a folder/b&c"), ("ticket", ticket)])
            .send()
            .await
            .unwrap()
    };
    // Every answer goes to the same address without the ticket.
    let redirected = |res: &Response, ticket: &str| {
        assert_eq!(res.status(), 303);
        assert_eq!(
            res.headers()[LOCATION],
            "/workbench?path=%2Fa+folder%2Fb%26c"
        );
        assert!(!format!("{:?}", res.headers()).contains(ticket));
    };

    let ticket = access.send(PaneTicket).await.unwrap();
    let first = open(&ticket).await;
    redirected(&first, &ticket);
    let cookie = first.headers()[SET_COOKIE].to_str().unwrap();
    let (pair, attributes) = cookie.split_once("; ").unwrap();
    assert_eq!(
        attributes,
        "Path=/; HttpOnly; Secure; SameSite=None; Partitioned"
    );
    let (name, pane) = pair.split_once('=').unwrap();
    assert_eq!(name, PANE_COOKIE);
    assert!(access.send(IsPane(pane.into())).await.unwrap());
    assert!(!access.send(IsPane(ticket.clone())).await.unwrap());

    let again = open(&ticket).await;
    redirected(&again, &ticket);
    assert!(!again.headers().contains_key(SET_COOKIE), "used twice");

    let unknown = open("0123").await;
    redirected(&unknown, "0123");
    assert!(
        !unknown.headers().contains_key(SET_COOKIE),
        "never given out"
    );

    let (young, old) = (
        access.send(PaneTicket).await.unwrap(),
        access.send(PaneTicket).await.unwrap(),
    );
    let pass = async |time| {
        tokio::time::pause();
        tokio::time::advance(time).await;
        tokio::time::resume();
    };
    pass(Duration::from_secs(50)).await;
    assert!(open(&young).await.headers().contains_key(SET_COOKIE));
    pass(Duration::from_secs(11)).await;
    let late = open(&old).await;
    redirected(&late, &old);
    assert!(!late.headers().contains_key(SET_COOKIE), "too old");
}
