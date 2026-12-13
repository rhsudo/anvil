//! Against a real Forgejo. Skipped unless run with `--ignored` and both env vars set:
//! ANVIL_LIVE_URL=https://forge.example ANVIL_LIVE_TOKEN=… cargo test -p anvil-server --test live -- --ignored
//! The first run records the instance version as the floor in tests/data/forgejo-version.json; commit that file.

use anvil_server::forgejo::host::{Secret, base_url, client, whoami};

/// "11.0.1+gitea-1.22.0" → [11, 0, 1]
fn numbers(version: &str) -> Vec<u64> {
    version
        .split(['+', '-'])
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|n| n.parse().unwrap_or(0))
        .collect()
}

#[test]
fn version_numbers_ignore_build_metadata() {
    assert_eq!(numbers("11.0.1+gitea-1.22.0"), [11, 0, 1]);
    assert!(numbers("12.0.0") > numbers("11.0.1+gitea-1.22.0"));
}

#[tokio::test]
#[ignore = "needs a live Forgejo: ANVIL_LIVE_URL and ANVIL_LIVE_TOKEN"]
async fn live_instance_accepts_the_token_and_is_at_or_above_the_floor() {
    let (Ok(url), Ok(token)) = (
        std::env::var("ANVIL_LIVE_URL"),
        std::env::var("ANVIL_LIVE_TOKEN"),
    ) else {
        panic!("set ANVIL_LIVE_URL and ANVIL_LIVE_TOKEN");
    };
    let forgejo = client(&base_url(&url).unwrap(), &Secret(token)).unwrap();
    let who = whoami(&forgejo).await.unwrap_or_else(|f| panic!("{f:?}"));
    assert!(!who.login.is_empty());

    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/forgejo-version.json"
    );
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let floor: serde_json::Value = serde_json::from_str(&text).unwrap();
            let floor = floor["version"].as_str().unwrap();
            assert!(
                numbers(&who.version) >= numbers(floor),
                "Forgejo {} is below the floor {floor}",
                who.version
            );
        }
        Err(_) => {
            std::fs::write(
                path,
                serde_json::json!({ "version": who.version }).to_string() + "\n",
            )
            .unwrap();
            println!("recorded version floor {} in {path}", who.version);
        }
    }
}
