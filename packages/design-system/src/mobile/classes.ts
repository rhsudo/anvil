// The phone's utility-class strings: the mobile domain, beside the desktop's (../classes.ts) and on the same tokens. The
// Phone* components and the prototype (mobile-prototype/) both compose these, so a change here shows in both.
// Everything tapped is at least 44 px (h-11), a text field's text is 16 px (an iPhone zooms the page for less), and the
// bars leave room for the notch and the home bar. Tailwind v4 only, each string written out whole so its scan sees it.
import { focusRing } from '../classes.ts';
import type { Tone } from '../types.ts';

/** What every tapped thing shares: no wait for a double tap, no grey flash over its own pressed state. */
const tap = `touch-manipulation [-webkit-tap-highlight-color:transparent] ${focusRing}`;

/* The top bar */
export const bar = 'flex-none border-b border-border bg-sidebar pt-[env(safe-area-inset-top)] font-sans text-foreground';
/** `back`: the bar starts with a Back button, on a page opened from a tab. */
export const barRow = (back = false) => `flex min-h-[52px] items-center gap-1 pr-1.5 ${back ? 'pl-1' : 'pl-4'}`;
export const barText = 'min-w-0 flex-1';
export const barTitle = (back = false) => `block truncate font-[650] leading-[1.25] ${back ? 'text-[15px]' : 'text-[17px]'}`;
export const barSub = 'block truncate text-[12px] leading-[1.35] text-muted-foreground';
export const iconBtn = `grid h-11 min-w-11 flex-none place-items-center rounded-[var(--ds-phone-radius)] text-foreground active:bg-muted disabled:pointer-events-none disabled:opacity-30 ${tap}`;

/* The five tabs */
export const tabs = 'flex flex-none border-t border-border bg-sidebar pb-[max(env(safe-area-inset-bottom),6px)] font-sans';
export const tab = `relative flex h-[52px] min-w-11 flex-1 flex-col items-center justify-center gap-0.5 text-[11px] leading-[1.5] text-muted-foreground aria-[current=page]:font-semibold aria-[current=page]:text-foreground ${tap}`;
export const tabCount = 'absolute left-[calc(50%+5px)] top-1 h-[17px] min-w-[17px] rounded-full bg-foreground px-1 text-center text-[11px] font-[650] leading-[17px] text-background';

/* The section bar: it scrolls sideways when its sections don't fit */
export const sections = 'flex flex-none overflow-x-auto border-b border-border bg-sidebar px-1.5 font-sans [scrollbar-width:none] [&::-webkit-scrollbar]:hidden';
export const section = `flex h-11 min-w-11 flex-none items-center justify-center gap-1.5 whitespace-nowrap border-b-2 border-transparent px-3 text-[14px] leading-[1.5] text-muted-foreground aria-[current=page]:border-foreground aria-[current=page]:font-semibold aria-[current=page]:text-foreground ${tap}`;
export const sectionCount = 'font-mono text-[12px] font-normal leading-none text-muted-foreground';
export const sectionDot = (running = false) => `size-1.5 flex-none rounded-full ${running ? 'animate-pulse bg-[var(--ds-brand)]' : 'bg-[var(--ds-success)]'}`;

/* Pages side by side: a swipe settles on one, never past the next. `relative`: the names' places are counted from their bar */
export const pagerNames = `relative ${sections}`;
export const pager = 'relative flex min-h-0 flex-1 snap-x snap-mandatory overflow-x-auto overflow-y-hidden overscroll-x-contain [scrollbar-width:none] [&::-webkit-scrollbar]:hidden';
export const pagerPage = 'relative h-full w-full flex-none snap-start snap-always overflow-y-auto overflow-x-hidden';

