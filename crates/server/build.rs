fn main() {
    connectrpc_build::Config::new()
        .files(&[
            "../../proto/anvil/v1/agent.proto",
            "../../proto/anvil/v1/ai_review.proto",
            "../../proto/anvil/v1/auth.proto",
            "../../proto/anvil/v1/guide.proto",
            "../../proto/anvil/v1/health.proto",
            "../../proto/anvil/v1/local.proto",
            "../../proto/anvil/v1/pr.proto",
            "../../proto/anvil/v1/queue.proto",
            "../../proto/anvil/v1/settings.proto",
        ])
        .includes(&["../../proto"])
        .include_file("_connectrpc.rs")
        .compile()
        .unwrap();
}
