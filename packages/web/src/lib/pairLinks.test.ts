import assert from 'node:assert/strict';
import { test } from 'node:test';
import { answerSegments, type AnswerSegment } from './pairLinks.ts';

const link = (url: string, fetched = true, sourceIndex = 0) => ({ url, fetched, sourceIndex });

void test('markdown links and bare URLs become segments with fetched state and source index', () => {
	const links = [link('https://example.com/a'), link('https://example.com/b', false, -1)];
	const segments = answerSegments('See [A](https://example.com/a) and https://example.com/b.', links);
	assert.deepEqual(segments, [
		{ kind: 'text', text: 'See ' },
		{ kind: 'link', url: 'https://example.com/a', label: 'A', fetched: true, sourceIndex: 0 },
		{ kind: 'text', text: ' and ' },
		{ kind: 'link', url: 'https://example.com/b', label: 'https://example.com/b', fetched: false, sourceIndex: -1 },
		{ kind: 'text', text: '.' }
	]);
});

void test('parenthesized URLs and markdown destinations keep the balanced parentheses', () => {
	const url = 'https://en.wikipedia.org/wiki/Rust_(programming_language)';
	const links = [link(url)];
	assert.deepEqual(answerSegments('Read https://en.wikipedia.org/wiki/Rust_(programming_language), now.', links), [
		{ kind: 'text', text: 'Read ' },
		{ kind: 'link', url, label: url, fetched: true, sourceIndex: 0 },
		{ kind: 'text', text: ', now.' }
	]);
	assert.deepEqual(answerSegments(`See [Rust](${url}).`, links), [
		{ kind: 'text', text: 'See ' },
		{ kind: 'link', url, label: 'Rust', fetched: true, sourceIndex: 0 },
		{ kind: 'text', text: '.' }
	]);
});

void test('URLs not in the answer links, including code, stay plain text', () => {
	const text = 'Use https://other.example/x and [missing](https://missing.example) or `https://example.com/not-links`.\n```\nhttps://example.com/fenced\n```';
	const segments = answerSegments(text, [link('https://example.com/cited')]);
	assert.deepEqual(segments, [{ kind: 'text', text }]);
});

void test('duplicate URLs keep the first link entry and each occurrence points at it', () => {
	const links = [link('https://example.com/a', true, 0), link('https://example.com/b', false, -1), link('https://example.com/a', false, -1)];
	const segments = answerSegments('First https://example.com/a then [b](https://example.com/b) then https://example.com/a', links);
	const linksOut = segments.filter((s): s is Extract<AnswerSegment, { kind: 'link' }> => s.kind === 'link');
	assert.deepEqual(linksOut, [
		{ kind: 'link', url: 'https://example.com/a', label: 'https://example.com/a', fetched: true, sourceIndex: 0 },
		{ kind: 'link', url: 'https://example.com/b', label: 'b', fetched: false, sourceIndex: -1 },
		{ kind: 'link', url: 'https://example.com/a', label: 'https://example.com/a', fetched: true, sourceIndex: 0 }
	]);
});

void test('a URL inside inline code or a fence stays plain even when the same URL is cited outside', () => {
	const url = 'https://example.com/x';
	const segments = answerSegments(`See ${url} and \`${url}\`.\n\`\`\`\n${url}\n\`\`\``, [link(url)]);
	const linksOut = segments.filter((s) => s.kind === 'link');
	assert.equal(linksOut.length, 1);
	const text = segments.filter((s) => s.kind === 'text').map((s) => (s.kind === 'text' ? s.text : '')).join('');
	assert.ok(text.includes(`\`${url}\``));
	assert.ok(text.includes(`\`\`\`\n${url}\n\`\`\``));
});
