// Source checks over packages/web/src, ported from the donor's tests/tailwind-has.test.ts and tests/banned-icons.test.ts.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';

const root = join(import.meta.dirname, '..');
const sources = (readdirSync(root, { recursive: true }) as string[])
	.filter((p) => /\.(svelte|ts|css)$/.test(p) && !p.startsWith('client/') && !p.endsWith('.test.ts'))
	.map((p) => ({ path: p, text: readFileSync(join(root, p), 'utf8') }));

void test('no :has() variants (group-has, peer-has, in-has): they restyle the whole page on every change', () => {
	const hits = sources.filter((s) => /\b(group|peer|in)-has-/.test(s.text)).map((s) => s.path);
	assert.deepEqual(hits, []);
});

void test('no sparkles icon on AI actions', () => {
	const hits = sources.filter((s) => /sparkle/i.test(s.text)).map((s) => s.path);
	assert.deepEqual(hits, []);
});

void test('the scan sees the UI', () => {
	assert.ok(sources.some((s) => s.path.endsWith('GuideTab.svelte')));
});

void test('every non-Pair AI surface reads the mode store, so Pair and Quiet modes hide it', () => {
	const surfaces = [
		'lib/PrPage.svelte',
		'routes/local/review/+page.svelte',
		'lib/DraftView.svelte',
		'routes/queue/+page.svelte',
		'routes/overview/+page.svelte',
		'routes/+layout.svelte',
		'lib/NewTerminal.svelte',
		'lib/TerminalDock.svelte',
		'lib/NewIssue.svelte',
		'routes/goals/+page.svelte',
		'routes/local/goal/+page.svelte',
		'routes/local/issue/+page.svelte',
		'routes/lane/+page.svelte',
		'routes/issues/+page.svelte',
		'lib/boardCards.svelte.ts',
		'lib/SessionPanels.svelte',
		'routes/inbox/+page.svelte',
		'routes/local/terminal/+page.svelte',
		'routes/work/+page.svelte',
		'routes/+page.svelte'
	];
	const missing = surfaces.filter((path) => {
		const source = sources.find((s) => s.path.split('\\').join('/') === path);
		assert.ok(source, `${path} exists`);
		return !/import \{[^}]*\bassistant\b[^}]*\} from '(#lib|\.)\/mode\.svelte\.ts'/.test(source.text);
	});
	assert.deepEqual(missing, []);
});


void test('the mode store distinguishes Assistant, Pair and Quiet, and model-free Search reads neither helper', () => {
	const store = sources.find((s) => s.path.split('\\').join('/') === 'lib/mode.svelte.ts');
	assert.ok(store, 'mode.svelte.ts exists');
	assert.match(store.text, /export const assistant\b/);
	assert.match(store.text, /export const pairAvailable\b/);
	assert.match(store.text, /Mode\.ASSISTANT/);
	assert.match(store.text, /Mode\.PAIR/);
	assert.match(store.text, /Mode\.QUIET/);
	const search = sources.find((s) => s.path.split('\\').join('/') === 'lib/SearchPane.svelte');
	assert.ok(search, 'SearchPane.svelte exists');
	assert.doesNotMatch(search.text, /mode\.svelte\.ts|\bassistant\b|\bpairAvailable\b/);
});

void test('PairPane is a Pair surface: it reads pairAvailable, never assistant', () => {
	const pane = sources.find((s) => s.path.split('\\').join('/') === 'lib/PairPane.svelte');
	assert.ok(pane, 'PairPane.svelte exists');
	assert.match(pane.text, /import \{[^}]*\bpairAvailable\b[^}]*\} from '(#lib|\.)\/mode\.svelte\.ts'/);
	assert.doesNotMatch(pane.text, /\bassistant\b/);
});
