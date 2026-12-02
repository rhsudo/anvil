import { defineConfig } from '@playwright/test';
import { copyFileSync, mkdirSync, mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

// CI sets ANVIL_E2E_PORT per run: runs share the runner's network, and two at once must not share a port.
const addr = `127.0.0.1:${process.env.ANVIL_E2E_PORT ?? '7880'}`;

const data = mkdtempSync(join(tmpdir(), 'anvil-e2e-'));
const piDir = join(data, 'pi');
mkdirSync(piDir);
copyFileSync(join(import.meta.dirname, 'tests/fake-pi/models.json'), join(piDir, 'models.json'));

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
		// pi is the fake (tests/fake-pi), never the real one, with the sample models.json in a temporary config dir.
		env: { ANVIL_ADDR: addr, ANVIL_DB: join(data, 'anvil.db'), ANVIL_PI: join(import.meta.dirname, 'tests/fake-pi/fake-pi.mjs'), ANVIL_PI_DIR: piDir }
	}
});
