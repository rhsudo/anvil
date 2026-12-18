// Shared utility-class strings. Every component composes these, so a control looks the same in every screen and the
// host can reuse the same classes for one-off markup. Tailwind v4 only: no component <style> blocks.
import type { ButtonVariant, Tone } from './types.ts';

/** The visible focus halo on every control: two rings, offset from the surface. */
export const focusRing =
	'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-background';

/** The one motion curve; `prefers-reduced-motion` collapses it through --ds-motion. */
export const motion = 'transition-colors duration-[var(--ds-motion)] ease-[var(--ds-ease)]';

export const btnBase = `inline-flex h-8 flex-none items-center gap-1.5 rounded-[var(--ds-radius)] border px-3 font-sans text-[13px] font-medium leading-none ${motion} ${focusRing} disabled:pointer-events-none disabled:opacity-45 aria-pressed:border-transparent aria-pressed:bg-secondary aria-pressed:text-foreground`;

const buttonVariants: Record<ButtonVariant, string> = {
	default: 'border-input bg-transparent text-foreground hover:bg-accent',
	primary: 'border-primary bg-primary text-primary-foreground hover:border-primary/90 hover:bg-primary/90',
	secondary: 'border-transparent bg-secondary text-secondary-foreground hover:bg-accent',
	// Muted, but outlined: a text action reads as a button before it is hovered. Only an icon button (iconBtn) is bare.
	ghost: 'border-border bg-transparent text-muted-foreground hover:bg-muted hover:text-foreground',
	danger: 'border-[var(--ds-danger-border)] bg-transparent text-[var(--ds-danger)] hover:bg-[var(--ds-danger-bg)]'
};

export function btn(variant: ButtonVariant = 'default'): string {
	return `${btnBase} ${buttonVariants[variant]}`;
}

export const iconBtn = `inline-grid size-8 flex-none place-items-center rounded-[var(--ds-radius)] text-muted-foreground ${motion} ${focusRing} hover:bg-muted hover:text-foreground disabled:pointer-events-none disabled:opacity-45`;

export const link = `inline-flex h-7 flex-none items-center gap-1 rounded-[var(--ds-radius)] px-1.5 font-sans text-[13px] leading-none text-muted-foreground ${motion} ${focusRing} hover:bg-muted hover:text-foreground disabled:pointer-events-none disabled:opacity-45`;

/** A status label: a square tag filled with its status colour; its text is the page background, which contrasts with the
 * status colours in both themes (light colours on dark, dark ones on light). */
export const pillBase =
	'inline-flex h-6 flex-none items-center rounded-[var(--ds-radius)] border px-2 font-sans text-[12px] font-medium leading-none text-background';

const toneClasses: Record<Tone, string> = {
	open: 'border-[var(--ds-success)] bg-[var(--ds-success)]',
	ok: 'border-[var(--ds-success)] bg-[var(--ds-success)]',
	draft: 'border-[var(--ds-meta)] bg-[var(--ds-meta)]',
	muted: 'border-[var(--ds-meta)] bg-[var(--ds-meta)]',
	merged: 'border-[var(--ds-info)] bg-[var(--ds-info)]',
	info: 'border-[var(--ds-info)] bg-[var(--ds-info)]',
	closed: 'border-[var(--ds-danger)] bg-[var(--ds-danger)]',
	danger: 'border-[var(--ds-danger)] bg-[var(--ds-danger)]',
	warn: 'border-[var(--ds-warning)] bg-[var(--ds-warning)]',
	review: 'border-[var(--ds-review)] bg-[var(--ds-review)]'
};

export function pill(tone: Tone = 'muted'): string {
	return `${pillBase} ${toneClasses[tone]}`;
}

/** Tone name for a PR's state. */
export function stateTone(state: 'open' | 'draft' | 'merged' | 'closed'): Tone {
	return state === 'draft' ? 'draft' : state;
}

