import type { PullRequestData } from './types.ts';

/** A pull request's identity across repositories: its url. Without one, its repository and number: numbers restart at 1
 * in each repository, and two local repositories may share a name. */
export function prKey(pr: Pick<PullRequestData, 'url' | 'repo' | 'number'>): string {
	return pr.url || `${pr.repo}#${pr.number}`;
}

/** A pull request's briefing in one line: its summary, or where it stands. */
export function briefingText({ briefing: b }: Pick<PullRequestData, 'briefing'>): string {
	if (!b) return 'No briefing';
	if (b.status === 'generating') return 'Briefing…';
	if (b.status === 'queued') return 'Waiting to be briefed';
	if (b.status === 'failed') return 'Briefing failed';
	if (b.summary) return (b.stale ? '⟳ ' : '') + b.summary;
	return 'No briefing';
}
