import { test } from 'node:test';
import assert from 'node:assert/strict';
import { localPr, prHref, prLabel } from './prLinks.ts';

void test('a Local PR opens the Local PR page with its folder and number', () => {
	const url = 'local:/Users/me/My Repo#12';
	assert.deepEqual(localPr(url), { path: '/Users/me/My Repo', n: '12' });
	assert.equal(prHref(url), '/local/pr?path=%2FUsers%2Fme%2FMy+Repo&n=12');
	assert.equal(prHref(url, '/base/local/pr'), '/base/local/pr?path=%2FUsers%2Fme%2FMy+Repo&n=12');
	assert.equal(prLabel(url), '#12');
});

void test('a folder with a # keeps it: the number is after the last one', () => {
	assert.deepEqual(localPr('local:/w/a#b#3'), { path: '/w/a#b', n: '3' });
});

void test('a Forgejo PR opens as it is, labelled by its number', () => {
	const url = 'https://git.example/o/r/pulls/7';
	assert.equal(localPr(url), undefined);
	assert.equal(prHref(url), url);
	assert.equal(prLabel(url), '#7');
});

void test('a local: url with no number is not a Local PR', () => {
	assert.equal(localPr('local:/w/a'), undefined);
	assert.equal(localPr('local:#3'), undefined);
});
