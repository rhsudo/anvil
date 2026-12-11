/// <reference types="node" />
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { productConfiguration, SAFETY_DEFAULTS } from './product.ts';

// The pin as start.ts reads it, so the test checks the very object the workbench starts with.
const pin = JSON.parse(readFileSync(new URL('../../server.json', import.meta.url), 'utf8')) as { vscode: { version: string; commit: string } };
const product = productConfiguration(pin.vscode);

void test('safety: extensions update only when the reader updates them', () => {
	// The setting is a string enum (on/off): the Extensions menu's when-clauses compare against "off".
	assert.equal(SAFETY_DEFAULTS['extensions.autoUpdate'], 'off');
	assert.equal(SAFETY_DEFAULTS['extensions.autoCheckUpdates'], false);
});

void test('safety: the gallery is Open VSX; no Microsoft gallery, no Copilot, nothing preinstalled or recommended', () => {
	assert.equal(product.version, pin.vscode.version);
	const { extensionsGallery } = product;
	for (const key of ['serviceUrl', 'resourceUrlTemplate', 'extensionUrlTemplate'] as const) {
		assert.match(extensionsGallery[key], /^https:\/\/open-vsx\.org\//, key);
	}
	const text = JSON.stringify(product).toLowerCase();
	for (const banned of ['visualstudio.com', 'vsassets.io', 'copilot']) assert.ok(!text.includes(banned), banned);
	for (const key of ['builtInExtensions', 'defaultChatAgent', 'extensionRecommendations', 'extensionTips', 'exeBasedExtensionTips', 'webExtensionTips', 'extensionImportantTips']) {
		assert.ok(!(key in product), key);
	}
});
