// Shared utility-class strings for form controls, so every screen's controls look alike.
export const label = 'text-[length:var(--type-control)] font-medium';
export const field =
	'rounded-md border border-input bg-background px-2.5 py-1.5 text-[length:var(--type-control)] focus-visible:outline-2 focus-visible:outline-ring';
export const primary =
	'rounded-md bg-primary px-3 py-1.5 text-[length:var(--type-control)] font-medium text-primary-foreground hover:bg-primary/90 disabled:opacity-50';
export const secondary =
	'rounded-md border bg-secondary px-3 py-1.5 text-[length:var(--type-control)] text-secondary-foreground hover:bg-accent disabled:opacity-50';
export const ghost =
	'rounded-md px-2 py-1 text-[length:var(--type-control)] text-muted-foreground hover:bg-accent hover:text-accent-foreground';

/** Text colour per status tone (review status, Overview reasons). */
export const tones: Record<string, string> = {
	danger: 'text-destructive',
	warning: 'text-amber-600 dark:text-amber-400',
	success: 'text-emerald-700 dark:text-emerald-400',
	info: 'text-sky-700 dark:text-sky-400',
	muted: 'text-muted-foreground'
};
