import assert from 'node:assert/strict';
import { test } from 'node:test';
import { anchor, linksIn, pieces } from './links.ts';

/** The columns left blank after the row that ends at `end`, a letter to a column. */
const blank = (text: string, cols = 80) => (end: number) => (cols - ((end - text.lastIndexOf('\n', end - 1) - 1) % cols)) % cols;
const urls = (text: string, cols = 80) => linksIn(text, blank(text, cols)).map((l) => l.url);

void test('a link broken over rows is one, whoever broke it', () => {
	const url = 'https://a.test/local/terminal?id=12345678&from=session';
	const at = (n: number, indent = '') => url.match(new RegExp(`.{1,${n}}`, 'g'))!.join(`\n${indent}`);
	// The terminal's own break, once redrawn: a full row, then the rest at the start of the next.
	assert.deepEqual(urls(`${at(20)}\nnext`, 20), [url]);
	// A program's, indented, a few columns short of the edge.
	assert.deepEqual(urls(at(20, '  '), 23), [url]);
	// A line the terminal joined again already.
	assert.deepEqual(urls(`see ${url} now`, 20), [url]);
	assert.deepEqual(urls('https://a.test/?u=\nhttps://b.test', 18), ['https://a.test/?u=', 'https://b.test']);
	assert.deepEqual(urls('https://a.test/?to\n=https://b.test/1', 18), ['https://a.test/?to=https://b.test/1']);
	assert.deepEqual(linksIn(`需求已确认请 ${at(20)}`, () => 0).map((l) => l.url), [url], 'as many columns as the terminal says');
	const text = `see\n${at(20)}`;
	const [link] = linksIn(text, blank(text, 20));
	assert.equal(text.slice(link.start, link.end), at(20));
});

void test("the next line's words are not the link's", () => {
	assert.deepEqual(urls('https://a.test/one\nnext', 40), ['https://a.test/one']);
	assert.deepEqual(urls('https://a.test/one\nnext', 20), ['https://a.test/one'], 'near the edge, a plain word');
	assert.deepEqual(urls('https://a.test/one\n- 2 more', 18), ['https://a.test/one'], 'a list');
	assert.deepEqual(urls('https://a.test/one\nhttps://a.test/two', 18), ['https://a.test/one', 'https://a.test/two']);
	assert.deepEqual(urls('https://a.test/one\n\nhttps://a.test/two', 18), ['https://a.test/one', 'https://a.test/two']);
});

void test('what stands around a link is left out, and only web links count', () => {
	assert.deepEqual(urls('(https://a.test/x). **https://a.test/y** "https://a.test/z", <https://a.test/w>'), ['x', 'y', 'z', 'w'].map((p) => `https://a.test/${p}`));
	assert.deepEqual(urls('https://a.test/a_(b)?q=[1] [t](https://a.test/c)!'), ['https://a.test/a_(b)?q=[1]', 'https://a.test/c']);
	assert.deepEqual(urls('javascript:alert(1) file:///etc/passwd ftp://a.test http:// http://:'), []);
});

void test('the text is cut at its links and the held word, and stays whole', () => {
	const text = 'run foo(bar-1) at\nhttps://a.test/x\nend';
	const held = (at: number) => pieces(text, blank(text), at).find((p) => p.held);
	for (const at of [undefined, 0, 9, 20, text.length]) assert.equal(pieces(text, blank(text), at).map((p) => p.text).join(''), text);
	assert.equal(held(text.indexOf('ar-1'))?.text, 'bar-1');
	assert.equal(held(text.indexOf(' foo'))?.text, 'run', 'just past a word');
	assert.deepEqual(held(text.indexOf('a.test')), { text: 'https://a.test/x', url: 'https://a.test/x', held: true });
	assert.equal(held(text.length)?.text, 'end');
	assert.deepEqual(pieces('a\n\n\nb', () => 0, 2), [{ text: 'a\n' }, { text: '', held: true }, { text: '\n\nb' }]);
	for (const at of [text.indexOf('\nend'), text.indexOf('\nend') + 1]) assert.equal(pieces(text, blank(text), at).filter((p) => p.held).length, 1, 'one place');
	assert.deepEqual(pieces('', () => 0), []);
	const last = 'see https://a.test/x';
	assert.deepEqual(pieces(last, blank(last), last.length), [{ text: 'see ' }, { text: 'https://a.test/x', url: 'https://a.test/x', held: true }], 'at the end of a link that ends the text');
});

void test('a link to this Anvil stays in it, any other opens beside it', () => {
	const to = (url: string, address = 'https://mac.tail.test') => anchor(url, 'tauri://localhost', address);
	assert.deepEqual(to('https://mac.tail.test/local/pr?n=1#x'), { href: 'tauri://localhost/local/pr?n=1#x' });
	assert.deepEqual(anchor('http://here.test:1/work', 'http://here.test:1'), { href: 'http://here.test:1/work' });
	assert.deepEqual(to('https://mac.tail.test//evil.test/x'), { href: 'tauri://localhost//evil.test/x' });
	for (const url of ['https://mac.tail.test.evil.test/', 'http://mac.tail.test/', 'https://mac.tail.test@evil.test/']) assert.deepEqual(to(url), { href: url, target: '_blank', rel: 'noreferrer' });
	assert.equal(to('https://b.test/', '').target, '_blank');
	assert.equal(to('https://b\u0430nk.test/').href, 'https://xn--bnk-6cd.test/', 'as the browser goes there');
});
