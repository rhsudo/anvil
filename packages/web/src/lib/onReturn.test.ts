import assert from 'node:assert/strict';
import { test } from 'node:test';
import { onReturn } from './onReturn.ts';

void test('a page reads again as it shows or gets the focus, once for both, never as it hides, and not once stopped', (t) => {
	t.mock.timers.enable({ apis: ['Date'], now: 10_000 });
	const document = Object.assign(new EventTarget(), { visibilityState: 'visible' });
	const page = Object.assign(new EventTarget(), { document }) as unknown as Parameters<typeof onReturn>[1] & EventTarget;
	let reads = 0;
	const stop = onReturn(() => reads++, page);
	const show = (visibilityState: string) => {
		document.visibilityState = visibilityState;
		document.dispatchEvent(new Event('visibilitychange'));
	};
	show('hidden');
	assert.equal(reads, 0);
	show('visible');
	page.dispatchEvent(new Event('focus'));
	assert.equal(reads, 1);
	t.mock.timers.tick(5_000);
	page.dispatchEvent(new Event('focus'));
	assert.equal(reads, 2);
	stop();
	t.mock.timers.tick(5_000);
	show('visible');
	page.dispatchEvent(new Event('focus'));
	assert.equal(reads, 2);
});