/** Text colour for a tone, for headings and inline status words. */
export function toneText(tone: Tone = 'muted'): string {
	const map: Record<Tone, string> = {
		open: 'text-[var(--ds-success)]',
		ok: 'text-[var(--ds-success)]',
		draft: 'text-muted-foreground',
		muted: 'text-muted-foreground',
		merged: 'text-[var(--ds-info)]',
		info: 'text-[var(--ds-info)]',
		closed: 'text-[var(--ds-danger)]',
		danger: 'text-[var(--ds-danger)]',
		warn: 'text-[var(--ds-warning)]',
		review: 'text-[var(--ds-review)]'
	};
	return map[tone];
}

export const tag =
	'inline-flex h-6 flex-none items-center gap-1 rounded-full border border-input px-2.5 font-sans text-[12px] leading-none text-foreground/85';

export const kbd =
	'inline-flex min-w-[18px] items-center justify-center rounded-[var(--ds-radius)] border border-border border-b-2 bg-card px-1 py-[3px] font-mono text-[10px] font-medium leading-none text-muted-foreground';

export const fieldLabel = 'font-sans text-[13px] font-medium leading-[1.3] text-foreground';
export const fieldHelp = 'm-0 font-sans text-[12px] leading-[1.45] text-muted-foreground';
export const fieldError = 'm-0 font-sans text-[12px] leading-[1.4] text-destructive';
/** A stacked field: label, control, help. */
export const fieldStack = 'grid gap-1.5';
/** A settings row: label and help on the left, the control on the right, a hairline between rows. */
export const fieldRow =
	'grid grid-cols-[minmax(0,1fr)_minmax(0,1.15fr)] items-start gap-x-8 border-b border-[var(--ds-line)] py-3.5 last:border-b-0';

// One control surface: 32px, inset on the darker canvas, an orange edge and a soft halo on focus, red when invalid.
const controlBase = `h-9 w-full min-w-0 rounded-[var(--ds-radius)] border border-input bg-background px-2.5 font-sans text-[14px] leading-none text-foreground placeholder:text-muted-foreground/70 ${motion} hover:border-muted-foreground/50 focus-visible:border-ring focus-visible:outline-none focus-visible:ring-[3px] focus-visible:ring-ring/20 aria-invalid:border-destructive aria-invalid:focus-visible:ring-destructive/20 disabled:cursor-not-allowed disabled:opacity-50`;
export const input = controlBase;
export const select = `${controlBase} flex cursor-pointer items-center gap-2 pr-2 text-left aria-expanded:border-ring`;
export const selectOption = `flex w-full cursor-pointer items-center gap-2 rounded-[var(--ds-radius)] px-2 py-[7px] font-sans text-[14px] leading-none text-foreground ${motion} data-active:bg-accent data-active:text-accent-foreground aria-selected:font-medium`;
export const textarea = `${controlBase.replace('h-9 ', '')} min-h-20 resize-y py-2 leading-[1.5]`;
export const searchWrap = 'relative flex flex-none items-center';
export const searchIcon = 'pointer-events-none absolute left-2 text-muted-foreground';
export const searchInput = `${controlBase.replace('h-9 ', 'h-8 ')} pl-8`;
/** A switch on a real checkbox: a 3px-radius track that fills with the primary when on. */
/** The one switch (every checkbox in the app): `ds-switch`, a utility in theme.css, so markdown's task lists share it. */
export const toggle = 'ds-switch';

export const seg = 'inline-flex flex-none items-center gap-px rounded-[var(--ds-radius)] bg-[var(--ds-line)] p-0.5';
export const segItem = `h-7 flex-none rounded-[var(--ds-radius)] px-2 font-sans text-[13px] leading-none text-muted-foreground ${motion} ${focusRing} hover:bg-muted hover:text-foreground aria-pressed:bg-card aria-pressed:font-medium aria-pressed:text-foreground aria-pressed:shadow-[0_0_0_1px_var(--border)] disabled:pointer-events-none disabled:opacity-45`;

