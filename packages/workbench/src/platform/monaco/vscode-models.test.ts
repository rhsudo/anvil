/// <reference types="node" />
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { vsCodeModels, type VsCodeModelGroup } from './vscode-models.ts';

const group = (name: string, hasKey = false, hasHeaders = false): VsCodeModelGroup => ({ name, configuration: { models: [] }, hasKey, hasHeaders });

/** The workbench around it: what it was asked, told and given. */
function parts(theirs: VsCodeModelGroup[], keys: (string | undefined)[] = []) {
	const seen = { prompts: [] as { choices: { label: string; run: () => void }[]; cancel: () => void }[], said: [] as string[], failed: [] as string[], asked: 0, added: [] as unknown[][] };
	let answered = false;
	const mine = [
		{ name: 'Here', vendor: 'customendpoint' },
		{ name: 'Other', vendor: 'another' }
	];
	const made = vsCodeModels({
		list: () => Promise.resolve(theirs),
		mine: () => mine,
		models: { addLanguageModelsProviderGroup: (...group) => Promise.resolve(void seen.added.push(group)) },
		data: {
			stat: () => (answered ? Promise.resolve({ folder: false, size: 0, modifiedMs: 0 }) : Promise.reject(Object.assign(new Error('none'), { kind: 'missing' }))),
			write: () => Promise.resolve(void (answered = true))
		},
		notifications: {
			info: (m) => void seen.said.push(String(m)),
			error: (m) => void seen.failed.push(String(m)),
			prompt: (_, _message, choices, options) => {
				seen.prompts.push({ choices, cancel: () => options?.onCancel?.() });
				return undefined as never;
			}
		},
		input: { input: () => Promise.resolve(keys[seen.asked++]) },
		info: 1
	});
	return { ...made, seen };
}
const settled = () => new Promise((done) => setTimeout(done));

void test('vscode models: offered until answered, and only what is not here', async () => {
	const none = parts([group('Here')]);
	await none.offer();
	assert.equal(none.seen.prompts.length, 0);

	for (const answer of ['Copy', 'No thanks', 'closed']) {
		const { offer, seen } = parts([group('Here'), group('Other'), group('New')]);
		await offer();
		await offer();
		assert.equal(seen.prompts.length, 2, 'not answered yet');
		const [{ choices, cancel }] = seen.prompts;
		if (answer === 'closed') cancel();
		else choices.find((c) => c.label === answer)?.run();
		await settled();
		await offer();
		assert.equal(seen.prompts.length, 2, answer);
		assert.deepEqual(seen.added.map(([name]) => name), answer === 'Copy' ? ['Other', 'New'] : []);
	}
});

void test('vscode models: a copy that failed is offered again', async () => {
	const { offer, seen } = parts([group('New')]);
	const add = seen.added.push;
	seen.added.push = () => {
		throw new Error('no room');
	};
	await offer();
	seen.prompts[0].choices[0].run();
	await settled();
	assert.match(seen.failed[0], /no room/);
	await offer();
	assert.equal(seen.prompts.length, 2);
	seen.added.push = add;
	seen.prompts[1].choices[0].run();
	await settled();
	await offer();
	assert.equal(seen.prompts.length, 2, 'copied: answered');
});

void test('vscode models: each key asked for once, and what was left out said', async () => {
	const { copy, seen } = parts([group('Keyed', true), group('Skipped', true, true), group('Open')], ['typed', undefined]);
	await copy();
	assert.equal(seen.asked, 2);
	assert.deepEqual(seen.added, [
		['Keyed', 'customendpoint', { apiKey: 'typed', models: [] }],
		['Skipped', 'customendpoint', { models: [] }],
		['Open', 'customendpoint', { models: [] }]
	]);
	assert.match(seen.said[0], /Copied from VS Code: Keyed, Skipped, Open\. Without a key: Skipped\. Without their request headers.*: Skipped\./);
	assert.doesNotMatch(seen.said[0], /typed/);
	const nothing = parts([]);
	await nothing.copy();
	assert.match(nothing.seen.said[0], /no Custom Endpoint models/);
	const broken = parts([group('Bad')]);
	broken.seen.added.push = () => {
		throw new Error('exists');
	};
	await broken.copy();
	assert.match(broken.seen.failed[0], /not copied: exists/);
});
