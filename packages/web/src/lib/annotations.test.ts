// The feedback format ported from Plannotator's exportAnnotations (packages/web/src/lib/annotations.ts).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { exportAnnotations, type Annotation } from './annotations.ts';

const a = (type: Annotation['type'], originalText: string, text: string, offset: number): Annotation => ({ id: `${offset}`, type, originalText, text, offset });

void test('nothing to send', () => {
	assert.equal(exportAnnotations([]), 'No changes detected.');
	assert.equal(exportAnnotations([a('GLOBAL_COMMENT', '', '  ', 0)]), 'No changes detected.');
});

void test("Plannotator's entries: overall comment first, then comments in document order", () => {
	const out = exportAnnotations([a('COMMENT', 'Changes tab', 'Only this tab.', 40), a('COMMENT', 'slow', '', 3), a('GLOBAL_COMMENT', '', 'Mention big diffs.', 0)]);
	assert.equal(
		out,
		'# Issue Feedback\n\n' +
			"I've reviewed this issue and have 3 pieces of feedback:\n\n" +
			'## 1. General feedback about the issue\n> Mention big diffs.\n\n' +
			'## 2. Feedback on: "slow"\n\n' +
			'## 3. Feedback on: "Changes tab"\n> Only this tab.\n\n' +
			'---\n'
	);
	assert.match(exportAnnotations([a('COMMENT', 'x', 'y', 0)]), /have 1 piece of feedback:/);
});
