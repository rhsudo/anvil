import { defineConfig } from '@playwright/test';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

// CI sets ANVIL_E2E_PORT per run: runs share the runner's network, and two at once must not share a port.
const addr = `127.0.0.1:${process.env.ANVIL_E2E_PORT ?? '7880'}`;

export default defineConfig({
	testDir: 'e2e',
	// All specs share one server and database: run them one at a time.
	workers: 1,
	use: { baseURL: `http://${addr}` },
	webServer: {
		command: 'npm --prefix ui run build && cargo run -q -p anvil-server',
		url: `http://${addr}/api/health`,
		timeout: 300_000,
		reuseExistingServer: false,
		env: { ANVIL_ADDR: addr, ANVIL_DB: join(mkdtempSync(join(tmpdir(), 'anvil-e2e-')), 'anvil.db') }
	}
});
