/// <reference types="node" />
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const { app } = JSON.parse(readFileSync(new URL('../../../../crates/desktop/tauri.conf.json', import.meta.url), 'utf8')) as {
	app: { windows: { title: string; dragDropEnabled?: boolean }[] };
};

void test("drag and drop: the app's windows leave drags to the page, so a tab dragged in the workbench splits the editor", () => {
	assert.ok(app.windows.length);
	// Tauri's default is on: its handler takes every drag, and the page gets no `dragover` or `drop`.
	for (const w of app.windows) assert.equal(w.dragDropEnabled, false, w.title);
});
