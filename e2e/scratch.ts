import { mkdtempSync, realpathSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

/** A new folder inside this run's data folder (playwright.config.ts), removed with it when the run ends. */
export function scratch(prefix: string): string {
	return realpathSync(mkdtempSync(join(process.env.ANVIL_E2E_DATA ?? tmpdir(), prefix)));
}
