<!--
	One terminal session's screen (agent terminals): xterm.js over the session's WebSocket. Anvil keeps the screen, so
	opening this view (again, or in a second tab) starts from the screen as it is. Keys and paste go to the session;
	the view's size follows its box. Opening or focusing it tells Anvil the reader has looked (the attention badge).
-->
<script lang="ts">
	import '@xterm/xterm/css/xterm.css';
	import { onMount } from 'svelte';
	import { Terminal } from '@xterm/xterm';
	import { FitAddon } from '@xterm/addon-fit';
	import { terminal } from './api.ts';
	import { sessions, socketToken } from './terminals.svelte.ts';
	import { inTauri, IpcSocket } from './ipc.ts';

	let {
		id,
		flush = false,
		shown = true
	}: {
		id: string;
		/** Edge to edge, square corners: the view fills its page. */
		flush?: boolean;
		/** On screen. A view drawn but hidden (a console tab not shown) connects, and tells Anvil the reader looked, once shown. */
		shown?: boolean;
	} = $props();
	/** Shows the view: connects the first time, else fits it and gives the session its size again. */
	let wake: (() => void) | undefined;

	let box: HTMLDivElement;
	/** Why the view has no live session. */
	let closed = $state('');
	/** The CLI's last copy didn't reach the clipboard. */
	let copyFailed = $state(false);

	onMount(() => {
		const term = new Terminal({
			cursorBlink: true,
			// The theme's code font (xterm draws on a canvas, so it takes the family, not the CSS variable).
			fontFamily: getComputedStyle(box).getPropertyValue('--font-code').trim(),
			fontSize: 13,
			scrollback: 10_000,
			allowProposedApi: true,
			// Claude Code takes the mouse, so a plain drag is its own: Option+drag selects here, as in other Mac terminals.
			macOptionClickForcesSelection: true
		});
		// Claude Code copies by asking its terminal to (OSC 52). Only the view the reader is in may write the clipboard,
		// and none may read it: a `?` asks for its contents, and is left unanswered.
		term.parser.registerOscHandler(52, (data) => {
			const text = data.slice(data.indexOf(';') + 1);
			if (text === '?' || !box.contains(document.activeElement)) return true;
			try {
				const bytes = Uint8Array.from(atob(text), (c) => c.charCodeAt(0));
				navigator.clipboard.writeText(new TextDecoder().decode(bytes)).catch(() => (copyFailed = true));
				copyFailed = false;
			} catch {
				copyFailed = true;
			}
			return true;
		});
		const fit = new FitAddon();
		term.loadAddon(fit);
		term.open(box);
		fit.fit();
		const seen = () => void terminal.markTerminalSeen({ id }).catch(() => {});
		box.addEventListener('focusin', seen);

		let ws: WebSocket | IpcSocket | undefined;
		let stopped = false;
		/** Connections in a row that opened and closed without a byte: the helper cannot attach the session. */
		let empty = 0;
		const encoder = new TextEncoder();
		const send = (data: string | Uint8Array<ArrayBuffer>) => {
			if (ws?.readyState === WebSocket.OPEN) ws.send(data);
		};
		const resize = () => send(JSON.stringify({ resize: [term.cols, term.rows] }));
		// The redraw is drawn at the width the view had when it connected: a fit before it's written would wrap its long
		// lines away from where it puts the cursor, and the next output would overwrite a line. So fits wait for it.
		let drawn = true;
		let refit = false;
		const fitNow = () => (drawn ? fit.fit() : (refit = true));

		async function connect(fresh: boolean) {
			let token: string;
			try {
				token = await socketToken(fresh);
			} catch {
				// Anvil is restarting or unreachable: say so, and try again shortly.
				closed = 'Could not reach Anvil. Retrying…';
				if (!stopped) setTimeout(() => void connect(true), 2000);
				return;
			}
			if (stopped) return;
			let opened = false;
			const scheme = location.protocol === 'https:' ? 'wss' : 'ws';
			// In the app, the view goes over IPC (the page's origin is the app's own, not Anvil's address).
			ws = inTauri() ? new IpcSocket(id) : new WebSocket(`${scheme}://${location.host}/terminal/${encodeURIComponent(id)}`, [token]);
			ws.binaryType = 'arraybuffer';
			ws.onopen = () => {
				opened = true;
				closed = '';
				drawn = false;
				term.reset();
				resize();
			};
			let received = false;
			ws.onmessage = (e: { data: unknown }) => {
				received = true;
				empty = 0;
				const bytes = new Uint8Array(e.data as ArrayBuffer);
				if (drawn) return void term.write(bytes);
				term.write(bytes, () => {
					drawn = true;
					if (refit) fit.fit();
					refit = false;
					// A view at another size than the last one (the repository panel shows the session narrower) reflows the
					// screen, and Claude Code then redraws its prompt area by its old row count, rows off. Ctrl+L makes it
					// repaint whole; it keeps the conversation and what's typed.
					if (sessions.list.find((s) => s.id === id)?.kind === 'claude') send(encoder.encode('\x0c'));
				});
			};
			ws.onclose = () => {
				if (stopped) return;
				drawn = true;
				// Open until now: Anvil restarted (the session lives on in its helper) or the session ended. Ask again;
				// a refusal then says which.
				if (opened && !received) empty++;
				if (opened && empty < 2) return void setTimeout(() => void connect(true), 1000);
				// Refused before opening: the token is stale (Anvil restarted) or the session is gone. Try once anew.
				if (!opened && !fresh) return void connect(true);
				closed = 'The session has ended.';
			};
		}
		let connected = false;
		wake = () => {
			seen();
			if (!connected) {
				connected = true;
				void connect(false);
			} else {
				fitNow();
				resize();
			}
			term.focus();
		};
		if (shown) wake();

		const typed = term.onData((d) => send(encoder.encode(d)));
		// xterm sends \r for Shift+Enter as for Enter. ESC CR (Option+Enter's bytes) is what Claude Code and pi read as a
		// new line in the prompt; false stops xterm's own \r, on keypress and keyup too.
		term.attachCustomKeyEventHandler((e) => {
			if (e.key !== 'Enter' || !e.shiftKey || e.altKey || e.ctrlKey || e.metaKey) return true;
			if (e.type === 'keydown') send(encoder.encode('\x1b\r'));
			return false;
		});
		const binary = term.onBinary((d) => send(Uint8Array.from(d, (c) => c.charCodeAt(0))));
		const sized = term.onResize(resize);
		const observer = new ResizeObserver(fitNow);
		observer.observe(box);

		return () => {
			wake = undefined;
			stopped = true;
			observer.disconnect();
			typed.dispose();
			binary.dispose();
			sized.dispose();
			box.removeEventListener('focusin', seen);
			ws?.close();
			term.dispose();
		};
	});
	let wasShown = false;
	$effect(() => {
		if (shown && !wasShown) wake?.();
		wasShown = shown;
	});
</script>

<!-- min-w-0: beside a panel it must shrink below the width xterm was fitted to. -->
<div class="flex min-h-0 min-w-0 flex-1 flex-col gap-1">
	<div bind:this={box} class="min-h-0 flex-1 overflow-hidden bg-black p-1 {flush ? '' : 'rounded-md'}" data-testid="terminal"></div>
	{#if closed}<p role="status" class="text-[length:var(--type-caption)] text-muted-foreground">{closed}</p>{/if}
	{#if copyFailed}<p role="alert" class="text-[length:var(--type-caption)] text-[var(--ds-danger)]">Could not copy. Hold Option, drag over the text, then press ⌘C.</p>{/if}
</div>
