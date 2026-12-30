import { resolve } from '$app/paths';
import { prPage } from '#lib/goal-page/state.svelte.ts';
import { assistant } from '#lib/mode.svelte.ts';
import { localPr, prLabel } from '#lib/prLinks.ts';
import { CauseKind, type BugCause } from '../../client/anvil/v1/issue_pb.ts';

/** What caused a bug as its page says it: the goal or bug its pull request is of, else the pull request or the commit, else why none is. */
export function causeLine(c: BugCause): { title: string; sub: string; href?: string } {
	if (c.kind === CauseKind.NONE) return { title: c.reason, sub: 'No merged change' };
	if (c.kind === CauseKind.COMMIT) return { title: `Commit ${c.sha.slice(0, 10)}`, sub: 'Straight to the default branch', href: c.commitUrl || undefined };
	const pr = `${localPr(c.prUrl) ? 'Local PR' : 'PR'} ${prLabel(c.prUrl)}`;
	if (c.goalId && assistant()) return { title: c.title, sub: `Goal · ${pr}`, href: `${resolve('/local/goal')}?id=${encodeURIComponent(c.goalId)}` };
	if (c.issueId) return { title: c.title, sub: `Bug · ${pr}`, href: `${resolve('/local/issue')}?id=${encodeURIComponent(c.issueId)}` };
	return { title: pr, sub: 'Pull request', href: prPage(c.prUrl) };
}
