import assert from 'node:assert/strict';
import { test } from 'node:test';
import { fullTitle, pageOf } from './title.ts';

void test("a title ends in this Anvil's name, and Anvil's own tabs leave it out", () => {
	for (const anvil of ['', 'studio', 'My · Mac (2)']) {
		assert.equal(pageOf(fullTitle('Fix · it', anvil), anvil), 'Fix · it');
		assert.equal(pageOf(fullTitle('', anvil), anvil), '');
	}
	assert.equal(fullTitle('Goals', 'studio'), 'Goals · studio · Anvil');
});
