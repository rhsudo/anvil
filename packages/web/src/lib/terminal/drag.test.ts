import assert from 'node:assert/strict';
import { test } from 'node:test';
import { glide } from './drag.ts';

void test('a glide goes as far on a 60 Hz screen as on a 120 Hz one, and stops', () => {
	const far = (hz: number) => {
		let [speed, total] = [2, 0];
		for (let ms = 0; ms < 6000; ms += 1000 / hz) {
			const next = glide(speed, 1000 / hz);
			speed = next.speed;
			total += next.moved;
		}
		assert.ok(speed < 0.001, `still at ${speed}`);
		return Math.round(total);
	};
	assert.equal(far(60), far(120));
	// An iPhone's page flicked at 2 px/ms goes on for about 1000 px.
	assert.ok(Math.abs(far(60) - 1000) < 5, `${far(60)}`);
});
