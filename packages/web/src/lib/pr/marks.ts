// What the Guide and Review tabs show beside their names, from their state.
import type { WatchAiReviewResponse } from '../../client/anvil/v1/ai_review_pb.ts';
import type { WatchGuideResponse } from '../../client/anvil/v1/guide_pb.ts';

export type GuideMark = { dot?: 'ready' | 'running' };
export type ReviewMark = { dot?: 'running'; count?: number };

/** A dot while the guide writes, or once it is written. */
export const guideMark = (s?: WatchGuideResponse): GuideMark => ({ dot: s?.state.case === 'writing' ? 'running' : s?.guide ? 'ready' : undefined });

/** A dot while a review runs, then its findings' count. */
export const reviewMark = (s?: WatchAiReviewResponse): ReviewMark => {
	if (s?.state.case === 'running') return { dot: 'running' };
	return s?.result ? { count: s.result.important + s.result.nit + s.result.preExisting } : {};
};
