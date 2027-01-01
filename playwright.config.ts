import { defineConfig } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

// Quarantined specs (e2e/quarantine.txt, one path per line): flaky, skipped until their issue is fixed. A release runs
// with none (scripts/ci.sh release). docs/continuous-integration.md, Quarantine.
const quarantined = readFileSync(join(import.meta.dirname, 'e2e/quarantine.txt'), 'utf8')
	.split('\n')
	.map((l) => l.trim())
	.filter((l) => l && !l.startsWith('#'))
	.map((l) => join(import.meta.dirname, l));

export default defineConfig({
	testDir: 'e2e',
	// Each spec file starts its own server and database (e2e/anvil.ts), built once here.
	globalSetup: './e2e/build.ts',
	// The whole suite runs three files at once, some alone: scripts/ci-browser.sh.
	workers: 1,
	// Names each test that passed, in CI too (its default prints dots): the final gate reads them (proof.rs, `passed`).
	reporter: 'list',
	// The perf spec runs only on request (ANVIL_PERF=1): it takes minutes and CI timing is noise. docs/continuous-integration.md, Performance.
	// e2e/isolation holds probes that fail on purpose: only scripts/e2e-isolation.test.sh runs them (ANVIL_E2E_PROBE=1).
	testIgnore: [
		...quarantined,
		...(process.env.ANVIL_PERF ? [] : ['**/perf.spec.ts']),
		...(process.env.ANVIL_E2E_PROBE ? [] : ['**/isolation/**'])
	]
});
