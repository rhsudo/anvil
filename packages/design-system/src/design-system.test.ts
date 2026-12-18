// Source checks over the design system: invariant 5 (Tailwind v4 utilities only, no component <style> blocks) and
// the package's public surface. Run with the UI's tests: `cd packages/web && npm test`.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';

const root = import.meta.dirname;
const sources = readdirSync(root, { recursive: true })
	.map(String)
	.filter((p) => p.endsWith('.svelte'))
	.map((p) => ({ path: p, text: readFileSync(join(root, p), 'utf8') }));

void test('no component <style> blocks: the design system is Tailwind utilities only', () => {
	const hits = sources.filter((s) => /<style[\s>]/.test(s.text)).map((s) => s.path);
	assert.deepEqual(hits, []);
});

void test('every component is exported from src/index.ts', () => {
	const components = readdirSync(join(root, 'components')).map(String).filter((p) => p.endsWith('.svelte'));
	const barrel = readFileSync(join(root, 'index.ts'), 'utf8');
	const missing = components.filter((file) => !barrel.includes(`./components/${file}`));
	assert.deepEqual(missing, []);
});

void test('the scan sees the components', () => {
	assert.ok(sources.some((s) => s.path.endsWith('Button.svelte')));
});

const components = sources.filter((s) => s.path.startsWith('components'));

void test('no hex colours in components: colour comes from the theme tokens', () => {
	const hits = components.filter((s) => /#[0-9a-fA-F]{3}(?:[0-9a-fA-F]{3})?\b/.test(s.text)).map((s) => s.path);
	assert.deepEqual(hits, []);
});

void test('a field label points at the id its control renders, and that id always exists', () => {
	// A field hands one id to Field (whose label points at it) and to its control; the id is the caller's or
	// $props.id(), never undefined. CheckboxField frames itself, with the same rule.
	const fields = components.filter((s) => s.path !== join('components', 'Field.svelte') && /<Field |<label for=/.test(s.text));
	const hits = fields
		.filter(
			(s) =>
				!/const inputId = \$derived\(id \?\? fallbackId\)/.test(s.text) ||
				!s.text.includes('$props.id()') ||
				!/<(input|textarea|select|button)\b[^>]*\bid=\{inputId\}/.test(s.text) ||
				!(/<Field id=\{inputId\}/.test(s.text) || /<label for=\{inputId\}/.test(s.text))
		)
		.map((s) => s.path);
	assert.ok(fields.length >= 4, `the fields: ${fields.map((s) => s.path).join(', ')}`);
	assert.deepEqual(hits, []);
});

void test('no interactive element inside a button', () => {
	const hits = components
		.filter((s) => {
			let depth = 0;
			for (const [tag] of s.text.matchAll(/<button\b|<\/button\s*>|role="button"|<a\b/g)) {
				if (tag.startsWith('</')) depth--;
				else if (depth > 0) return true;
				else if (tag === '<button') depth++;
			}
			return false;
		})
		.map((s) => s.path);
	assert.deepEqual(hits, []);
});

void test('pull request rows are keyed by repository and number, never by number alone', () => {
	// Numbers restart at 1 in each repository, so two watched repositories both have a #1.
	const hits = components.filter((s) => /\(\w+\.number\)\}/.test(s.text)).map((s) => s.path);
	assert.deepEqual(hits, []);
});
