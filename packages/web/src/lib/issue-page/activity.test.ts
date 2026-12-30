import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ICONS, groupsOf, isComment, timelineOf, type Entry } from './activity.ts';

const event = (action: string, atMs: number, to: unknown, from: unknown = null) => ({ action, atMs: BigInt(atMs), actor: 'reader', actorRef: '', fromJson: JSON.stringify(from), toJson: JSON.stringify(to), bodyHtml: '' });
const issue = {
	stages: [{ stage: 'proposal', n: 1, createdMs: 5n, json: '{"decision":"approved","feedback":"Good."}', html: '', markdown: 'M' }],
	events: [event('state', 30, { state: 'parked', reason: 'Later.' }, { state: 'open' }), event('proposed', 5, { proposal: 1 }), event('comment', 20, { body: 'Hi' })]
} as unknown as Parameters<typeof timelineOf>[0];

void test('the timeline joins a proposal with its decision, and tells comments from changes, oldest first', () => {
	const all = timelineOf(issue);
	assert.deepEqual(all.map((e) => [e.kind, e.at, isComment(e)]), [['proposal', 5, false], ['event', 20, true], ['event', 30, false]]);
	assert.deepEqual(all[0].kind === 'proposal' && [all[0].by, all[0].decision, all[0].feedback], ['You', 'approved', 'Good.']);
	assert.deepEqual(all[2].kind === 'event' && [all[2].text, all[2].body], ['open → parked', 'Reason: Later.']);
});

void test('entries go under the state they happened in, one before the first state under the first, in either order', () => {
	const all = timelineOf(issue);
	const stretches = [{ state: 'open', startedMs: 10n, endedMs: 30n }, { state: 'parked', startedMs: 30n, endedMs: 0n }];
	const at = (byState: boolean, newest: boolean) => groupsOf(all, stretches, byState, newest).map((g) => [g.state, g.entries.map((e: Entry) => e.at)]);
	assert.deepEqual(at(true, false), [['open', [5, 20]], ['parked', [30]]]);
	assert.deepEqual(at(true, true), [['parked', [30]], ['open', [20, 5]]]);
	assert.deepEqual(at(false, true), [['', [30, 20, 5]]]);
});

void test('a cause names its pull request, its commit or its reason', () => {
	const said = (to: unknown) => {
		const [e] = timelineOf({ stages: [], events: [event('cause', 1, to)] } as unknown as Parameters<typeof timelineOf>[0]);
		return e.kind === 'event' && [e.text, e.body];
	};
	assert.deepEqual(said({ kind: 'pr', text: 'local:/work/anvil#12' }), ['named its cause: PR #12', 'local:/work/anvil#12']);
	assert.deepEqual(said({ kind: 'pr', text: 'https://forge.test/o/r/pulls/7' }), ['named its cause: PR #7', 'https://forge.test/o/r/pulls/7']);
	assert.deepEqual(said({ kind: 'commit', text: '0123456789abcdef' }), ['named its cause: commit 0123456789', '']);
	assert.deepEqual(said({ kind: 'none', text: 'flaky' }), ['named its cause: no merged change', 'Reason: flaky']);
	assert.ok(ICONS.cause);
});
