import assert from 'node:assert/strict';
import { test } from 'node:test';
import { keepTyped, leaver, takeTyped, watchSignIn } from './signIn.ts';

const answer = (status: number, headers = {}) => () => Promise.resolve(new Response('', { status, headers }));

void test("only the check's own refusal leaves the page: a forge's 401 stays", async () => {
	let left = 0;
	const leave = () => left++;
	assert.equal((await watchSignIn(answer(401), leave)('/api/x')).status, 401);
	assert.equal((await watchSignIn(answer(200), leave)('/api/x')).status, 200);
	assert.equal(left, 0);
	// Signed out, or access turned off.
	for (const status of [401, 403]) assert.equal((await watchSignIn(answer(status, { 'x-anvil-sign-in': '1' }), leave)('/api/x')).status, status);
	assert.equal(left, 2);
});

/** A window at `/local/review?path=/a&tab=x`, alone or in a frame, and what it did. */
function windowAt(framed: boolean, ancestorOrigins?: string[]) {
	const went: unknown[] = [];
	const page = {
		location: { pathname: '/local/review', search: '?path=/a&tab=x', origin: 'http://127.0.0.1:7878', ancestorOrigins, assign: (to: string) => went.push(to) },
		parent: { postMessage: (...args: unknown[]) => went.push(args) }
	} as unknown as Parameters<typeof leaver>[0];
	Object.assign(page, { top: framed ? page.parent : page });
	return { page, went };
}

void test('refused calls together leave once, for the password page and back', () => {
	const { page, went } = windowAt(false);
	const leave = leaver(page);
	leave();
	leave();
	assert.deepEqual(went, ['/sign-in?to=%2Flocal%2Freview%3Fpath%3D%2Fa%26tab%3Dx']);
});

void test('what was being typed is kept for the way back, once', () => {
	const kept = new Map<string, string>();
	const sessionStorage = { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => void kept.set(k, v), removeItem: (k: string) => void kept.delete(k) } as unknown as Storage;
	const { page, went } = windowAt(false);
	Object.assign(page, { sessionStorage });
	let text = 'Half';
	keepTyped('test', () => ({ text }));
	keepTyped('broken', () => {
		throw new Error('cannot be kept');
	});
	text = 'Half a reply';
	leaver(page)();
	assert.equal(went.length, 1);
	assert.deepEqual(takeTyped('test', sessionStorage), { text: 'Half a reply' });
	assert.equal(takeTyped('test', sessionStorage), undefined);
});

void test('a frame tells the page around it instead', () => {
	const app = windowAt(true, ['tauri://localhost']);
	leaver(app.page)();
	assert.deepEqual(app.went, [[{ type: 'signed-out' }, 'tauri://localhost']]);
	const firefox = windowAt(true);
	leaver(firefox.page)();
	assert.deepEqual(firefox.went, [[{ type: 'signed-out' }, 'http://127.0.0.1:7878']]);
});
