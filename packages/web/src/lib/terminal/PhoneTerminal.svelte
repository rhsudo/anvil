<!--
	A session's live terminal on a phone. A layer over it takes the finger: a drag scrolls, a tap opens a link or brings up the keyboard, a hold selects.
	What is typed goes into a hidden text box and from there to the program as it changes (typing.ts): the keyboard's own
	edits, a dictated phrase said again among them, need a real text box to work on.
-->
<script lang="ts">
	import '@xterm/xterm/css/xterm.css';
	import { phone } from '@anvil/design-system';
	import { onMount, untrack } from 'svelte';
	import { aboveKeyboard } from '#lib/phone.svelte.ts';
	import { drag } from './drag.ts';
	import type { Piece } from './links.ts';
	import type { SessionPage } from './session.svelte.ts';
	import { bytesOf, edit, KEYS, keyOf, paste, unsent, withCtrl } from './typing.ts';
	import { openLink, TerminalView } from './view.svelte.ts';

	let { session, onhold }: { session: SessionPage; /** A finger rested on the text: the terminal's, around the word there. */ onhold: (text: Piece[]) => void } = $props();

	// A view is its session's for good: the page keys it by the session.
	const view = new TerminalView(untrack(() => session.id));
	let screen: HTMLDivElement;
	let box: HTMLTextAreaElement;
	/** What the program was sent of the text box. */
	let sent = '';
	let copyFailed = $state(false);
	/** Ctrl goes with the next letter. */
	let ctrl = $state(false);
	let pasteFailed = $state(false);
	/** Typed while the connection is away: it waits in the box, and goes in as it is back. */
	let kept = $state('');
	const shell = $derived(session.s?.kind === 'shell');
	const sending = $derived(unsent(view.sending, shell));
	const unsure = $derived(unsent(view.unsure, shell));

	onMount(() => {
		const end = view.mount(screen, { fontSize: session.textSize, phone: true });
		view.wake();
		return end;
	});
	$effect(() => view.setFontSize(session.textSize));
	$effect(() => {
		if (view.live) untrack(follow);
	});

	/** All the terminal's text, for Select text. */
	export const text = () => view.text();

	function clear() {
		box.value = sent = '';
	}
	/** A key: the program may move its cursor or its text by it, so the box starts anew. */
	function press(bytes: string) {
		if (!view.live) return;
		view.type(bytes);
		clear();
	}
	/** Sends what the keyboard changed in the box. */
	function follow() {
		// A dictated line's end is a Return, which waits for the reader.
		if (kept && view.live && !view.bracketed()) box.value = box.value.replaceAll('\n', ' ');
		const change = edit(sent, box.value, shell);
		kept = view.live ? '' : change.text;
		if (!view.live) return void (ctrl = false);
		if (ctrl && change.text) {
			ctrl = false;
			return press('\x7f'.repeat(change.deletes) + withCtrl(change.text[0]));
		}
		sent = box.value;
		const bytes = bytesOf(change, view.bracketed());
		if (bytes) view.type(bytes);
	}
	function beforeinput(e: InputEvent) {
		if (e.inputType !== 'insertLineBreak' && e.inputType !== 'insertParagraph') return;
		e.preventDefault();
		if (!view.live) return;
		follow();
		press('\r');
	}
	function keydown(e: KeyboardEvent) {
		if (e.isComposing) return;
		// An empty box makes no input event for Backspace.
		const bytes = e.key === 'Backspace' && !box.value ? '\x7f' : e.key === 'Enter' && !e.shiftKey ? undefined : keyOf(e);
		if (!bytes) return;
		e.preventDefault();
		press(bytes);
	}
	/** The caret stays at the end: the program's own cursor is there. */
	function caret() {
		const end = box.value.length;
		if (document.activeElement === box && box.selectionStart === box.selectionEnd && box.selectionEnd !== end) box.setSelectionRange(end, end);
	}
	async function pasted() {
		pasteFailed = false;
		if (!view.live) return;
		try {
			const text = await navigator.clipboard.readText();
			if (text) press(paste(text, view.bracketed()));
		} catch {
			pasteFailed = true;
		}
	}
	async function copy() {
		copyFailed = false;
		await navigator.clipboard.writeText(view.copied).then(
			() => (view.copied = ''),
			() => (copyFailed = true)
		);
	}
	const finger = (el: HTMLElement) =>
		drag(el, {
			move: (up) => view.scroll(up),
			hold: (x, y) => onhold(view.text({ x, y })),
			tap: (x, y) => {
				const link = view.linkAt(x, y);
				if (link) return openLink(link);
				view.use();
				view.toEnd();
				box.focus({ preventScroll: true });
			}
		});
	/** A tapped key must not take the focus: the phone's keyboard would close. */
	const keep = (e: MouseEvent) => e.preventDefault();
	const key = `${phone.btn('default', true)} aria-disabled:opacity-45 aria-pressed:border-primary aria-pressed:bg-primary aria-pressed:text-primary-foreground`;
	const said = 'px-3 py-1.5 font-sans text-[13px] leading-[1.4]';
