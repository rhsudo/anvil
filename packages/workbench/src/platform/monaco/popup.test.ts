/// <reference types="node" />
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { popupWhileThereIsAModel } from './popup.ts';

void test('popup: on when the first model is added, off when the last one goes', () => {
	let ids: string[] = [];
	let changed = () => {};
	const registered: unknown[] = [];
	popupWhileThereIsAModel(
		{ getLanguageModelIds: () => ids, onDidChangeLanguageModels: (listener) => (changed = listener) },
		{
			registerDefaultConfigurations: (d) => void registered.push(d),
			// By identity, as VS Code's registry removes a default.
			deregisterDefaultConfigurations: (d) => void registered.splice(registered.indexOf(d), 1)
		}
	);
	const setTo = (next: string[]) => {
		ids = next;
		changed();
		return registered;
	};
	assert.deepEqual(registered, []);
	assert.deepEqual(setTo(['a']), [[{ overrides: { 'inlineChat.affordance': 'editor' } }]]);
	assert.equal(setTo(['a', 'b']).length, 1);
	assert.deepEqual(setTo([]), []);
	assert.equal(setTo(['b']).length, 1);
});
