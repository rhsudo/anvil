import assert from 'node:assert/strict';
import { test } from 'node:test';
import { modelRuns } from './modelRuns.ts';

const call = (kind: string, label: string, more = {}) => ({ kind, label, chatId: '', repo: '', ...more });
const pr = (index: number) => ({ pr: { owner: 'team', repo: 'app', index } });

void test('a guide and its pictures are one run, as are the briefings; other work is a run each', () => {
	const runs = modelRuns(
		[call('guide', 'Picture 1 of 2 · team/app#1', pr(1)), call('guide', 'Guide · team/app#2', pr(2)), call('review', 'Review · team/app#1', pr(1)), call('briefing', 'Briefing')],
		[call('guide', 'Picture 2 of 2 · team/app#1', pr(1)), call('briefing', 'Briefing'), call('overview', 'Briefing'), call('chat', 'Chat · a', { chatId: 'a' }), call('chat', 'Chat · b', { chatId: 'b' })]
	);
	assert.deepEqual(
		runs.map((r) => [r.call.label, r.waiting]),
		[
			['Picture 1 of 2 · team/app#1', false],
			['Guide · team/app#2', false],
			['Review · team/app#1', false],
			['Briefing', false],
			['Briefing', true],
			['Chat · a', true],
			['Chat · b', true]
		]
	);
	assert.equal(new Set(runs.map((r) => r.key)).size, runs.length);
	const local = (mode: string) => ({ pr: { owner: '', repo: '', index: 0, local: { path: '/work/app', mode, base: 'main' } } });
	assert.equal(modelRuns([call('review', 'Review · app', local('all')), call('review', 'Review · app', local('staged'))], []).length, 2, 'two local reviews of one folder');
});
