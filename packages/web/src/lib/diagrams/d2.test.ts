// Ported from the donor's tests/d2.test.ts: "diagram resources stay local", "saved diagrams with literal SQL
// placeholders render…", and the compile-and-render case on the frozen d2-stable fixture (its other fixture,
// d2-generated.json, was dropped at G0). Left out, slide-only: changed label ranges, native step layouts, stable
// layouts, prompt recipes, malformed slide specs, namespaced SVG ids, guided steps, and the planner prompt cases.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { D2 } from '@d2lang/d2';
import { prepareD2Source } from './d2-source.ts';
import { compileD2Source } from './d2-compile.ts';
import { resolveD2Icons } from './d2-icons.ts';
import { STABLE_D2_SOURCE } from '../../../../../tests/fixtures/d2-stable.ts';

void test('diagram resources stay local', () => {
	assert.match(prepareD2Source('data: Payload\nfile: Source', false), /Payload/);
	for (const source of ['a.icon: https://example.com/x.svg', 'a.icon: data:image/svg+xml,bad', '...@remote', 'a.icon: file:///secret']) {
		assert.throws(() => prepareD2Source(source, false), /external resources/);
	}
	assert.throws(() => prepareD2Source('a: { icon: anvil:unknown }', false), /Unknown diagram icon/);
	assert.throws(() => prepareD2Source('a: { icon: anvil:constructor }', false), /Unknown diagram icon/);
	assert.match(resolveD2Icons('api.icon: anvil:server', false), /api\.icon\.near: center-left; api\.label\.near/);
});

void test('saved diagrams with literal SQL placeholders render without changing labels or D2 variables', async () => {
	const d2 = new D2();
	try {
		const source = [
			'vars: { name: expected }',
			'query: "WHERE id = $1 AND owner = $2"',
			'unicode: "Résumé 😀 costs $10"',
			"single: 'Literal $name and ${not_a_variable}'",
			'block: |md\nKeep $1 and ${code} literal\n|',
			'variable: "${name}"',
			'steps: { after: { query.label: "WHERE id = $1 (selected)" } }'
		].join('\n');
		for (const dark of [false, true]) {
			const compiled = await compileD2Source(d2, source, dark);
			const labels = compiled.diagram.shapes.map((shape) => ('label' in shape ? shape.label : ''));
			assert.ok(labels.includes('WHERE id = $1 AND owner = $2'));
			assert.ok(labels.includes('Résumé 😀 costs $10'));
			assert.ok(labels.includes('Literal $name and ${not_a_variable}'));
			assert.ok(labels.includes('Keep $1 and ${code} literal'));
			assert.ok(labels.includes('expected'));
			const after = compiled.diagram.steps?.[0];
			assert.ok(after);
			assert.ok(after.shapes.some((shape) => 'label' in shape && shape.label === 'WHERE id = $1 (selected)'));
			assert.match(await d2.render(after, { ...compiled.renderOptions, noXMLTag: true }), /WHERE id = \$1/);
		}
		const alreadyEscaped = await compileD2Source(d2, 'query: "WHERE id = \\$1"', false);
		assert.ok(alreadyEscaped.diagram.shapes.some((shape) => 'label' in shape && shape.label === 'WHERE id = $1'));
		await assert.rejects(compileD2Source(d2, 'query: "${missing}"', false));
		await assert.rejects(compileD2Source(d2, 'query: {', false));
	} finally {
		await d2.dispose();
	}
});

void test('a diagram with steps compiles with TALA and renders every board in both themes, with no remote references', async () => {
	const d2 = new D2();
	try {
		for (const dark of [false, true]) {
			const result = await d2.compile(prepareD2Source(STABLE_D2_SOURCE, dark), { layout: 'tala' });
			const boards = [result.diagram, ...(result.diagram.steps ?? []), ...(result.diagram.scenarios ?? [])];
			assert.equal(boards.length, 3);
			for (const board of boards) {
				assert.ok(board);
				const svg = await d2.render(board, { ...result.renderOptions, themeID: dark ? 201 : 0, pad: 24, noXMLTag: true });
				assert.match(svg, /viewBox="[-\d. ]+"/);
				for (const href of svg.matchAll(/(?:href|xlink:href)="([^"]+)"/g)) {
					assert.ok(href[1].startsWith('#') || href[1].startsWith('data:'), 'no remote image references');
				}
			}
		}
	} finally {
		await d2.dispose();
	}
});
