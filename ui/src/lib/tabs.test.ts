// The tab strip's rules (ui/src/lib/tabs.ts).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { closed, opened, retitled, tabKey, updated, type OpenPr } from './tabs.ts';

const a: OpenPr = { repo: 'rh/anvil', number: 60, title: 'Group sessions 3a' };
const b: OpenPr = { repo: 'rh/anvil', number: 66, title: 'Tauri 3' };
const c: OpenPr = { repo: 'rh/other', number: 60, title: 'Another repo' };

void test('a PR opens at the end, once, and the same number in another repository is another tab', () => {
	const list = opened(opened(opened([], a), b), c);
	assert.deepEqual(list.map(tabKey), ['rh/anvil#60', 'rh/anvil#66', 'rh/other#60']);
	assert.deepEqual(opened(list, a).map(tabKey), list.map(tabKey));
});

void test('opening again keeps the place and learns the title, but an empty title never erases one', () => {
	const list = opened([{ ...a, title: '' }, b], a);
	assert.deepEqual(list, [a, b]);
	assert.equal(opened(list, { ...a, title: '' }), list);
});

void test('closing another tab stays put; closing the one showing moves to the next, else the previous, else none', () => {
	const list = [a, b, c];
	assert.deepEqual(closed(list, tabKey(b), tabKey(a)), { list: [a, c], next: undefined });
	assert.deepEqual(closed(list, tabKey(b), tabKey(b)).next, c);
	assert.deepEqual(closed(list, tabKey(c), tabKey(c)).next, b);
	assert.equal(closed([a], tabKey(a), tabKey(a)).next, null);
	assert.deepEqual(closed(list, 'rh/anvil#1', tabKey(a)), { list, next: undefined });
});

void test('a title names an open tab but never reopens a closed one', () => {
	assert.deepEqual(retitled([{ ...a, title: '' }, b], a), [a, b]);
	const list = [b];
	assert.equal(retitled(list, a), list);
});

void test('a local review is one tab per folder: it keeps its place, follows the last address, and keeps its name', () => {
	const r = { path: '/work/anvil', query: 'path=%2Fwork%2Fanvil', title: '' };
	const list = opened([a], r);
	assert.deepEqual(list.map(tabKey), ['rh/anvil#60', 'local:/work/anvil']);
	const named = retitled(list, { ...r, title: 'main · anvil' });
	const moved = opened(named, { ...r, query: 'path=%2Fwork%2Fanvil&tab=guide' });
	assert.deepEqual(moved[1], { path: '/work/anvil', query: 'path=%2Fwork%2Fanvil&tab=guide', title: 'main · anvil' });
	assert.equal(moved.length, 2);
});

void test('a preview takes the place of the last preview; a kept tab is never replaced', () => {
	const list = opened(opened([a], { ...b, preview: true }), { ...c, preview: true });
	assert.deepEqual(list.map(tabKey), ['rh/anvil#60', 'rh/other#60']);
	assert.equal(list[1].preview, true);
	const kept = updated(list, tabKey(c), { preview: false });
	assert.deepEqual(opened(kept, { ...b, preview: true }).map(tabKey), ['rh/anvil#60', 'rh/other#60', 'rh/anvil#66']);
});

void test('visiting a kept tab leaves it kept; another sub-tab of a preview keeps it', () => {
	const list = opened([a], { ...a, preview: true });
	assert.equal(list[0].preview, undefined);
	const shown = opened([], { ...b, query: 'tab=changes', preview: true });
	assert.equal(opened(shown, { ...b, query: 'tab=changes', preview: true })[0].preview, true);
	assert.equal(opened(shown, { ...b, query: 'tab=review', preview: true })[0].preview, undefined);
});

void test('a title arriving later keeps a preview a preview', () => {
	const list = opened([], { ...b, title: '', preview: true });
	assert.equal(retitled(list, b)[0].preview, true);
});

void test('updated marks work finished and returns the same list when nothing changes', () => {
	const list = [a];
	const fresh = updated(list, tabKey(a), { fresh: true });
	assert.equal(fresh[0].fresh, true);
	assert.equal(updated(list, tabKey(a), { fresh: false }), list);
	assert.equal(updated(list, 'nope#1', { fresh: true }), list);
});
