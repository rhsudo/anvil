// The words, tones and times of a pull request's timeline, for both layouts.
import type { Tone } from '@anvil/design-system';

const relative = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' });
export function ago(at: string): string {
	const seconds = (Date.parse(at) - Date.now()) / 1000;
	const steps: [Intl.RelativeTimeFormatUnit, number][] = [
		['year', 31536000],
		['month', 2592000],
		['week', 604800],
		['day', 86400],
		['hour', 3600],
		['minute', 60]
	];
	for (const [unit, size] of steps) if (Math.abs(seconds) >= size) return relative.format(Math.round(seconds / size), unit);
	return 'just now';
}
export const day = (at: string) => new Date(at).toLocaleDateString(undefined, { weekday: 'long', month: 'long', day: 'numeric', year: 'numeric' });
export const full = (at: string) => new Date(at).toLocaleString();
export const short = (sha: string) => sha.slice(0, 7);

/** A PR's states' tones for its Stats. */
export const statTones: Record<string, Tone> = { open: 'open', 'in review': 'review', 'changes requested': 'warn', approved: 'info', merged: 'merged', closed: 'muted' };
export const verdicts: Record<string, { label: string; tone: 'success' | 'danger' | 'muted' }> = {
	APPROVED: { label: 'Approved', tone: 'success' },
	CHANGES_REQUESTED: { label: 'Changes requested', tone: 'danger' },
	COMMENTED: { label: 'Reviewed', tone: 'muted' },
	DISMISSED: { label: 'Dismissed', tone: 'muted' }
};
export const eventWords: Record<string, string> = {
	'force-push': 'force-pushed',
	'review-requested': 'requested a review from',
	merged: 'merged this pull request',
	closed: 'closed this pull request',
	reopened: 'reopened this pull request'
};