/* Rows, and the caption above a run of them */
export const caption = 'flex items-baseline justify-between px-4 pb-2 pt-5 font-sans';
export const heading = 'font-sans text-[13px] font-[550] leading-[1.5] text-muted-foreground';
/** `one`: a row of one line, centred. */
export const row = (one = false) => `flex w-full gap-3 border-b border-border px-4 py-3 text-left font-sans text-[15px] leading-[1.5] [a&]:active:bg-muted [button&]:active:bg-muted disabled:pointer-events-none disabled:opacity-45 ${one ? 'min-h-[52px] items-center' : 'min-h-[60px] items-start'} ${tap}`;
export const rowText = 'min-w-0 flex-1';
export const rowTitle = 'line-clamp-2 font-[550] leading-[1.35]';
export const rowSub = 'mt-[3px] line-clamp-2 text-[13px] leading-[1.4] text-muted-foreground';
/** A state's dot, in the text's colour; its row says the state in words. */
export const dot = (one = false) => `size-2 flex-none rounded-full bg-current ${one ? '' : 'mt-[7px]'}`;

/* Cards and tags */
/** `ask`: it waits for the reader. */
export const card = (ask = false) => `rounded-[var(--ds-phone-radius)] border bg-card p-3.5 font-sans text-[15px] leading-[1.5] text-foreground ${ask ? 'border-[var(--ds-warning)]/55' : 'border-border'}`;

export type PhoneTone = Extract<Tone, 'ok' | 'warn' | 'danger' | 'info' | 'muted'>;
const tagTone: Record<PhoneTone, string> = {
	ok: 'bg-[var(--ds-success)] text-background',
	warn: 'bg-[var(--ds-warning)] text-background',
	danger: 'bg-[var(--ds-danger)] text-background',
	info: 'bg-[var(--ds-info)] text-background',
	muted: 'bg-secondary text-foreground'
};
/** A long one wraps inside its row, never wider than it. */
export const tag = (tone: PhoneTone = 'muted') => `inline-block max-w-full flex-none [overflow-wrap:anywhere] rounded-[var(--ds-radius)] px-2 py-[3px] font-sans text-[12px] font-[550] leading-[1.3] ${tagTone[tone]}`;

/* Buttons */
const btnVariant = {
	default: 'border-input active:bg-secondary',
	primary: 'border-primary bg-primary text-primary-foreground active:opacity-85',
	danger: 'border-input text-[var(--ds-danger)] active:bg-secondary'
};
/** `slim`: beside a row's text. */
export const btn = (variant: keyof typeof btnVariant = 'default', slim = false) => `flex min-w-11 shrink-0 items-center justify-center gap-2 whitespace-nowrap rounded-[var(--ds-phone-radius)] border text-center font-sans font-[550] leading-[1.5] disabled:pointer-events-none disabled:opacity-45 ${slim ? 'min-h-11 px-3 text-[14px]' : 'min-h-[46px] px-4 text-[15px]'} ${btnVariant[variant]} ${tap}`;
/** Buttons side by side, as wide as each other until a label needs more. */
export const btns = 'grid auto-cols-[minmax(max-content,1fr)] grid-flow-col gap-2.5';
/** A page's own actions, under its content. */
export const foot = 'flex-none border-t border-border bg-sidebar px-4 pb-[max(calc(env(safe-area-inset-bottom)+6px),16px)] pt-2.5';

/* Fields: a row each, tapped anywhere */
export const fields = 'border-t border-border';
/** `tall`: the control sits under its words. */
export const field = (tall = false) => `w-full border-b border-border px-4 text-left font-sans text-[15px] leading-[1.5] [button&]:active:bg-muted ${tall ? 'grid gap-2 py-3' : 'flex min-h-14 items-center gap-3 py-2'} ${tap}`;
export const fieldText = 'min-w-0 flex-1';
export const fieldLabel = 'block font-[550] leading-[1.35]';
export const fieldHelp = 'mt-0.5 block text-[13px] leading-[1.4] text-muted-foreground [overflow-wrap:anywhere]';
export const fieldError = 'mt-0.5 block text-[13px] leading-[1.4] text-[var(--ds-danger)]';

