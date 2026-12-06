import type { PullRequestData } from './types.ts';

/** A pull request's identity across repositories: numbers restart at 1 in each repository. */
export function prKey(pr: Pick<PullRequestData, 'repo' | 'number'>): string {
	return `${pr.repo}#${pr.number}`;
}
