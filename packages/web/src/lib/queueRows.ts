// The queue's rows in the design system's shape. Every word is the server's; this only renames and picks tones.
import type { PullRequestData } from '@anvil/design-system';
import { tone } from './overviewRows.ts';

/** What is read of a server `QueueRow` (structural: the generated client does not load under `node --test`). */
export interface ServerQueueRow {
	member?: {
		url: string;
		title: string;
		number: number;
		repo: string;
		author: string;
		role: string;
		state: string;
		merged: boolean;
		isDraft: boolean;
		labels: string[];
		additions: number;
		deletions: number;
	};
	reviewStatus?: { label: string; tone: string; details: string };
	checks?: { passed: number; failed: number; running: number; total: number };
	conflict: string;
	backLine: string;
	unread: string;
	age: string;
	briefing?: { status: string; summary: string; systems: string[]; priorities: string[]; error: string; model: string; stale: boolean };
}

const STATUSES = ['queued', 'generating', 'ready', 'failed'] as const;
type Status = (typeof STATUSES)[number];
const isStatus = (s: string): s is Status => (STATUSES as readonly string[]).includes(s);

/** A server row for `QueueTable`, with the star as the user last set it; `source` keeps the server row for its actions. */
export function queueRow<T extends ServerQueueRow>(r: T, starred: boolean, href: string): PullRequestData & { source: T } {
	const m = r.member ?? { url: '', title: '', number: 0, repo: '', author: '', role: '', state: 'open', merged: false, isDraft: false, labels: [], additions: 0, deletions: 0 };
	const b = r.briefing;
	return {
		href,
		url: m.url,
		number: m.number,
		title: m.title,
		repo: m.repo,
		author: m.author,
		role: m.role,
		state: m.merged ? 'merged' : m.isDraft ? 'draft' : m.state === 'closed' ? 'closed' : 'open',
		draft: m.isDraft,
		labels: m.labels,
		conflict: r.conflict === 'conflicts',
		add: m.additions,
		del: m.deletions,
		age: r.age,
		unread: r.unread || undefined,
		starred,
		backLine: r.backLine || undefined,
		review: r.reviewStatus
			? { label: r.reviewStatus.label, tone: tone(r.reviewStatus.tone), details: r.reviewStatus.details ? [r.reviewStatus.details] : undefined }
			: { label: '', tone: 'muted' },
		checks: r.checks?.total ? { passed: r.checks.passed, total: r.checks.total, failed: r.checks.failed, running: r.checks.running > 0 } : undefined,
		briefing: b
			? {
					status: isStatus(b.status) ? b.status : 'none',
					summary: b.summary || undefined,
					error: b.error || undefined,
					stale: b.stale,
					systems: b.systems,
					priorities: b.priorities,
					model: b.model || undefined
				}
			: undefined,
		source: r
	};
}