const control = 'rounded-[var(--ds-phone-radius)] border border-input bg-background text-[16px] text-foreground outline-none placeholder:text-muted-foreground focus:border-ring aria-invalid:border-[var(--ds-danger)] disabled:opacity-45';
/** The phone's own picker opens from it. `wide`: it fills its row instead of sitting at the end of one. */
export const select = (wide = false) => `h-11 appearance-none truncate bg-[image:var(--ds-phone-chevron)] bg-[position:right_12px_center] bg-no-repeat pl-2.5 pr-[34px] ${wide ? 'min-w-0 flex-1' : 'max-w-[180px]'} ${control}`;
export const pick = 'flex min-w-0 items-center gap-2 font-sans text-[13px] leading-[1.5] text-muted-foreground';
export const input = (kind: 'text' | 'number' = 'text') => `h-11 min-w-0 px-3 ${kind === 'number' ? 'w-[84px] text-right' : 'w-full'} ${control}`;
export const textarea = `block min-h-24 w-full resize-none px-3 py-[11px] font-sans leading-[1.45] ${control}`;
export const search = 'flex h-11 items-center gap-2 rounded-[var(--ds-phone-radius)] border border-input px-3 text-muted-foreground focus-within:border-ring';
export const searchInput = 'h-full min-w-0 flex-1 bg-transparent px-0.5 font-sans text-[16px] text-foreground outline-none placeholder:text-muted-foreground';
/** A switch on a real checkbox. Its row is what is tapped. */
export const toggle = `relative h-[30px] w-[50px] flex-none appearance-none rounded-full border border-input bg-secondary transition-colors duration-[var(--ds-motion)] ease-[var(--ds-ease)] before:absolute before:left-[3px] before:top-[3px] before:size-[22px] before:rounded-full before:bg-muted-foreground before:transition-transform before:duration-[var(--ds-motion)] before:ease-[var(--ds-ease)] checked:border-primary checked:bg-primary checked:before:translate-x-5 checked:before:bg-primary-foreground disabled:opacity-45 ${tap}`;

/* The message box */
/** `inline`: inside a page that scrolls, not at the bottom of the screen. */
export const composer = (inline = false) => `flex flex-none items-end gap-2 font-sans ${inline ? 'px-4 py-3' : 'bg-sidebar px-2.5 pb-[max(calc(env(safe-area-inset-bottom)+6px),14px)] pt-0.5'}`;
export const composerInput = 'h-11 min-h-11 max-h-[140px] min-w-0 flex-1 resize-none rounded-[var(--ds-phone-radius-lg)] border border-input bg-background px-3 py-2.5 text-[16px] leading-[22px] text-foreground outline-none placeholder:text-muted-foreground focus:border-ring disabled:opacity-45';
export const composerSend = `grid size-11 flex-none place-items-center rounded-[var(--ds-phone-radius-lg)] bg-primary text-primary-foreground disabled:pointer-events-none disabled:opacity-45 ${tap}`;

/* The bottom sheet: its panel, and what a native <dialog> needs to be one */
export const sheet = 'max-h-[calc((100%-var(--phone-hidden-above,0px)-var(--phone-hidden-below,0px))*0.86)] flex-col pr-[env(safe-area-inset-right)] pl-[env(safe-area-inset-left)] rounded-t-[var(--ds-phone-radius-sheet)] border-t border-border bg-popover font-sans text-[15px] leading-[1.5] text-foreground transition-[translate,opacity] duration-[var(--ds-motion-slow)] ease-[var(--ds-ease)] starting:translate-y-[40%] starting:opacity-20';
/** The variables are what the phone's keyboard hides of the window, set by the page around it (lib/phone.svelte.ts). */
export const sheetDialog = 'top-[var(--phone-hidden-above,0px)] bottom-[var(--phone-hidden-below,0px)] mt-auto w-full max-w-none overflow-hidden backdrop:bg-black/67 open:flex';
export const sheetHead = 'flex flex-none items-center gap-2 pb-1 pl-4 pr-1.5 pt-2';
export const sheetTitle = 'min-w-0 flex-1 text-[17px] font-[650] leading-[1.3]';
/** `flush`: its rows run edge to edge. */
export const sheetBody = (flush = false) => `min-h-0 overflow-y-auto pb-[max(calc(env(safe-area-inset-bottom)+10px),22px)] pt-1.5 ${flush ? '' : 'px-4'}`;

/* A short message, under the top bar */
export const toast = 'pointer-events-none rounded-[var(--ds-phone-radius-lg)] bg-foreground px-4 py-3 font-sans text-[14px] font-[550] leading-[1.5] text-background';
export const toastPlace = 'fixed inset-x-4 top-[calc(env(safe-area-inset-top)+60px)] z-[80]';
