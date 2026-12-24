import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { patchMissingServices, patchTools } from './missing-services.ts';

// The files the build patches, as the installed monaco-vscode-api ships them.
const api = new URL('../../../workbench/node_modules/@codingame/monaco-vscode-api/', import.meta.url);
const tools = readFileSync(new URL('tools.js', api), 'utf8');
const services = readFileSync(new URL('missing-services.js', api), 'utf8');

void test('a missing service announces its member before it throws', async () => {
	const { Unsupported } = (await import(`data:text/javascript,${encodeURIComponent(patchTools(tools))}`)) as { Unsupported: (target: object, key: string) => void };
	const heard: string[] = [];
	globalThis.dispatchEvent = (event) => heard.push((event as CustomEvent<string>).detail) > 0;
	class DebugService {}
	Unsupported(DebugService.prototype, 'addBreakpoints');
	assert.throws(() => (DebugService.prototype as { addBreakpoints?: unknown }).addBreakpoints, /Unsupported: DebugService\.addBreakpoints/);
	assert.deepEqual(heard, ['DebugService.addBreakpoints']);
});

void test('the stand-ins keep their names through minification', () => {
	const added = patchMissingServices(services).slice(services.length);
	assert.match(added, /\bDebugService, /);
	assert.match(added, /Object\.defineProperty\(service, 'name'/);
	// Every member that throws is in the shape the patch reads.
	assert.equal(services.match(/^ {4}Unsupported$/gm)?.length, services.match(/^ {4}Unsupported\n\], \w+\.prototype, "/gm)?.length);
});

void test('a monaco-vscode-api whose files changed shape fails the build', () => {
	assert.throws(() => patchTools(tools.replace('Unsupported: $', 'Missing: $')), /tools\.js changed/);
	assert.throws(() => patchMissingServices(services.replaceAll('    Unsupported\n', '    Missing\n')), /missing-services\.js changed/);
});
