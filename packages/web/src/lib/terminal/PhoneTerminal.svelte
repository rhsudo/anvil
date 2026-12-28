<!--
	A session's live terminal on a phone. A layer over it takes the finger: a drag scrolls, a tap brings up the keyboard.
	What is typed goes into a hidden text box and from there to the program as it changes (typing.ts): the keyboard's own
	edits, a dictated phrase said again among them, need a real text box to work on.
-->
<script lang="ts">
	import '@xterm/xterm/css/xterm.css';
	import { phone } from '@anvil/design-system';
	import { onMount, untrack } from 'svelte';
	import { aboveKeyboard } from '#lib/phone.svelte.ts';
	import { drag } from './drag.ts';
	import type { SessionPage } from './session.svelte.ts';
	import { bytesOf, edit, KEYS, keyOf, paste, withCtrl } from './typing.ts';
	import { TerminalView } from './view.svelte.ts';

	let { session }: { session: SessionPage } = $props();

	// A view is its session's for good: the page keys it by the session.
	const view = new TerminalView(untrack(() => session.id));
	let screen: HTMLDivElement;
	let box: HTMLTextAreaElement;
	/** What the program was sent of the text box. */
	let sent = '';
	/** Ctrl goes with the next letter. */
	let ctrl = $state(false);
	let pasteFailed = $state(false);

	onMount(() => {
		const end = view.mount(screen, { fontSize: session.textSize, focus: false });
		view.wake();
		return end;
	});
	$effect(() => view.setFontSize(session.textSize));

	function clear() {
		box.value = sent = '';
	}
	/** A key: the program may move its cursor or its text by it, so the box starts anew. */
	function press(bytes: string) {
		view.type(bytes);
		clear();
	}
	/** Sends what the keyboard changed in the box. */
	function follow() {
		const change = edit(sent, box.value, session.s?.kind === 'shell');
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
		try {
			const text = await navigator.clipboard.readText();
			if (text) press(paste(text, view.bracketed()));
		} catch {
			pasteFailed = true;
		}
	}
	const finger = (el: HTMLElement) =>
		drag(el, {
			move: (up) => view.scroll(up),
			tap: () => {
				view.use();
				view.toEnd();
				box.focus({ preventScroll: true });
			}
		});
	/** A tapped key must not take the focus: the phone's keyboard would close. */
	const keep = (e: MouseEvent) => e.preventDefault();
	const key = `${phone.btn('default', true)} aria-pressed:border-primary aria-pressed:bg-primary aria-pressed:text-primary-foreground`;
	const said = 'px-3 py-1.5 font-sans text-[13px] leading-[1.4]';
</script>

<svelte:document onselectionchange={caret} />

<div class="flex min-h-0 flex-1 flex-col {aboveKeyboard() ? '' : 'pb-[env(safe-area-inset-bottom)]'}">
	<div class="relative min-h-0 flex-1 overflow-hidden bg-black">
		<div bind:this={screen} class="h-full origin-top-left p-1" style:transform={view.scale < 1 ? `scale(${view.scale})` : undefined} data-testid="terminal"></div>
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
		<button type="button" class="absolute inset-0 touch-none [-webkit-tap-highlight-color:transparent]" aria-label="Open the keyboard" tabindex="-1" onmousedown={keep} {@attach finger}></button>
		{#if view.elsewhere}
			<p class="{said} pointer-events-none absolute inset-x-0 bottom-0 border-t border-border bg-background text-muted-foreground">This session fits another screen. Tap to fit it here.</p>
		{/if}
		{#if view.away}
			<button type="button" class="{phone.btn('primary', true)} absolute right-3 bottom-3" onmousedown={keep} onclick={() => view.toEnd()}>Latest</button>
		{/if}
	</div>
	{#if view.closed}<p role="status" class="{said} text-muted-foreground">{view.closed}</p>{/if}
	{#if pasteFailed}<p role="alert" class="{said} text-[var(--ds-danger)]">Could not read the clipboard. Tap Paste again and allow it.</p>{/if}
	<div class="flex flex-none gap-1.5 overflow-x-auto border-t border-border bg-sidebar px-2 py-1.5 [scrollbar-width:none] [&::-webkit-scrollbar]:hidden" role="group" aria-label="Keys">
		{#each KEYS as k (k.name)}
			<button type="button" class={key} aria-label={k.name} onmousedown={keep} onclick={() => press(k.bytes)}>{k.label}</button>
			{#if k.name === 'Escape'}<button type="button" class={key} aria-pressed={ctrl} onmousedown={keep} onclick={() => (ctrl = !ctrl)}>Ctrl</button>{/if}
		{/each}
		<button type="button" class={key} onmousedown={keep} onclick={pasted}>Paste</button>
	</div>
</div>
