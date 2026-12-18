import { test } from 'node:test';
import assert from 'node:assert/strict';
import { detach, insert, keepsTab, newTab, parseTabs, settle, sessionsOf, type Node } from './consoleLayout.ts';

const p = (session: string): Node => ({ session });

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