/** A page's top bar: too narrow for its controls (a terminal docked beside it), it scrolls sideways, its scrollbar hidden. */
export const toolbar = 'flex h-[var(--ds-tool-h)] min-w-0 flex-none items-center gap-2 overflow-x-auto border-b border-border bg-[var(--ds-panel)] px-3 [scrollbar-width:none] [&>*]:shrink-0 [&>h1]:shrink';
export const toolbarTitle = 'min-w-0 truncate whitespace-nowrap font-sans text-[17px] font-semibold leading-none tracking-[-.01em]';
export const toolbarSub = 'whitespace-nowrap font-mono text-[12px] leading-none text-muted-foreground';
export const toolbarSpacer = 'min-w-2 flex-1';

export const paneTitle = 'flex h-[26px] flex-none items-center gap-1.5 border-b border-[var(--ds-line)] bg-background px-2.5 font-sans text-[12px] font-medium leading-none text-muted-foreground';
export const paneCount = 'text-[var(--ds-meta)]';

export const sidebar = 'flex min-h-0 flex-col bg-sidebar pt-1 pb-2';
/** The title bar's corner, as wide as the open sidebar: the traffic lights in the app, then the brand. */
export const corner = 'flex w-[var(--ds-sidebar-w)] flex-none items-center bg-sidebar';
export const brand = 'flex h-full flex-1 items-center justify-center gap-2 px-3';
export const nav = 'min-h-0 flex-1 overflow-y-auto px-2';
export const navCaption = 'px-2.5 pb-1.5 pt-5 font-sans text-[12px] font-medium leading-none text-muted-foreground';
export const navItem = `relative flex h-[34px] w-full items-center gap-2.5 rounded-lg px-2.5 text-left font-sans text-[14px] leading-none text-foreground/85 ${motion} ${focusRing} hover:bg-accent hover:text-foreground aria-[current=page]:bg-secondary aria-[current=page]:font-medium aria-[current=page]:text-foreground`;
export const navBadge = 'ml-auto min-w-[18px] px-1 text-right font-sans text-[12px] tabular-nums leading-none text-muted-foreground';
export const navBadgeHot = 'font-medium text-foreground';
export const sideFoot = 'mx-2 mt-1.5 grid gap-0.5 pt-1.5';

export const tabStrip = 'flex h-[var(--ds-bar-h)] min-w-0 flex-none items-center gap-1 border-b border-border bg-background pl-1.5 pr-2';
export const tab = `flex h-8 min-w-0 max-w-[240px] items-center gap-1 rounded-[var(--ds-radius)] pr-1.5 font-sans text-[13px] leading-none text-muted-foreground ${motion} hover:bg-accent hover:text-foreground`;
export const tabSelected = 'bg-secondary text-foreground';
export const tabButton = `flex h-full min-w-0 items-center gap-[7px] border-0 bg-transparent pl-2.5 text-inherit ${focusRing}`;
export const tabTitle = 'min-w-0 truncate';
export const tabNum = 'font-mono text-[var(--ds-meta)]';
export const tabClose = `grid size-4 flex-none place-items-center rounded-[var(--ds-radius)] text-[var(--ds-meta)] ${motion} ${focusRing} hover:bg-accent hover:text-foreground`;
export const tabNew = `grid size-8 flex-none place-items-center rounded-[var(--ds-radius)] text-muted-foreground ${motion} ${focusRing} hover:bg-accent hover:text-foreground`;
export const stripTools = 'ml-auto flex items-center gap-0.5 border-l border-border';
export const chipBtn = `flex h-full items-center gap-1.5 px-2.5 font-sans text-[12px] leading-none text-muted-foreground ${motion} ${focusRing} hover:bg-accent hover:text-foreground`;

export const statusBar = 'flex h-[var(--ds-status-h)] min-w-0 items-center gap-3.5 bg-sidebar px-3 font-sans text-[12px] leading-none text-muted-foreground';
export const statusItem = `flex h-full flex-none items-center gap-1.5 rounded-[var(--ds-radius)] px-1 ${motion} ${focusRing} hover:bg-muted hover:text-foreground`;
export const statusSep = 'h-3 w-px flex-none bg-border';
export const beacon = 'block size-[7px] flex-none rounded-full';
export const beaconTone = {
	ok: 'bg-[var(--ds-success)]',
	down: 'bg-[var(--ds-danger)]',
	busy: 'bg-[var(--ds-warning)]'
} as const;

