import { test } from 'node:test';
import assert from 'node:assert/strict';
import { tickedLabel } from './ticked.ts';

void test("a step's tick names who ticked it: the reader, or the point of contact with the command it ran", () => {
	assert.equal(tickedLabel({ tickedReason: '', tickedBy: '', tickedCommand: '' }), '');
	assert.equal(tickedLabel({ tickedReason: 'BSD wc', tickedBy: '', tickedCommand: '' }), 'Ticked by you: BSD wc');
	assert.equal(
		tickedLabel({ tickedReason: 'Case.', tickedBy: 's1', tickedCommand: 'test -f A.txt' }),
		'Ticked by the point of contact (session s1) after it ran `test -f A.txt`: Case.'
	);
});
