import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { patchLifecycle } from './storage-first.ts';

// The file the build patches, as the installed monaco-vscode-api ships it.
const lifecycle = readFileSync(new URL('../../../workbench/node_modules/@codingame/monaco-vscode-api/lifecycle.js', import.meta.url), 'utf8');

void test('the start opens the storage before it asks for any other service', () => {
	const start = patchLifecycle(lifecycle).split('async function startup(')[1];
	assert.ok(start.indexOf('get(IStorageService)).initialize()') < start.indexOf('serviceInitializePreParticipants'));
});

void test('a monaco-vscode-api that starts another way fails the build', () => {
	assert.throws(() => patchLifecycle(lifecycle.replace('async function startup(', 'async function start(')), /lifecycle\.js changed/);
});