</script>

<svelte:document onselectionchange={caret} />

<div class="flex min-h-0 flex-1 flex-col {aboveKeyboard() ? '' : 'pb-[env(safe-area-inset-bottom)]'}">
	<div class="relative min-h-0 flex-1 overflow-hidden bg-black">
		<!-- Its text has a size of its own, and xterm measures in the window's px: the page's size is undone here. -->
		<div bind:this={screen} style:zoom="calc(1 / var(--phone-scale, 1))" class="h-full origin-top-left p-1" style:transform={view.scale < 1 ? `scale(${view.scale})` : undefined} data-testid="terminal"></div>
		<!-- One line's height at the end, where the keyboard would look for it; never seen. -->
		<textarea
			bind:this={box}
			class="pointer-events-none absolute bottom-0 left-0 h-7 w-full resize-none border-0 p-1 text-[16px] opacity-0"
			rows="1"
			aria-label="Type in the terminal"
			autocomplete="off"
			autocorrect="off"
			autocapitalize="off"
			spellcheck="false"
			oninput={follow}
			onbeforeinput={beforeinput}
			onkeydown={keydown}
			onfocus={() => view.seen()}
		></textarea>
		<button type="button" class="absolute inset-0 touch-none select-none [-webkit-tap-highlight-color:transparent] [-webkit-touch-callout:none]" aria-label="Open the keyboard" tabindex="-1" onmousedown={keep} {@attach finger}></button>
		<!-- Over the terminal, not above it: taking its room would change the session's size, on every screen. -->
		<div class="absolute inset-x-0 top-0">
			{#if view.reconnecting}
				<p role="status" class="{said} border-b border-border bg-background text-[var(--ds-warning)]">Reconnecting…{#if kept} Goes in once it is back: <span class="font-code text-foreground [overflow-wrap:anywhere]">{kept}</span>{/if}</p>
			{/if}
			{#if sending}<p role="status" class="{said} max-h-24 overflow-y-auto border-b border-border bg-background text-muted-foreground">Sending: <span class="font-code text-foreground [overflow-wrap:anywhere]">{sending}</span></p>{/if}
			{#if unsure}
				<div class="flex items-center gap-2 border-b border-border bg-background px-3 py-1.5 font-sans text-[14px]" role="alert">
					<p class="max-h-24 min-w-0 flex-1 overflow-y-auto text-[var(--ds-warning)]">May not have arrived: <span class="font-code text-foreground [overflow-wrap:anywhere]">{unsure}</span></p>
					<button type="button" class={phone.btn('default', true)} onmousedown={keep} onclick={() => (view.unsure = [])}>Dismiss</button>
				</div>
			{/if}
			{#if pasteFailed}<p role="alert" class="{said} border-b border-border bg-background text-[var(--ds-danger)]">Could not read the clipboard. Tap Paste again and allow it.</p>{/if}
			{#if view.copied}
				<div class="flex items-center gap-2 border-b border-border bg-background px-3 py-1.5 font-sans text-[14px]" role="group" aria-label="Copied by the program">
					<p class="min-w-0 flex-1 truncate">{copyFailed ? 'Could not copy. Tap Copy again.' : `It copied: ${view.copied}`}</p>
					<button type="button" class={phone.btn('primary', true)} onmousedown={keep} onclick={copy}>Copy</button>
					<button type="button" class={phone.btn('default', true)} onmousedown={keep} onclick={() => (view.copied = '')}>Dismiss</button>
				</div>
			{/if}
		</div>
		{#if view.elsewhere}
			<p class="{said} pointer-events-none absolute inset-x-0 bottom-0 border-t border-border bg-background text-muted-foreground">This session fits another screen. Tap to fit it here.</p>
		{/if}
		{#if view.away}
			<button type="button" class="{phone.btn('primary', true)} absolute right-3 bottom-3" onmousedown={keep} onclick={() => view.toEnd()}>Latest</button>
		{/if}
	</div>
	{#if view.closed && !view.reconnecting}<p role="status" class="{said} text-muted-foreground">{view.closed}</p>{/if}
	<div class="flex flex-none gap-1.5 overflow-x-auto border-t border-border bg-sidebar px-2 py-1.5 [scrollbar-width:none] [&::-webkit-scrollbar]:hidden" role="group" aria-label="Keys">
		{#each KEYS as k (k.name)}
			<button type="button" class={key} aria-label={k.name} aria-disabled={!view.live} onmousedown={keep} onclick={() => press(k.bytes)}>{k.label}</button>
			{#if k.name === 'Escape'}<button type="button" class={key} aria-pressed={ctrl} aria-disabled={!view.live} onmousedown={keep} onclick={() => (ctrl = view.live && !ctrl)}>Ctrl</button>{/if}
		{/each}
		<button type="button" class={key} aria-disabled={!view.live} onmousedown={keep} onclick={pasted}>Paste</button>
	</div>
</div>
