// Ported from the donor's tests/svg-illustration.test.ts ("model markup is serialized inertly into a sandbox
// document") and tests/diagram-exploration.test.ts (the diagramFocus half of "exploration preserves identities…").
// The normalization cases are in crates/core/tests/illustration.rs, where normalization lives.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import type { Illustration } from '../../client/anvil/v1/guide_pb.ts';
import { scriptNonce } from '../diagrams/frame.ts';
import { buildSvgIllustrationDocument } from './document.ts';
import { diagramFocus } from './exploration.ts';
import type { Exploration } from '../../client/anvil/v1/guide_pb.ts';

// The frozen fixture imports a donor type by a path that exists only there: loaded by URL, so type checking skips it.
const fixture = new URL('../../../../../tests/fixtures/diagram-exploration.ts', import.meta.url).href;
const { EXPLORATION_FIXTURE } = (await import(fixture)) as { EXPLORATION_FIXTURE: { exploration: Exploration } };

const generated = JSON.parse(readFileSync(new URL('../../../../../tests/fixtures/illustration-generated.json', import.meta.url), 'utf8')) as {
	id: string;
	slide: { svgIllustration: Illustration };
}[];
const sample = generated.find((e) => e.id === 'queue')!.slide.svgIllustration;

void test('model markup is serialized inertly into a sandbox document', () => {
	const hostile = structuredClone(sample);
	hostile.title = '</script><script>alert(1)</script>';
	const html = buildSvgIllustrationDocument(hostile, 'test-token', 'test-nonce');
	assert.ok(!html.includes(hostile.title));
	assert.match(html, /connect-src 'none'/);
	assert.match(html, /script-src 'nonce-test-nonce'/);
	assert.match(html, /<script nonce="test-nonce">/);
	assert.throws(() => buildSvgIllustrationDocument(sample, 'bad"token', 'n'));
	assert.throws(() => buildSvgIllustrationDocument(sample, 't', 'bad"nonce'));
});

void test("a frame's scripts take the app's nonce, and in a browser a new one each", () => {
	const g = globalThis as { document?: unknown };
	const page = (nonce: string) => (g.document = { querySelector: () => ({ nonce }) });
	try {
		page('1234567890');
		assert.equal(scriptNonce(), '1234567890');
		page('__TAURI_SCRIPT_NONCE__');
		const first = scriptNonce();
		assert.match(first, /^[0-9a-f-]{36}$/);
		assert.notEqual(scriptNonce(), first);
	} finally {
		delete g.document;
	}
});

void test('focus follows only the selection and its direct relationships', () => {
	const diagram = structuredClone(EXPLORATION_FIXTURE.exploration);
	assert.deepEqual(diagramFocus(diagram, 'review'), ['review', 'review-read', 'cache']);
	assert.deepEqual(diagramFocus(diagram, 'preload-read'), ['preload-read', 'preload', 'cache']);
	assert.deepEqual(diagramFocus(diagram, 'missing'), []);
	assert.deepEqual(diagramFocus(diagram, null), []);
});
