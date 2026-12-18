// The screen the app reopens on (packages/web/src/lib/screen.ts).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { checkFor, isItsaplanPage, parseSaved, reopenTo, restore, shouldSave } from './screen.ts';
import type { Tab } from './tabs.ts';

const a: Tab = { id: 'a', url: '/pr/rh/anvil/60?tab=review', title: 'A' };
const b: Tab = { id: 'b', url: '/pr/rh/anvil/66', title: 'B' };
const l: Tab = { id: 'l', url: '/local/review?path=%2Fw%2Fanvil&mode=branch', title: 'main · anvil' };

void test('a screen that loads comes back with its query', () => {
	assert.equal(restore('/local/goal?id=g1', true, []), '/local/goal?id=g1');
	assert.equal(restore('/pr/rh/anvil/60?tab=review', true, [a]), '/pr/rh/anvil/60?tab=review');
	assert.equal(restore('/inbox', true, []), '/inbox');
});

void test("only an itsaplan page waits on itsaplan's status to reopen", () => {
	assert.equal(isItsaplanPage('/itsaplan/issue?id=12'), true);
	assert.equal(isItsaplanPage('/itsaplan'), true);
	assert.equal(isItsaplanPage('/goals'), false);
	assert.equal(isItsaplanPage('/local/issue?id=itsaplan'), false);
});

void test('signed out of itsaplan, a saved itsaplan page reopens on the Overview; other pages as they were', () => {
	assert.equal(restore('/itsaplan', true, [], false), '/overview');
	assert.equal(restore('/itsaplan/issue?id=12', true, [], false), '/overview');
	assert.equal(restore('/itsaplan/issue?id=12', true, [], true), '/itsaplan/issue?id=12');
	assert.equal(restore('/goals', true, [], false), '/goals');
});

void test('a gone goal or issue falls back to Goals, an itsaplan page to its list', () => {
	assert.equal(restore('/local/goal?id=gone', false, []), '/goals');
	assert.equal(restore('/local/issue?id=gone', false, []), '/issues');
	assert.equal(restore('/itsaplan/issue?id=X-1', false, []), '/itsaplan');
	assert.equal(restore('/itsaplan/doc?project=X&id=d', false, []), '/itsaplan');
	assert.equal(restore('/itsaplan/project?key=X', false, []), '/itsaplan');
});

void test('a gone PR or local review falls back to the tab closing it would show, else the Overview', () => {
	assert.equal(restore('/pr/rh/anvil/60', false, [a, b]), '/pr/rh/anvil/66');
	assert.equal(restore('/pr/rh/anvil/66', false, [a, b]), '/pr/rh/anvil/60?tab=review');
	assert.equal(restore('/pr/rh/anvil/60', false, [a]), '/overview');
	assert.equal(restore('/pr/rh/anvil/1', false, [a]), '/overview');
	assert.equal(restore('/local/review?path=%2Fw%2Fanvil', false, [b, l]), '/pr/rh/anvil/66');
	assert.equal(restore('/local/review?path=%2Fw%2Fanvil', false, [l, a]), '/pr/rh/anvil/60?tab=review');
	// A gone page's pinned tab still falls back: never to its own dead address.
	assert.equal(restore('/pr/rh/anvil/60', false, [{ ...a, pinned: true }, b]), '/pr/rh/anvil/66');
	assert.equal(restore('/pr/rh/anvil/60', false, [{ ...a, pinned: true }]), '/overview');
});

void test('an unknown route goes to the Overview', () => {
	assert.equal(restore('/nowhere', true, []), '/overview');
	assert.equal(checkFor('/nowhere').kind, 'unknown');
	assert.deepEqual(checkFor('/pr/rh/anvil/7'), { kind: 'pr', owner: 'rh', repo: 'anvil', index: 7 });
});

void test('a damaged, foreign or workbench entry is nothing to restore', () => {
	for (const raw of [null, 42, '', 'goals', '//evil.example', 'https://x', '/workbench', '/workbench?x=1']) assert.equal(parseSaved(raw), null, String(raw));
	assert.equal(parseSaved('/local/goal?id=g1'), '/local/goal?id=g1');
});

void test('`/` is not saved on the first load but is later; any other first URL is saved; the workbench never', () => {
	assert.equal(shouldSave('/', true), false);
	assert.equal(shouldSave('/', false), true);
	assert.equal(shouldSave('/inbox?x=1', true), true);
	assert.equal(shouldSave('/workbench', false), false);
});

void test('the restore goes only while the window still shows the start page; a screen picked during the check stands', () => {
	assert.equal(reopenTo('/', '/local/goal?id=g1', true, []), '/local/goal?id=g1');
	assert.equal(reopenTo('/inbox', '/local/goal?id=g1', true, []), null);
	assert.equal(reopenTo('/?x=1', '/local/goal?id=g1', true, []), null);
});
