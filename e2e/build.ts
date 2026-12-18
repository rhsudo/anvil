// Playwright's global setup: builds the UI and the server once; each spec file then starts its own (e2e/anvil.ts).
import './in-container.ts';
import { execSync } from 'node:child_process';
import { join } from 'node:path';

export default function build() {
	const root = join(import.meta.dirname, '..');
	execSync('npm --prefix packages/web run build && cargo build -q -p anvil-server', { cwd: root, stdio: 'inherit' });
}
