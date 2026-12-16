// Anvil's tests run only in CI's container (scripts/in-container.sh), so none can reach the reader's Claude Code or
// credentials. Imported first by the global setup (before its host build) and by every spec's fixture.
if (!process.env.ANVIL_IN_CONTAINER && !process.env.CI) {
	throw new Error(
		"Anvil's tests run only in CI's container, so none can reach the reader's Claude Code or credentials. Run them " +
			'through scripts/in-container.sh (from a session: the run_tests tool). Here ANVIL_IN_CONTAINER and CI are both unset.'
	);
}
