// Anvil's workaround for WebKit under the app's `tauri://` window, applied to VS Code's webview files at build time
// (docs/decisions.md, "Workbench on loopback HTTP"). There a service worker sees no clients and cannot message them,
// so VS Code's webview worker, which asks its host page for every file by message, answers 404. `host.js` and
// `worker.js` route those messages through a port instead. A VS Code upgrade that changes what they rely on fails the
// build here, naming what is missing.
import { readFileSync } from 'node:fs';
import type { Plugin } from 'vite';

const read = (name: string) => readFileSync(new URL(name, import.meta.url), 'utf8');

/** Anvil's script in the host page, and the empty page its relay frame loads: beside VS Code's files. */
export const HOST_SCRIPT = 'anvil-webview-host.js';
export const RELAY_PAGE = 'anvil-webview-relay.html';

/** What the host page must have for `host.js` to work: where it goes, and the code it stands in for. */
const PAGE_NEEDS = [
	'<script async type="module">',
	"navigator.serviceWorker.addEventListener('controllerchange'",
	"navigator.serviceWorker.addEventListener('message'",
	"case 'load-resource':",
	"navigator.serviceWorker.controller).postMessage({ channel: 'did-load-resource'",
	"endsWith('/fake.html')",
	'navigator.serviceWorker.register(swPath,'
];

/** What the worker must have for `worker.js` to work: VS Code finds its host with `matchAll` and messages it. */
const WORKER_NEEDS = [
	'sw.clients.matchAll({ includeUncontrolled: true })',
	"searchParams.get('id') === webviewId",
	"channel: 'load-resource'",
	'sw.clients.claim()'
];

function check(file: string, source: string, needs: string[]): void {
	const missing = needs.filter((n) => !source.includes(n));
	if (missing.length) {
		throw new Error(`VS Code's ${file} changed: Anvil's WebKit workaround (packages/web/src/webview/) needs ${missing.map((m) => JSON.stringify(m)).join(', ')}`);
	}
}

/** VS Code's webview host page with `host.js` loaded first (its CSP allows scripts from its own origin, not inline). */
export function patchHostPage(source: string): string {
	check('webview host page', source, PAGE_NEEDS);
	return source.replace(PAGE_NEEDS[0], `<script src="${HOST_SCRIPT}"></script>\n\t${PAGE_NEEDS[0]}`);
}

/** VS Code's webview service worker with `worker.js` before its own code. */
export function patchWorker(source: string): string {
	check('webview service worker', source, WORKER_NEEDS);
	if (/^\s*(import|export)\b|\bimport\.meta\b/m.test(source)) {
		throw new Error("VS Code's webview service worker is now a real module: Anvil registers it as a classic script (packages/web/src/webview/host.js)");
	}
	return `${read('./worker.js')}\n${source}`;
}

const text = (source: string | Uint8Array) => (typeof source === 'string' ? source : new TextDecoder().decode(source));

/**
 * Patches VS Code's webview host page (`index.<hash>.html`) and worker (`service-worker.<hash>.js`) in the client
 * build, and adds beside them `host.js`, the relay page, and `fake.html` under its own name: in WebKit a webview
 * without scripts waits for a frame whose path ends in `/fake.html`, and the build renames it.
 */
export function webviewPatch(): Plugin {
	return {
		name: 'anvil-webview-patch',
		// The notifications' worker is a build of its own, without VS Code.
		applyToEnvironment: (environment) => environment.name !== 'serviceWorker',
		apply: 'build',
		generateBundle(options, bundle) {
			// SvelteKit builds the server too; the webview files are the client's.
			if (!options.dir?.endsWith('client')) return;
			const assets = Object.values(bundle).filter((f) => f.type === 'asset');
			const find = (pattern: RegExp) => assets.find((f) => pattern.test(f.fileName));
			const page = find(/\/index\.[^/]+\.html$/);
			const worker = find(/\/service-worker\.[^/]+\.js$/);
			const fake = find(/\/fake\.[^/]+\.html$/);
			if (!page || !worker || !fake) {
				this.error(`VS Code's webview files are not in the build (host page ${!!page}, worker ${!!worker}, fake.html ${!!fake})`);
			}
			try {
				page.source = patchHostPage(text(page.source));
				worker.source = patchWorker(text(worker.source));
			} catch (e) {
				this.error(e instanceof Error ? e.message : String(e));
			}
			const dir = page.fileName.slice(0, page.fileName.lastIndexOf('/') + 1);
			this.emitFile({ type: 'asset', fileName: `${dir}${HOST_SCRIPT}`, source: read('./host.js') });
			this.emitFile({ type: 'asset', fileName: `${dir}${RELAY_PAGE}`, source: '<!DOCTYPE html>\n' });
			this.emitFile({ type: 'asset', fileName: `${dir}fake.html`, source: fake.source });
		}
	};
}
