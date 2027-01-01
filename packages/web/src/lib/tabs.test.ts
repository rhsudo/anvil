// The tab strip's rules (packages/web/src/lib/tabs.ts).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { closed, openedBeside, pageName, parseTabs, pinned, samePage, tabKey, tabUrl, unpinned, updated, visited, workKey, type Tab } from './tabs.ts';

const t = (id: string, url: string, pin = false): Tab => ({ id, url, title: id, ...(pin ? { pinned: true } : {}) });
const ids = (list: Tab[]) => list.map((x) => x.id);
const never = () => false;

void test('a visit changes the tab showing, and its title waits for the new page; another view of the page keeps it', () => {
	const list = [t('a', '/issues'), t('b', '/goals')];
	const r = visited(list, 'a', '/local/issue?id=1', never, 'n');
	assert.equal(r.active, 'a');
	assert.deepEqual(r.list[0], { id: 'a', url: '/local/issue?id=1', title: '', trail: [{ url: '/issues', name: 'Issues' }] });
	const pr = [t('p', '/pr/rh/anvil/6')];
	assert.equal(visited(pr, 'p', '/pr/rh/anvil/6?tab=review', never, 'n').list[0].title, 'p');
	assert.equal(visited(list, 'a', '/issues', never, 'n').list, list);
});

void test('a held tab keeps its page: a visit away opens beside it, after the pinned tabs when it is pinned', () => {
	const list = [t('p', '/issues', true), t('q', '/goals', true), t('a', '/work')];
	const r = visited(list, 'p', '/local/issue?id=1', (x) => !!x.pinned, 'n');
	assert.equal(r.active, 'n');
	assert.deepEqual(ids(r.list), ['p', 'q', 'n', 'a']);
	assert.equal(r.list[0].url, '/issues');
	// Another view of its own page stays in it.
	assert.equal(visited(list, 'p', '/issues?view=board', (x) => !!x.pinned, 'n').list[0].url, '/issues?view=board');
	// An ordinary tab held (a review running) opens the visit right after it.
	const busy = visited(list, 'a', '/inbox', (x) => x.id === 'a', 'n');
	assert.deepEqual(ids(busy.list), ['p', 'q', 'a', 'n']);
	assert.deepEqual(ids(openedBeside(list, 'p', '/inbox', 'm')), ['p', 'q', 'm', 'a']);
});

void test('a tab keeps the pages it came through: leaving one adds it, returning to it takes it off', () => {
	const go = (list: Tab[], url: string, entered = false) => visited(list, 'a', url, never, 'n', entered).list;
	const work = { url: '/work?x=1', name: 'Work queue' };
	const goal = { url: '/local/goal?id=g', name: 'Faster reviews' };
	// A listed page goes by its own name, whatever title the tab had; a goal by its title.
	const onGoal = go([{ id: 'a', url: '/work?x=1', title: 'stale' }], '/local/goal?id=g').map((x) => ({ ...x, title: 'Faster reviews' }));
	assert.deepEqual(onGoal[0].trail, [work]);
	const onIssue = go(onGoal, '/local/issue?id=1');
	assert.deepEqual(onIssue[0].trail, [work, goal]);
	// Another view of the page, and a reload, keep the trail.
	assert.deepEqual(go(onIssue, '/local/issue?id=1&view=x')[0].trail, [work, goal]);
	assert.equal(go(onIssue, '/local/issue?id=1', true), onIssue);
	// Back on the goal, the way back is the Work queue again, not the issue.
	assert.deepEqual(go(onIssue, '/local/goal?id=g')[0].trail, [work]);
	// Another page opened fresh, and a new tab, came from nowhere.
	assert.deepEqual(go(onIssue, '/local/issue?id=2', true)[0].trail, []);
	assert.equal(visited(onIssue, 'a', '/inbox', () => true, 'n').list[1].trail, undefined);
	let long = [t('a', '/work')];
	for (let i = 0; i < 30; i++) long = go(long, `/local/issue?id=${i}`);
	assert.equal(long[0].trail?.length, 20);
});

void test('a saved trail loads without its damaged entries; a tab saved before trails has none', () => {
	const kept = { url: '/work', name: 'Work queue' };
	const trail = [kept, { url: '//evil', name: 'x' }, { url: 'javascript:alert(1)', name: 'x' }, { url: '/inbox' }, null];
	assert.deepEqual(parseTabs([{ id: 'x', url: '/issues', title: '', trail }], () => ''), [{ id: 'x', url: '/issues', title: '', trail: [kept] }]);
	assert.deepEqual(parseTabs([{ id: 'x', url: '/issues', title: '' }], () => ''), [{ id: 'x', url: '/issues', title: '' }]);
	assert.deepEqual(parseTabs([{ id: 'x', url: '/issues', title: '', trail: 7 }], () => ''), [{ id: 'x', url: '/issues', title: '' }]);
});

void test('Settings saved at its old address, `/`, is at its own, as a tab and in a trail', () => {
	const saved = (url: string) => [{ id: 'x', url, title: '', pinned: true, trail: [{ url, name: 'Settings' }] }];
	assert.deepEqual(parseTabs(saved('/'), () => ''), saved('/settings'));
	assert.deepEqual(parseTabs(saved('/?section=ai'), () => ''), saved('/settings?section=ai'));
	assert.deepEqual(parseTabs(saved('/inbox'), () => ''), saved('/inbox'));
});

