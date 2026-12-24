import { test } from 'node:test';
import assert from 'node:assert/strict';
import { SEARCH_PANE_KEY, detach, insert, isLive, isPairPane, keepsTab, newTab, pairPane, paneIdsOf, parseTabs, searchPane, sessionPane, sessionsOf, settle, stateLabel, type Node } from './consoleLayout.ts';

const p = (session: string): Node => sessionPane(session);

void test('a split nests: right of a, then below b', () => {
	const row = insert(p('a'), 'a', p('b'), 'right');
	assert.deepEqual(row, { dir: 'row', ratio: 0.5, a: p('a'), b: p('b') });
	const grid = insert(row, 'b', p('c'), 'bottom');
	assert.deepEqual(sessionsOf(grid), ['a', 'b', 'c']);
	assert.deepEqual(insert(p('a'), 'a', p('z'), 'top'), { dir: 'col', ratio: 0.5, a: p('z'), b: p('a') });
});

void test('an ended session leaves its group; the last one ends the tab; a new running one gets a tab', () => {
	const group = newTab(insert(p('a'), 'a', p('b'), 'right'));
	group.focus = 'b';
	const out = settle([group, newTab(p('c'))], ['a', 'd'], ['a', 'b', 'c', 'd'], []);
	assert.deepEqual(
		out.map((t) => sessionsOf(t.root)),
		[['a'], ['d']]
	);
	assert.equal(out[0].focus, 'a');
	assert.equal(out[0].key, group.key);
});

void test('a session placed before the list has it stays; one the list dropped goes', () => {
	const tab = newTab(insert(p('a'), 'a', p('new'), 'right'));
	assert.deepEqual(sessionsOf(settle([tab], ['a'], ['a'], ['new'])[0].root), ['a', 'new']);
	assert.deepEqual(sessionsOf(settle([tab], ['a'], ['a'], [])[0].root), ['a']);
});

void test('detach takes a session out of its tab', () => {
	const tabs = [newTab(insert(p('a'), 'a', p('b'), 'bottom')), newTab(p('c'))];
	assert.deepEqual(
		detach(tabs, 'b').map((t) => sessionsOf(t.root)),
		[['a'], ['c']]
	);
	assert.equal(detach(tabs, 'c').length, 1);
});

void test('stored tabs read back, and junk is dropped', () => {
	const tabs = [newTab(insert(p('a'), 'a', p('b'), 'right'))];
	assert.deepEqual(parseTabs(JSON.parse(JSON.stringify(tabs))), tabs);
	assert.deepEqual(parseTabs([{ key: 'k', root: { dir: 'x', a: p('a'), b: p('b') } }, 7, null]), []);
	assert.deepEqual(parseTabs('nope'), []);
});

void test('a crashing or paused session keeps its tab without a process; a cancelled one leaves while it still runs', () => {
	assert.equal(keepsTab({ running: false, state: 'crashing' }), true);
	assert.equal(keepsTab({ running: false, state: 'paused' }), true);
	assert.equal(keepsTab({ running: true, state: 'cancelled' }), false);
	assert.equal(keepsTab({ running: true, state: '' }), true);
	assert.equal(keepsTab({ running: false, state: '' }), false);
});

void test('a session at rest keeps its tab and says what it waits for', () => {
	assert.equal(keepsTab({ running: false, state: 'awaiting' }), true);
	assert.equal(isLive({ state: 'awaiting' }), true);
	assert.equal(isLive({ state: 'closed' }), false);
	assert.equal(stateLabel({ state: 'awaiting', waking: false }), 'waiting on its pull request');
	assert.equal(stateLabel({ state: 'awaiting', waking: true }), 'waiting to wake');
	assert.equal(stateLabel({ state: 'crashing', waking: false }), 'keeps exiting');
	assert.equal(stateLabel({ state: 'paused', waking: false }), 'paused');
	assert.equal(isLive({ state: 'waiting' }), true);
	assert.equal(keepsTab({ running: false, state: 'waiting' }), true);
	assert.equal(stateLabel({ state: 'waiting', waking: false, waitsFor: 'a review in site uses this model' }), 'Waiting: a review in site uses this model');
});


