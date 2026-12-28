import assert from 'node:assert/strict';
import { test } from 'node:test';
import { waitOf, type Asks, type Wait } from './wait.ts';

const says = 'Building group 1 of 2.';
const card = { title: 'Facts: Faster reviews' };
const step = { stepId: '1.2', text: 'Look at it' };
const thread = { id: 't1', subject: 'Which diffs?' };
const next = { n: 2, of: 3, title: 'Progress', verb: 'Resume' };
const merge = { line: 'Your turn: merge #7', prUrl: 'local:/r#7', sessionId: 's1' };
const talk = { line: 'Your turn: talk it through with the session.', prUrl: '', sessionId: 's1' };
const stall = { words: 'no reply from the model since 10:04', sessionId: 's2' };
const over = { done: false, continues: true, reason: 'Not needed.' };

/** Each thing a goal can wait for, alone, in the order it is asked. */
const EACH: [Partial<Asks>, Wait][] = [
	[{ card }, { kind: 'card', head: 'Waits on you', words: 'Facts: Faster reviews', act: 'Read it' }],
	[{ step }, { kind: 'step', head: 'Waits on you', words: 'Check step 1.2: Look at it', act: 'Check it' }],
	[{ thread }, { kind: 'thread', head: 'Waits on you', words: 'Which diffs?', act: 'Answer it', to: 't1' }],
	[{ next }, { kind: 'start', head: 'Next · group 2 of 3', words: 'Progress', act: 'Resume goal' }],
	[{ turn: merge }, { kind: 'merge', head: 'Waits on you', words: 'Your turn: merge #7', act: 'Open the pull request', to: 'local:/r#7' }],
	[{ stall }, { kind: 'session', head: 'Stalled', words: 'no reply from the model since 10:04', act: 'Open its session', to: 's2' }],
	[{ turn: talk }, { kind: 'session', head: 'Waits on you', words: 'Your turn: talk it through with the session.', act: 'Open its session', to: 's1' }],
	[{ over }, { kind: 'end', head: 'Ended here', words: 'Not needed.', act: 'Continue as new goal' }],
	[{ turn: { line: 'Your turn: merge its branch.', prUrl: '', sessionId: '' } }, { kind: 'turn', head: 'Waits on you', words: 'Your turn: merge its branch.' }],
	[{}, { kind: 'doing', head: 'Nothing waits on you', words: says }]
];

for (const [asks, wait] of EACH) {
	void test(`a goal that waits for: ${wait.act ?? wait.words} (${wait.kind})`, () => assert.deepEqual(waitOf({ says, ...asks }), wait));
}

void test('when several things wait, the first of them is asked', () => {
	EACH.forEach(([, wait], i) => {
		// It and everything after it; of two that are both a `turn`, the first.
		const rest = EACH.slice(i).reduceRight<Partial<Asks>>((all, [asks]) => ({ ...all, ...asks }), {});
		assert.deepEqual(waitOf({ says, ...rest }), wait);
	});
});

void test('an end says why, or that every group is in; only a goal that ran is continued', () => {
	assert.equal(waitOf({ says, over: { done: true, continues: true, reason: '' } }).words, 'Every group is in.');
	const cancelled = waitOf({ says: 'The setup was cancelled.', over: { done: false, continues: false, reason: '' } });
	assert.deepEqual([cancelled.words, cancelled.act], ['The setup was cancelled.', undefined]);
});