void test('a saved address a browser would read as another site is dropped, as a tab and in a trail', () => {
	for (const url of ['//evil', '/\\evil', '/\t/evil', '/\n\\evil', '/\r/evil', 'https://evil', '']) {
		assert.deepEqual(parseTabs([{ id: 'x', url, title: '' }], () => ''), [], JSON.stringify(url));
		assert.deepEqual(parseTabs([{ id: 'x', url: '/', title: '', trail: [{ url, name: 'x' }] }], () => '')[0].trail, [], JSON.stringify(url));
	}
});

void test('the same page is the same path and the same issue, goal, folder or project; a view may differ', () => {
	assert.ok(samePage('/local/review?path=%2Fa&mode=branch', '/local/review?path=%2Fa'));
	assert.ok(!samePage('/local/review?path=%2Fa', '/local/review?path=%2Fb'));
	assert.ok(!samePage('/local/issue?id=1', '/local/issue?id=2'));
	assert.ok(samePage('/issues', '/issues?view=board'));
	// Two Local PRs in one folder are two pages.
	assert.ok(!samePage('/local/pr?path=%2Fa&n=1', '/local/pr?path=%2Fa&n=2'));
	assert.ok(samePage('/local/pr?path=%2Fa&n=1&tab=review', '/local/pr?path=%2Fa&n=1'));
});

void test('pinning moves the tab after the pinned ones, and nothing else; unpinning returns it', () => {
	const list = [t('p', '/inbox', true), t('a', '/work'), t('b', '/issues')];
	const r = pinned(list, 'b');
	assert.deepEqual(ids(r), ['p', 'b', 'a']);
	assert.deepEqual(r[1], { id: 'b', url: '/issues', title: 'b', pinned: true });
	assert.equal(pinned(r, 'b'), r);
	const u = unpinned(r, 'p');
	assert.deepEqual(ids(u), ['b', 'p', 'a']);
	assert.equal(u[1].pinned, undefined);
});

void test('closing skips pinned tabs and shows the neighbour, else the last pinned, else none', () => {
	const list = [t('p', '/inbox', true), t('a', '/work'), t('b', '/issues'), t('c', '/goals')];
	assert.deepEqual(closed(list, (x) => x.id === 'b', 'a'), { list: [list[0], list[1], list[3]], next: 'a' });
	assert.equal(closed(list, (x) => x.id === 'b', 'b').next, 'c');
	assert.equal(closed(list, (x) => x.id === 'c', 'c').next, 'b');
	// Close others, then Close all: the pinned tab stays and shows.
	assert.deepEqual(ids(closed(list, (x) => x.id !== 'b', 'b').list), ['p', 'b']);
	const all = closed(list, () => true, 'b');
	assert.deepEqual(all, { list: [list[0]], next: 'p' });
	assert.equal(closed(list, (x) => x.id === 'p', 'p').next, 'p');
	assert.equal(closed([t('a', '/work')], () => true, 'a').next, null);
});

void test('a title and work finished are noted; nothing changed is the same list', () => {
	const list = [t('a', '/work')];
	assert.equal(updated(list, 'a', { title: 'a' }), list);
	assert.equal(updated(list, 'a', { fresh: true })[0].fresh, true);
	assert.equal('fresh' in updated(updated(list, 'a', { fresh: true }), 'a', { fresh: false })[0], false);
});

void test('saved tabs load, older PR and review tabs included; damaged ones drop and pinned ones come first', () => {
	let n = 0;
	const list = parseTabs(
		[
			{ repo: 'rh/anvil', number: 6, title: 'Six', query: 'tab=review' },
			{ path: '/w/a', query: 'path=%2Fw%2Fa', title: 'main · a' },
			{ id: 'x', url: '/issues', title: 'Issues', pinned: true },
			{ id: 'y', url: '//evil' },
			7
		],
		() => `n${n++}`
	);
	assert.deepEqual(list, [
		{ id: 'x', url: '/issues', title: 'Issues', pinned: true },
		{ id: 'n0', url: '/pr/rh/anvil/6?tab=review', title: 'Six' },
		{ id: 'n1', url: '/local/review?path=%2Fw%2Fa', title: 'main · a' }
	]);
	assert.deepEqual(parseTabs('no', () => ''), []);
});

void test('a tab is named by its page until the page titles it, and its work is found by its address', () => {
	assert.equal(pageName('/work'), 'Work queue');
	assert.equal(pageName('/pr/rh/anvil/6?tab=review'), 'anvil #6');
	assert.equal(workKey('/pr/rh/anvil/6?tab=review'), 'rh/anvil#6');
	assert.equal(workKey('/local/review?path=%2Fw%2Fa&mode=all'), 'local:/w/a');
	assert.equal(workKey('/issues'), null);
	// A Local PR's work is its own, not its folder's review's.
	assert.equal(workKey('/local/pr?path=%2Fw%2Fa&n=3&tab=review'), 'local:/w/a#3');
	assert.equal(tabKey({ path: '/w/a', number: 3 }), 'local:/w/a#3');
	assert.equal(tabKey({ path: '/w/a', number: 0 }), 'local:/w/a');
	// A one-off `terminal` is not kept.
	assert.equal(tabUrl('/local/review?path=%2Fa&terminal=x'), '/local/review?path=%2Fa');
	assert.equal(tabUrl('/issues'), '/issues');
});
