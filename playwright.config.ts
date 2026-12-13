import { defineConfig } from '@playwright/test';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

// The workbench server the fetch script unpacked into this checkout (the app carries its own).
const pin = JSON.parse(readFileSync(join(import.meta.dirname, 'packages/workbench/server.json'), 'utf8')) as { vscode: { version: string } };

// CI sets ANVIL_E2E_PORT per run: runs share the runner's network, and two at once must not share a port.
const addr = `127.0.0.1:${process.env.ANVIL_E2E_PORT ?? '7880'}`;

// One data folder per run: the worker loads this file again and inherits it. The process that made it removes it on
// exit, after Playwright has stopped the server: the database, pi's sessions and the specs' scratch repositories.
if (!process.env.ANVIL_E2E_DATA) {
	const made = mkdtempSync(join(tmpdir(), 'anvil-e2e-'));
	process.env.ANVIL_E2E_DATA = made;
	process.on('exit', () => rmSync(made, { recursive: true, force: true }));
}
const data = process.env.ANVIL_E2E_DATA;
const piDir = join(data, 'pi');
mkdirSync(piDir, { recursive: true });
copyFileSync(join(import.meta.dirname, 'tests/fake-pi/models.json'), join(piDir, 'models.json'));

// Quarantined specs (e2e/quarantine.txt, one path per line): flaky, skipped until their issue is fixed. A release runs
// with none (scripts/ci.sh release). docs/continuous-integration.md, Quarantine.
const quarantined = readFileSync(join(import.meta.dirname, 'e2e/quarantine.txt'), 'utf8')
	.split('\n')
	.map((l) => l.trim())
	.filter((l) => l && !l.startsWith('#'))
	.map((l) => join(import.meta.dirname, l));

export default defineConfig({
	testDir: 'e2e',
	// A verifier session writes no file in the checkout (crates/server/src/local/cli_dirs.rs, ANVIL_BUILD_OUT).
	...(process.env.ANVIL_BUILD_OUT && { outputDir: join(process.env.ANVIL_BUILD_OUT, 'test-results') }),
	// All specs share one server and database: run them one at a time.
	workers: 1,
	// The perf spec runs only on request (ANVIL_PERF=1): it takes minutes and CI timing is noise. docs/continuous-integration.md, Performance.
	testIgnore: [...quarantined, ...(process.env.ANVIL_PERF ? [] : ['**/perf.spec.ts'])],
	use: { baseURL: `http://${addr}` },
	webServer: {
		command: 'npm --prefix ui run build && cargo run -q -p anvil-server',
		url: `http://${addr}/api/health`,
		timeout: 300_000,
		reuseExistingServer: false,
		// SIGTERM, so Anvil stops its workbench server (its own process group) before it exits.
		gracefulShutdown: { signal: 'SIGTERM', timeout: 10_000 },
		// pi is the fake (tests/fake-pi), never the real one, with the sample models.json in a temporary config dir.
		// No session tool installs: they fetch from the network, and the sessions here run a fake CLI.
		env: { ANVIL_SESSION_TOOLS: 'off', ANVIL_ADDR: addr, ANVIL_DB: join(data, 'anvil.db'), ANVIL_PI: join(import.meta.dirname, 'tests/fake-pi/fake-pi.mjs'), ANVIL_PI_DIR: piDir, ANVIL_WORKBENCH_SERVER: join(import.meta.dirname, 'target/workbench-server', pin.vscode.version) }
	}
});
