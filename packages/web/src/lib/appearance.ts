// How a diff looks, as saved in the browser: one choice for the desktop and one for the phone, so neither changes the other.
export type Layout = 'unified' | 'split';

/** The quiet changes a diff hides (the server classifies them). Formatting covers whitespace. */
export interface Quiet {
	whitespace: boolean;
	formatting: boolean;
	comments: boolean;
	imports: boolean;
	/** Imports that only changed order, in the languages where it never matters. */
	sortedImports: boolean;
}
/** Each quiet choice's words, in the order they show. */
export const QUIET_KINDS: { key: keyof Quiet; label: string }[] = [
	{ key: 'whitespace', label: 'Hide whitespace-only changes' },
	{ key: 'formatting', label: 'Hide formatting-only changes' },
	{ key: 'comments', label: 'Hide comment-only changes' },
	{ key: 'imports', label: 'Hide import-only changes' },
	{ key: 'sortedImports', label: 'Hide reordered imports (Rust, Java, C#, Go)' }
];
export interface Appearance {
	layout: Layout;
	wrap: boolean;
	quiet: Quiet;
}

/** The donor's defaults: whitespace and formatting hidden; comments and imports shown, a reviewer may need them. */
export const QUIET_DEFAULT: Quiet = { whitespace: true, formatting: true, comments: false, imports: false, sortedImports: false };

/** How much is hidden, in one choice; each level hides what the one before it does. Ported from the donor's
 * `lib/noise-levels.ts` (65c3b9cb), without its Max: reordered imports are in More, as they are off by default here. */
export const LEVELS = [
	{ id: 'none', label: 'None', says: 'Every kind of change shows.', quiet: { whitespace: false, formatting: false, comments: false, imports: false, sortedImports: false } },
	{ id: 'light', label: 'Light', says: 'Hides changes to spaces and line breaks.', quiet: { whitespace: true, formatting: false, comments: false, imports: false, sortedImports: false } },
	{ id: 'standard', label: 'Standard', says: 'Also hides what a formatter writes, such as quotes and trailing commas.', quiet: QUIET_DEFAULT },
	{ id: 'more', label: 'More', says: 'Also hides comments, added imports and reordered imports.', quiet: { whitespace: true, formatting: true, comments: true, imports: true, sortedImports: true } }
] as const satisfies { id: string; label: string; says: string; quiet: Quiet }[];
const CUSTOM = { id: 'custom', label: 'Custom', says: 'Your own choice of switches.' } as const;

/** The level the switches equal, or Custom. Read from them each time, never saved: a saved choice keeps its values. */
export const levelOf = (quiet: Quiet) =>
	LEVELS.find((l) => QUIET_KINDS.every(({ key }) => hides(l.quiet, key) === hides(quiet, key))) ?? CUSTOM;
/** Whether a kind is hidden: formatting covers whitespace. */
export const hides = (quiet: Quiet, key: keyof Quiet) => quiet[key] || (key === 'whitespace' && quiet.formatting);

export const KEYS = { desktop: 'anvil-diff-appearance', phone: 'anvil-diff-appearance-phone' };

/** What was saved, or the defaults: unified, and wrapping only on the phone, which has no room for two columns either. */
export function readAppearance(text: string | null, on: keyof typeof KEYS): Appearance {
	const phone = on === 'phone';
	const quiet = { ...QUIET_DEFAULT };
	try {
		const saved = JSON.parse(text ?? '{}') as { layout?: unknown; wrap?: unknown; quiet?: Partial<Quiet> };
		for (const k of Object.keys(quiet) as (keyof Quiet)[]) if (typeof saved.quiet?.[k] === 'boolean') quiet[k] = saved.quiet[k];
		return { layout: saved.layout === 'split' && !phone ? 'split' : 'unified', wrap: typeof saved.wrap === 'boolean' ? saved.wrap : phone, quiet };
	} catch {
		return { layout: 'unified', wrap: phone, quiet };
	}
}
