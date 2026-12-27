import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { WatchAiReviewResponse } from '../../client/anvil/v1/ai_review_pb.ts';
import type { WatchGuideResponse } from '../../client/anvil/v1/guide_pb.ts';
import { guideMark, reviewMark } from './marks.ts';

const guide = (s: object) => guideMark(s as WatchGuideResponse).dot;
const review = (s: object) => reviewMark(s as WatchAiReviewResponse);

void test("the Guide tab's mark: running while it writes, over an older guide too; ready once written; else none", () => {
	assert.equal(guide({ state: { case: 'writing' } }), 'running');
	assert.equal(guide({ state: { case: 'writing' }, guide: {} }), 'running');
	assert.equal(guide({ state: {}, guide: {} }), 'ready');
	assert.equal(guide({ state: { case: 'failed' } }), undefined);
	assert.equal(guideMark(undefined).dot, undefined);
});

void test("the Review tab's mark: running while it runs, then its findings' count; none before a first review", () => {
	const result = { important: 1, nit: 2, preExisting: 3 };
	assert.deepEqual(review({ state: { case: 'running' }, result }), { dot: 'running' });
	assert.deepEqual(review({ state: {}, result }), { count: 6 });
	assert.deepEqual(review({ state: {} }), {});
	assert.deepEqual(reviewMark(undefined), {});
});