export const gridWrap = 'min-h-0 overflow-auto';
export const grid = 'w-full border-separate border-spacing-0 text-[13px]';
export const gridHead =
	'sticky top-0 z-[2] h-[26px] select-none whitespace-nowrap border-b border-border bg-[var(--ds-panel)] px-2 text-left font-sans text-[12px] font-medium leading-none text-muted-foreground aria-[sort]:text-foreground';
export const sortBtn = `inline-flex items-center gap-0.5 rounded-[var(--ds-radius)] border-0 bg-transparent p-0 font-[inherit] text-inherit ${focusRing} hover:text-foreground`;
export const gridCell = 'h-[var(--ds-row-h)] border-b border-[var(--ds-line)] px-2.5 py-1 align-middle text-foreground/85';
export const groupRow = 'border-b border-[var(--ds-line)] bg-background px-2 font-sans text-[12px] font-medium leading-none text-muted-foreground';
export const rowActions = `flex justify-end gap-0.5 opacity-0 ${motion} group-hover:opacity-100 group-focus-within:opacity-100 group-aria-selected:opacity-100`;
export const starBtn = `border-0 bg-transparent p-0.5 text-[13px] leading-none text-[var(--ds-meta)] ${motion} ${focusRing} hover:text-[var(--ds-warning)] aria-pressed:text-[var(--ds-warning)]`;
export const emptyBox = 'grid place-items-center gap-1.5 px-6 py-10 text-center font-sans text-[13px] text-muted-foreground';
export const emptyTitle = 'm-0 font-sans text-[15px] font-semibold leading-[1.3] text-foreground';
export const emptyText = 'm-0 max-w-[44ch] leading-[1.5]';

export const banner = 'flex items-center gap-2 border-b border-border px-3 py-1.5 font-sans text-[12px]';
export const bannerTone = {
	warn: 'bg-[var(--ds-warning-bg)] text-[var(--ds-warning)]',
	danger: 'bg-[var(--ds-danger-bg)] text-[var(--ds-danger)]',
	info: 'bg-[var(--ds-info-bg)] text-[var(--ds-info)]',
	muted: 'bg-muted text-muted-foreground'
} as const;

export const progress = 'h-0.5 min-w-[60px] flex-1 overflow-hidden bg-[var(--ds-line)]';
export const progressFill = 'block h-full bg-primary transition-[width] duration-[var(--ds-motion-slow)] ease-[var(--ds-ease)]';

export const inspSection = 'border-b border-[var(--ds-line)] px-3 py-2.5';
/** An inspector section's mono caption, without its bottom margin: for a row that holds it beside a button. */
export const inspLabel = 'flex items-center gap-1.5 font-sans text-[12px] font-medium leading-none text-muted-foreground';
export const inspHeading = `mb-2 ${inspLabel}`;
export const kv = 'flex items-baseline gap-2 py-0.5 text-[12px]';
export const kvKey = 'min-w-[68px] text-muted-foreground';
export const kvValue = 'min-w-0 truncate text-foreground';
export const stackList = 'grid gap-0.5';
export const stackRow = 'flex items-center gap-1.5 text-[12px] text-foreground/85';

export const prHead = 'flex h-[var(--ds-tool-h)] min-w-0 flex-none items-center gap-2.5 border-b border-border bg-[var(--ds-panel)] px-3';
export const prTitle = 'm-0 min-w-0 truncate whitespace-nowrap font-sans text-[15px] font-semibold leading-none';
export const prMeta = 'flex flex-none items-center gap-2 whitespace-nowrap font-mono text-[12px] leading-none text-muted-foreground';

