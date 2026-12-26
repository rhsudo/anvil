import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { HOST_SCRIPT, patchHostPage, patchWorker } from './patch.ts';

// The files the build patches, as the installed VS Code ships them.
const pre = new URL(
	'../../../workbench/node_modules/@codingame/monaco-vscode-view-common-service-override/service-override/viewCommon/vs/workbench/contrib/webview/browser/pre/',
	import.meta.url
);
const page = readFileSync(new URL('index.html', pre), 'utf8');
const worker = readFileSync(new URL('service-worker.js', pre), 'utf8');

void test("VS Code's webview host page loads Anvil's script before its own", () => {
	const patched = patchHostPage(page);
	const ours = patched.indexOf(`<script src="${HOST_SCRIPT}"></script>`);
	assert.ok(ours > 0 && ours < patched.indexOf('<script async type="module">'));
	// Its own inline script is untouched: its CSP allows it by hash.
	assert.equal(patched.replace(`<script src="${HOST_SCRIPT}"></script>\n\t`, ''), page);
});

void test("VS Code's webview worker runs Anvil's code first", () => {
	const patched = patchWorker(worker);
	assert.ok(patched.startsWith("// Anvil's addition"));
	assert.ok(patched.endsWith(worker));
});

void test('a VS Code whose files changed shape fails the build, naming what is gone', () => {
	assert.throws(() => patchHostPage(page.replaceAll("endsWith('/fake.html')", "endsWith('/other.html')")), /webview host page changed.*fake\.html/);
	assert.throws(() => patchWorker(worker.replaceAll('sw.clients.matchAll', 'sw.clients.find')), /webview service worker changed.*matchAll/);
	assert.throws(() => patchWorker(`import './x.js';\n${worker}`), /now a real module/);
});