void test('a search pane survives settle while dead session panes leave', () => {
	const mixed = newTab(insert(p('a'), 'a', searchPane(), 'right'));
	const dead = newTab(p('gone'));
	const out = settle([mixed, dead], ['a'], ['a', 'gone'], []);
	assert.deepEqual(
		out.map((t) => paneIdsOf(t.root)),
		[['a', SEARCH_PANE_KEY]]
	);
	assert.equal(out[0].focus, 'a');

	const only = newTab(searchPane());
	assert.deepEqual(
		settle([only], [], [], []).map((t) => paneIdsOf(t.root)),
		[[SEARCH_PANE_KEY]]
	);
});

void test('search panes round-trip and old stored session panes normalize', () => {
	const tab = newTab(insert(p('a'), 'a', searchPane(), 'right'));
	assert.deepEqual(parseTabs(JSON.parse(JSON.stringify([tab]))), [tab]);
	assert.deepEqual(parseTabs([{ key: 'k', root: { session: 'a' }, focus: 'a' }]), [
		{ key: 'k', root: { kind: 'session', session: 'a' }, focus: 'a' }
	]);
	const oldSplit = parseTabs([
		{
			key: 'k',
			root: { dir: 'row', ratio: 0.4, a: { session: 'a' }, b: { kind: 'search', key: SEARCH_PANE_KEY } },
			focus: SEARCH_PANE_KEY
		}
	]);
	assert.deepEqual(paneIdsOf(oldSplit[0].root), ['a', SEARCH_PANE_KEY]);
	assert.equal(oldSplit[0].focus, SEARCH_PANE_KEY);
});

void test('pane identities drive insert and detach geometry for search panes', () => {
	const mixed = newTab(insert(p('a'), 'a', searchPane(), 'right'));
	const more = insert(mixed.root, SEARCH_PANE_KEY, p('b'), 'bottom');
	assert.deepEqual(paneIdsOf(more), ['a', SEARCH_PANE_KEY, 'b']);
	assert.deepEqual(paneIdsOf(insert(searchPane(), SEARCH_PANE_KEY, p('c'), 'left')), ['c', SEARCH_PANE_KEY]);

	assert.deepEqual(
		detach([mixed], SEARCH_PANE_KEY).map((t) => paneIdsOf(t.root)),
		[['a']]
	);
	assert.deepEqual(
		detach([mixed], 'a').map((t) => paneIdsOf(t.root)),
		[[SEARCH_PANE_KEY]]
	);
	assert.deepEqual(
		detach([newTab(searchPane())], SEARCH_PANE_KEY),
		[]
	);
});

void test('pair panes are keyed by repository, survive settle, round-trip and detach by repository path', () => {
	const repo = '/work/app';
	const pair = pairPane(repo);
	assert.equal(isPairPane(pair), true);
	assert.deepEqual(pair, { kind: 'pair', key: repo });
	const mixed = newTab(insert(p('a'), 'a', pair, 'right'));
	assert.deepEqual(sessionsOf(mixed.root), ['a']);
	assert.deepEqual(paneIdsOf(mixed.root), ['a', repo]);
	assert.deepEqual(
		settle([mixed], ['a'], ['a'], []).map((t) => paneIdsOf(t.root)),
		[['a', repo]]
	);
	assert.deepEqual(parseTabs(JSON.parse(JSON.stringify([mixed]))), [mixed]);
	assert.deepEqual(
		detach([mixed], repo).map((t) => paneIdsOf(t.root)),
		[['a']]
	);
	assert.deepEqual(
		settle([newTab(pair)], [], [], []).map((t) => paneIdsOf(t.root)),
		[[repo]]
	);
});