export const tabs = 'flex h-[30px] flex-none items-stretch gap-0 overflow-x-auto border-b border-border bg-background px-2 [scrollbar-width:none]';
export const tabItem = `flex h-full flex-none items-center gap-1 border-b-2 border-transparent px-2.5 font-sans text-[14px] leading-none text-muted-foreground ${motion} ${focusRing} hover:text-foreground aria-selected:border-foreground aria-selected:font-medium aria-selected:text-foreground aria-[current=page]:border-foreground aria-[current=page]:font-medium aria-[current=page]:text-foreground`;

export const sheet = 'm-auto w-[min(560px,calc(100vw-32px))] rounded-[var(--ds-radius)] border border-border bg-card p-0 text-foreground backdrop:bg-black/60';
export const sheetHead = 'flex items-center gap-2 border-b border-border px-3 py-2.5';
export const sheetTitle = 'm-0 font-sans text-[13px] font-medium leading-none text-foreground';
export const sheetBody = 'max-h-[min(60vh,520px)] overflow-y-auto p-3';
export const sheetFoot = 'flex items-center gap-2 border-t border-border bg-[var(--ds-panel)] px-3 py-2.5';

export const menu = 'fixed z-[60] min-w-[220px] rounded-[var(--ds-radius)] border border-border bg-popover p-1';
export const menuItem = `flex w-full items-center gap-2 rounded-[var(--ds-radius)] border-0 bg-transparent px-2 py-1.5 text-left font-sans text-[13px] leading-none text-foreground ${motion} ${focusRing} hover:bg-accent hover:text-accent-foreground disabled:pointer-events-none disabled:text-[var(--ds-meta)]`;
export const menuWhy = 'ml-auto max-w-[130px] text-right font-mono text-[10px] leading-none text-[var(--ds-meta)]';
export const menuCaption = 'px-2 pb-1 pt-1.5 font-sans text-[12px] font-medium leading-none text-[var(--ds-meta)]';

export const toast = `fixed bottom-[calc(var(--ds-status-h)+12px)] left-1/2 z-[80] flex -translate-x-1/2 items-center gap-2 rounded-[var(--ds-radius)] border border-border bg-popover px-3 py-2 font-sans text-[13px] leading-[1.3] text-foreground`;

export const prose =
	'max-w-[78ch] font-sans text-[16px] leading-[1.62] text-foreground/85 [&_h2]:mt-[1.6em] [&_h2]:mb-[.5em] [&_h2]:text-[1.25em] [&_h2]:font-semibold [&_h2]:leading-[1.25] [&_h2]:text-foreground [&_h3]:mt-[1.6em] [&_h3]:mb-[.5em] [&_h3]:text-[1.06em] [&_h3]:font-semibold [&_h3]:leading-[1.25] [&_h3]:text-foreground [&_ul]:my-[.6em] [&_ul]:pl-5 [&_ul]:list-disc [&_ol]:my-[.6em] [&_ol]:pl-5 [&_ol]:list-decimal [&_li]:my-[.28em] [&_p]:my-[.75em] [&_code]:rounded-[var(--ds-radius)] [&_code]:bg-muted [&_code]:px-1 [&_code]:py-px [&_code]:font-mono [&_code]:text-[.87em] [&_code]:text-foreground [&_pre]:my-[.75em] [&_pre]:overflow-x-auto [&_pre]:rounded-[var(--ds-radius)] [&_pre]:border [&_pre]:border-border [&_pre]:bg-card [&_pre]:p-2.5 [&_pre_code]:bg-transparent [&_pre_code]:p-0 [&_blockquote]:my-[.75em] [&_blockquote]:border-l-[3px] [&_blockquote]:border-border [&_blockquote]:pl-3 [&_blockquote]:text-muted-foreground [&_a]:text-ring [&_a]:underline';

export const keys = 'grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-4 gap-y-1.5 font-sans text-[13px]';

/** Loading: a turning ring (Spinner) and the bars that stand in for content (Skeleton). */
export const spinner = 'inline-block flex-none animate-spin rounded-full border-[1.5px] border-current border-t-transparent align-[-2px] opacity-80';
export const skeleton = 'block h-2.5 animate-pulse rounded-[var(--ds-radius)] bg-white/[0.07]';
