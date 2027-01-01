// What Local says of a repository, and where its rows lead, for both layouts.
import { resolve } from '$app/paths';
import type { LocalRepo, Worktree } from '../../client/anvil/v1/local_pb.ts';

/** Every branch and worktree of a repository, the folded ones last. */
export const trees = (r: LocalRepo) => [...r.worktrees, ...r.more];
export const branches = (r: LocalRepo) => [...new Set(trees(r).map((w) => w.branch).filter(Boolean))];
export const pullPage = (path: string, n: number) => `${resolve('/local/pr')}?${new URLSearchParams({ path, n: String(n) })}`;
export const review = (w: Worktree) => `${resolve('/local/review')}?${new URLSearchParams({ path: w.path })}`;

function age(ms: bigint) {
	if (!ms) return '';
	const min = Math.round((Date.now() - Number(ms)) / 60000);
	if (min < 60) return `${Math.max(min, 1)} min ago`;
	if (min < 60 * 24) return `${Math.round(min / 60)} h ago`;
	return `${Math.round(min / (60 * 24))} d ago`;
}
/** A worktree's state and when it was last touched: "3 unpushed · 2 uncommitted · 5 min ago". */
export const about = (w: Worktree) => [w.summary, age(w.activityMs)].filter(Boolean).join(' · ');

export const counted = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;
/** Its uncommitted work, over all its worktrees; one that couldn't be read is said, not counted as clean. */
export function uncommitted(r: LocalRepo) {
	const dirty = trees(r).filter((w) => w.uncommitted);
	const unread = trees(r).filter((w) => w.error).length;
	const files = dirty.reduce((n, w) => n + w.uncommitted, 0);
	const said = files ? `${files} uncommitted in ${dirty.length === 1 ? dirty[0].branch || dirty[0].label : `${dirty.length} branches`}` : unread ? '' : 'Nothing uncommitted';
	return [said, unread && `${unread} couldn't be read`].filter(Boolean).join(' · ');
}

/** What "Keep pull requests in Anvil" does, under its switch. */
export const keepHelp = (r: LocalRepo) =>
	`On: new pull requests stay in Anvil, and ${r.defaultBranch.replace(/^[^/]+\//, '') || 'main'} reaches Forgejo only when you press Push or have Always sync on.`;
