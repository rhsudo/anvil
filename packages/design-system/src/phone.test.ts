// Checks over the mobile domain (src/mobile/). Run with the package's tests: `npm test`.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import * as phone from './mobile/classes.ts';

const read = (path: string) => readFileSync(join(import.meta.dirname, path), 'utf8');

void test('every phone control is exported and has a story', () => {
	const controls = readdirSync(join(import.meta.dirname, 'mobile')).filter((file) => file.endsWith('.svelte')).map((file) => file.replace('.svelte', ''));
	assert.ok(controls.includes('PhoneRow'), 'the scan sees the controls');
	const barrel = read('index.ts');
	const stories = read('stories/MobileStories.svelte');
	assert.deepEqual(controls.filter((name) => !barrel.includes(`export { default as ${name} } from './mobile/${name}.svelte';`)), [], 'not exported');
	// Its own section, and the control itself in it, not only its name.
	const section = (name: string) => stories.split('<StorySection ').find((part) => part.startsWith(`title="${name}"`)) ?? '';
	assert.deepEqual(controls.filter((name) => !new RegExp(`<${name}\\b`).test(section(name))), [], 'no story');
});

void test('what is tapped is at least 44 px, and a text field has 16 px text', () => {
	/** The smallest height a class string allows, in px: `h-11`, `size-11` and `min-h-[46px]` alike. */
	const height = (classes: string) => {
		const [, step, px] = /(?:^| )(?:min-h|h|size)-(?:(\d+)|\[(\d+)px\])(?= |$)/.exec(classes) ?? [];
		return px ? Number(px) : Number(step) * 4;
	};
	const { iconBtn, tab, section, row, btn, field, select, input, textarea, search, composerInput, composerSend } = phone;
	const tapped = { iconBtn, tab, section, row: row(), rowOne: row(true), btn: btn(), slim: btn('primary', true), field: field(), select: select(), input: input(), textarea, search, composerInput, composerSend };
	const low = Object.entries(tapped).filter(([, classes]) => !(height(classes) >= 44)).map(([name]) => name);
	assert.deepEqual(low, [], 'lower than 44 px');

	// The ones as wide as their label; the rest fill their row.
	const narrow = Object.entries({ iconBtn, tab, section, btn: btn(), slim: btn('primary', true), composerSend }).filter(([, classes]) => !/(^| )(min-w-11|size-11)( |$)/.test(classes)).map(([name]) => name);
	assert.deepEqual(narrow, [], 'can be narrower than 44 px');

	const typed = { select: select(), wide: select(true), input: input(), number: input('number'), textarea, searchInput: phone.searchInput, composerInput };
	const small = Object.entries(typed).filter(([, classes]) => !classes.includes('text-[16px]')).map(([name]) => name);
	assert.deepEqual(small, [], 'text smaller than 16 px');
});

void test('the section bar centres its current section when it comes, and stays put when only a count changes', () => {
	const text = read('mobile/PhoneSections.svelte');
	assert.match(text, /const shown = \$derived\(sections\.some\(\(entry\) => entry\.id === current\)\);/);
	const effect = /\$effect\(\(\) => \{([\s\S]*?)\n\t\}\);/.exec(text)?.[1] ?? '';
	assert.match(effect, /\bshown\b/, 'it runs again once the current section is there');
	assert.doesNotMatch(effect, /\bsections\b/, 'it does not run for a new count');
});

void test('the prototype names no class string twice on one element', () => {
	const twice = ['app.js', 'pages.js'].flatMap((file) => [...read(`../mobile-prototype/${file}`).matchAll(/(\$\{ui\.\w+\}) \1/g)].map((m) => `${file}: ${m[1]}`));
	assert.deepEqual(twice, []);
});
