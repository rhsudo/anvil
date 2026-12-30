// What the Overview says of a recent issue or event, and where its rows lead, for both layouts.
import { resolve } from '$app/paths';
import { mainCiTile } from '#lib/overview.ts';
import type { DashboardActivity, DashboardMergedWork, WatchStatsResponse } from '../../client/anvil/v1/overview_pb.ts';
import { DashboardSubject } from '../../client/anvil/v1/overview_pb.ts';

export const day = (ms: number | bigint) => new Date(Number(ms)).toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
export const month = (ms: number) => new Date(ms).toLocaleDateString(undefined, { month: 'short' });
export const dayOfYear = (ms: number | bigint) => new Date(Number(ms)).toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' });
/** 0 is Sunday. */
export const weekday = (ms: number) => new Date(ms).getDay();
export const issueHref = (id: string) => `${resolve('/local/issue')}?${new URLSearchParams({ id })}`;
export const goalHref = (id: string) => `${resolve('/local/goal')}?${new URLSearchParams({ id })}`;
export const subjectHref = (a: Pick<DashboardActivity, 'subject' | 'subjectId'>) => (a.subject === DashboardSubject.ISSUE ? issueHref : goalHref)(a.subjectId);
export const subjectKind = (a: DashboardActivity) => (a.subject === DashboardSubject.ISSUE ? 'issue' : a.subject === DashboardSubject.PR ? 'PR of' : 'goal');
/** What a line of merged work is, and whether a bug was traced to it. */
export const workWords = (w: DashboardMergedWork) => [w.subject === DashboardSubject.ISSUE ? 'Bug' : 'Goal', ...(w.neededFix ? ['needed a fix'] : [])].join(' · ');
export const who = (w: string) => (w === 'reader' ? 'You' : w.length > 12 ? `session ${w.slice(0, 8)}` : w);

/** The eight counts, each with the page that lists its items. */
export function counts(d: WatchStatsResponse | undefined) {
	const t = d?.tiles;
	const ci = mainCiTile(t?.mainCi ?? [], (path) => d?.repositories.find((r) => r.path === path)?.name ?? path);
	return [
		{ label: 'Open', value: t?.open ?? 0, href: resolve('/issues') },
		{ label: 'In progress', value: t?.inProgress ?? 0, href: resolve('/issues') },
		{ label: 'Queued', value: t?.queued ?? 0, detail: 'Ready and in the queue', href: resolve('/work') },
		{ label: 'Parked', value: t?.parked ?? 0, href: resolve('/issues') },
		{ label: 'Needs you', value: t?.needsYou ?? 0, href: resolve('/inbox') },
		{ label: 'PRs open', value: t?.prsOpen ?? 0, detail: `${t?.prsReview ?? 0} wait on your review`, href: resolve('/queue') },
		{ label: 'Sessions running', value: t?.sessionsRunning ?? 0, detail: t?.sessionLimit ? `of ${t.sessionLimit}` : 'running now', href: '#sessions-running' },
		{ label: "Main's CI", value: ci.value, detail: ci.detail, href: resolve('/inbox') }
	];
}
