import { Terminal, type ILink } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import { terminal } from '../api.ts';
import { sessions, socketToken } from '../terminals.svelte.ts';
import { inTauri, IpcSocket } from '../ipc.ts';
import { browserAccess } from '../access.svelte.ts';
import { anchor, linksIn, pieces, type Piece } from './links.ts';

type Size = [cols: number, rows: number];

/** What the reader does to a terminal; the bytes it sends don't tell, since it answers programs by itself. */
const USES = ['pointerdown', 'keydown', 'paste'] as const;

/** What the `<a>` of a link in a terminal's text has. */
export const linkTo = (url: string) => anchor(url, location.origin, browserAccess.now?.address);

/** Opens a link of a terminal's text as a click on its `<a>` does: the page's router and the app's window know what to do. */
export function openLink(url: string) {
	const a = Object.assign(document.createElement('a'), linkTo(url));
	document.body.append(a);
	a.click();
	a.remove();
}

/** The rows above and below one that a link on it may be broken over. */
const AROUND = 20;

/**
 * One view of a session: xterm.js over the session's WebSocket (the app's IPC). A session has one size, that of the view
 * used last (docs/decisions.md): this view says which size it has room for and when the reader uses it, and draws at
 * the size it is told, its own or not.
 */
export class TerminalView {
	/** Why the view has no live session. */
	closed = $state('');
	/** The CLI's last copy didn't reach the clipboard. */
	copyFailed = $state(false);
	/** Connected, its screen drawn: what is typed arrives, and is seen to. */
	live = $state(false);
	/** It was live, or couldn't be reached, and is being connected again. */
	reconnecting = $state(false);
	/** What the program copied, where only the reader's tap may write the clipboard (`mount`'s `phone`). */
	copied = $state('');
	/** What the reader typed (`type`) that Anvil hasn't said it took, once that takes a moment. */
	sending = $state.raw<string[]>([]);
	/** What was still on its way as a connection ended: it may have arrived or not. The reader's to dismiss. */
	unsure = $state.raw<string[]>([]);
	/** The session has the size of another view, which isn't this one's. */
	elsewhere = $state(false);
	/** Shows the view: connects the first time, else takes the session over, as any opening does. */
	wake: () => void = () => {};
	/** The reader used this view: the session gets its size. */
	use: () => void = () => {};
	/** How much smaller the session must be drawn to fit this view, while it has another view's size. */
	scale = $state(1);
	/** Scrolled back: the newest lines are out of view. */
	away = $state(false);
	/** Sends what a phone's keyboard typed, and shows where it lands. */
	type: (bytes: string) => void = () => {};
	/** Scrolls by a finger's way, px: the earlier output, or the program when it handles scrolling itself. False: at its end. */
	scroll: (up: number) => boolean = () => false;
	toEnd: () => void = () => {};
	setFontSize: (px: number) => void = () => {};
	/** The program asked to be told what is a paste. */
	bracketed: () => boolean = () => false;
	/** Where the link under the mouse leads: a program may give one any label. */
	pointed = $state('');
	/** All its text, earlier output first, cut at its links; at a place in the window, around the word there too. */
	text: (at?: { x: number; y: number }) => Piece[] = () => [];
	/** The link shown at a place in the window. */
	linkAt: (x: number, y: number) => string | undefined = () => undefined;
	readonly #id: string;

	constructor(id: string) {
		this.#id = id;
	}

	/** Tells Anvil that the reader looked (the attention badge). */
	seen = () => void terminal.markTerminalSeen({ id: this.#id }).catch(() => {});

	/**
	 * Draws the terminal in `box`; returns what ends the view. The session goes on. `phone`: showing it doesn't take the
	 * keyboard, a hidden page lets go of the session, and a program's copy is offered (`copied`).
	 */
	mount(box: HTMLElement, { fontSize = 13, phone = false } = {}): () => void {
		const id = this.#id;
		/** What a link does under the mouse: it says where it leads, and a click opens it, not the end of a selection. */
		const mouse = {
			activate: (e: MouseEvent, url: string) => {
				if (e.button === 0 && !term.hasSelection()) openLink(url);
			},
			hover: (_: MouseEvent, url: string) => void (this.pointed = linkTo(url).href),
			leave: () => void (this.pointed = '')
		};
		const term = new Terminal({
			// A program's own links (OSC 8), web ones only.
			linkHandler: mouse,
			cursorBlink: true,
			// The theme's code font (xterm draws on a canvas, so it takes the family, not the CSS variable).
			fontFamily: getComputedStyle(box).getPropertyValue('--font-code').trim(),
			fontSize,
			scrollback: 10_000,
			allowProposedApi: true,
			// Claude Code takes the mouse, so a plain drag is its own: Option+drag selects here, as in other Mac terminals.
			macOptionClickForcesSelection: true
		});
		// Claude Code copies by asking its terminal to (OSC 52). Only the view the reader is in may write the clipboard,
		// and none may read it: a `?` asks for its contents, and is left unanswered.
		term.parser.registerOscHandler(52, (data) => {
			const text = data.slice(data.indexOf(';') + 1);
			if (text === '?' || !(phone ? inCharge : box.contains(document.activeElement))) return true;
			try {
				const plain = new TextDecoder().decode(Uint8Array.from(atob(text), (c) => c.charCodeAt(0)));
				if (phone) this.copied = plain;
				else navigator.clipboard.writeText(plain).catch(() => (this.copyFailed = true));
				this.copyFailed = false;
			} catch {
				this.copyFailed = true;
			}
			return true;
		});
		const fit = new FitAddon();
		term.loadAddon(fit);
		term.open(box);
		fit.fit();
		box.addEventListener('focusin', this.seen);

		let ws: WebSocket | IpcSocket | undefined;
		let stopped = false;
		/** Connections in a row that opened and closed without a byte: the helper cannot attach the session. */
		let empty = 0;
		const encoder = new TextEncoder();
		/** The inputs Anvil hasn't said it took, oldest first: the reader's, and what xterm answers by itself (no `typed`). */
		let waiting: { typed: string; at: number }[] = [];
		/** How many it took on this connection. */
		let taken = 0;
		let late: ReturnType<typeof setTimeout> | undefined;
		/** Once shown, they stay until none waits: a strip that came and went with each letter would flicker. */
		const showWaiting = () => {
			clearTimeout(late);
			const typed = waiting.filter((w) => w.typed);
			const wait = typed.length && !this.sending.length ? typed[0].at + 500 - Date.now() : 0;
			if (wait > 0) late = setTimeout(showWaiting, wait);
			else this.sending = typed.map((w) => w.typed);
		};
		const send = (data: string | Uint8Array<ArrayBuffer>, typed = '') => {
			const open = ws?.readyState === WebSocket.OPEN;
			// Typed into a connection that is closing, it waits too, and `lost` says so.
			if (typeof data !== 'string' && (open || typed)) {
				waiting.push({ typed, at: Date.now() });
				if (typed) showWaiting();
			}
			if (open) ws!.send(data);
		};

		/** The size this view has room for: the last one it had while its box isn't drawn. */
		let room: Size = [term.cols, term.rows];
		/** The session's size, as last told. */
		let size: Size | undefined;
		/** This view is in charge. The first connection takes the session over: the reader opened the view. */
		let inCharge = true;
		const measure = () => {
			const d = fit.proposeDimensions();
			if (d && !isNaN(d.cols) && !isNaN(d.rows)) room = [d.cols, d.rows];
			this.elsewhere = !inCharge && !!size && String(size) !== String(room);
			shrink();
		};
		const drawn = () => box.querySelector<HTMLElement>('.xterm-screen')!;
		const shrink = () => (this.scale = this.elsewhere ? Math.min(1, box.clientWidth / drawn().offsetWidth, box.clientHeight / drawn().offsetHeight) : 1);
		/** The room last said: `measure` runs for more than a change of the box. */
		let saidRoom = '';
		const say = (used: boolean) => {
			saidRoom = String(room);
			send(JSON.stringify({ resize: room, used }));
		};
		this.use = () => {
			measure();
			say(true);
		};
		const used = () => {
			if (!inCharge) this.use();
		};
		for (const event of USES) box.addEventListener(event, used, true);

		/** The next try, and the number of the one that counts: a page that comes back doesn't wait for the last. */
		let retry: ReturnType<typeof setTimeout> | undefined;
		let tries = 0;
		/** Asks whether Anvil still answers, once typing has had no answer for a while. */
		let doubt: ReturnType<typeof setTimeout> | undefined;
		const lost = () => {
			this.live = false;
			this.reconnecting = true;
			clearTimeout(doubt);
			doubt = undefined;
			// Never sent again: Anvil may have had it, and a command typed twice is worse.
			this.unsure = [...this.unsure, ...waiting.flatMap((w) => w.typed || [])];
			waiting = [];
			taken = 0;
			showWaiting();
		};
		const again = (ms: number) => {
			clearTimeout(retry);
			retry = setTimeout(() => void connect(true), ms);
		};
		/** Lets go of the connection, which may be dead without having said so. */
		const drop = () => {
			tries++;
			clearTimeout(retry);
			const old = ws;
			ws = undefined;
			lost();
			old?.close();
		};
		const connect = async (fresh: boolean): Promise<void> => {
			const mine = ++tries;
			clearTimeout(retry);
			let token: string;
			try {
				token = await socketToken(fresh);
			} catch {
				if (stopped || mine !== tries) return;
				// Anvil is restarting or unreachable: say so, and try again shortly.
				this.closed = 'Could not reach Anvil. Retrying…';
				lost();
				return again(2000);
			}
			if (stopped || mine !== tries) return;
			let opened = false;
			const scheme = location.protocol === 'https:' ? 'wss' : 'ws';
			// In the app, the view goes over IPC (the page's origin is the app's own, not Anvil's address).
			ws = inTauri() ? new IpcSocket(id) : new WebSocket(`${scheme}://${location.host}/terminal/${encodeURIComponent(id)}`, [token]);
			ws.binaryType = 'arraybuffer';
			// What comes next is the screen drawn anew at another size.
			let resized = true;
			ws.onopen = () => {
				opened = true;
				this.closed = '';
				measure();
				// One that comes back takes the session over only if it had it.
				say(inCharge);
			};
			let received = false;
			ws.onmessage = (e: { data: unknown }) => {
				if (mine !== tries) return;
				clearTimeout(doubt);
				doubt = undefined;
				if (typeof e.data === 'string') {
					const told = JSON.parse(e.data) as { size: Size; inCharge: boolean; received: number };
					waiting.splice(0, told.received - taken);
					taken = told.received;
					showWaiting();
					if (String(told.size) !== String(size)) resized = true;
					size = told.size;
					inCharge = told.inCharge;
					measure();
					// Behind what is still being written, which was drawn at the size before.
					term.write('', () => {
						term.resize(...told.size);
						shrink();
					});
					return;
				}
				received = true;
				empty = 0;
				const bytes = new Uint8Array(e.data as ArrayBuffer);
				if (!resized) return void term.write(bytes);
				resized = false;
				// The same screen drawn again (it came back): the reader stays at the line they were at.
				const place = this.away && String(size) === String([term.cols, term.rows]) ? term.buffer.active.viewportY : undefined;
				term.write(bytes, () => {
					if (mine !== tries) return;
					if (place !== undefined) {
						term.scrollToLine(place);
						look();
					}
					this.live = true;
					this.reconnecting = false;
					// At another size the screen is reflowed, and Claude Code then redraws its prompt area by its old row
					// count, rows off. Ctrl+L makes it repaint whole; it keeps the conversation and what's typed. Once is
					// enough: the view in charge asks.
					if (inCharge && sessions.list.find((s) => s.id === id)?.kind === 'claude') send(encoder.encode('\x0c'));
				});
			};
			ws.onclose = () => {
				if (stopped || mine !== tries) return;
				ws = undefined;
				lost();
				// Open until now: Anvil restarted (the session lives on in its helper) or the session ended. Ask again;
				// a refusal then says which.
				if (opened && !received) empty++;
				if (opened && empty < 2) return again(1000);
				// Refused before opening: the token is stale (Anvil restarted) or the session is gone. Try once anew.
				if (!opened && !fresh) return void connect(true);
				this.reconnecting = false;
				this.closed = 'The session has ended.';
			};
		};
		this.type = (bytes) => {
			used();
			term.scrollToBottom();
			send(encoder.encode(bytes), bytes);
			// A network can go without a word, and the socket still looks open.
			doubt ??= setTimeout(() => {
				const asked = tries;
				terminal.markTerminalSeen({ id }, { timeoutMs: 5000 }).then(
					() => (doubt = undefined),
					() => {
						if (stopped || asked !== tries) return;
						drop();
						again(0);
					}
				);
			}, 3000);
		};
		/** The text of the rows from `from` up to `to`, where in it the cell at `row` and `col` is, and what is blank after a row. */
		const read = (from: number, to: number, row = -1, col = 0) => {
			const lines = term.buffer.active;
			let [text, at] = ['', 0];
			/** Where each row's line break is, none for a row that goes on. */
			const ends: number[] = [];
			for (let i = from; i < to; i++) {
				const goesOn = !!lines.getLine(i + 1)?.isWrapped;
				const line = lines.getLine(i)!.translateToString(!goesOn);
				if (i === row) at = text.length + Math.min(line.length, lines.getLine(i)!.translateToString(false, 0, col).length);
				text += line;
				ends.push(goesOn ? -1 : text.length);
				if (!goesOn) text += '\n';
			}
			const blank = (end: number) => {
				const line = lines.getLine(from + ends.indexOf(end))!;
				let col = term.cols;
				// A wide letter's second column is empty too, and has no width.
				for (; col > 0; col--) {
					const cell = line.getCell(col - 1);
					if (cell && (!cell.getWidth() || cell.getChars().trim())) break;
				}
				return term.cols - col;
			};
			return { text, at, blank };
		};
		/** The text around a row, for its links. */
		const around = (row: number, col: number) => {
			const { text, at, blank } = read(Math.max(0, row - AROUND), Math.min(term.buffer.active.length, row + AROUND), row, col);
			return { at, links: linksIn(text, blank) };
		};
		// Each row's part of a link is a link of its own to xterm, which has no word for one that is indented.
		const provider = term.registerLinkProvider({
			provideLinks: (y, found) => {
				const line = term.buffer.active.getLine(y - 1);
				if (!line) return found(undefined);
				const { at, links } = around(y - 1, 0);
				/** The column where the row's text has its character `n`: a wide one takes two. */
				const column = (n: number) => {
					let col = 0;
					while (col < term.cols && line.translateToString(false, 0, col + 1).length <= n) col++;
					return col;
				};
				const end = at + line.translateToString(true).length;
				found(
					links
						.filter((l) => l.start < end && l.end > at)
						.map((l): ILink => ({ text: l.url, range: { start: { x: column(Math.max(0, l.start - at)) + 1, y }, end: { x: column(Math.min(end, l.end) - at), y } }, ...mouse }))
				);
			}
		});
		/** The cell shown at a place in the window. */
		const cellAt = (x: number, y: number): [row: number, col: number] => {
			const { left, top, width, height } = drawn().getBoundingClientRect();
			const within = (n: number, count: number) => Math.max(0, Math.min(count - 1, Math.floor(n * count)));
			return [term.buffer.active.viewportY + within((y - top) / height, term.rows), within((x - left) / width, term.cols)];
		};
		this.text = (place) => {
			const { text, at, blank } = read(0, term.buffer.active.length, ...(place ? cellAt(place.x, place.y) : []));
			const all = text.trimEnd();
			return pieces(all, blank, place && Math.min(at, all.length));
		};
		this.linkAt = (x, y) => {
			const { at, links } = around(...cellAt(x, y));
			return links.find((l) => l.start <= at && at < l.end)?.url;
		};
		const look = () => (this.away = term.buffer.active.viewportY < term.buffer.active.baseY);
		const parsed = term.onWriteParsed(look);
		/** What is left of a finger's way after whole rows, px. */
		let rest = 0;
		this.scroll = (up) => {
			const screen = drawn();
			const { left, top, width, height } = screen.getBoundingClientRect();
			const row = height / term.rows;
			rest += up;
			const rows = Math.trunc(rest / row);
			rest -= rows * row;
			// The program's own scrolling: a wheel, which the terminal turns into what it asked for, one step a row (it
			// slows a wheel in pixels down).
			if (term.buffer.active.type === 'alternate' || term.modes.mouseTrackingMode !== 'none') {
				const at = { clientX: left + width / 2, clientY: top + height / 2, bubbles: true, cancelable: true };
				for (let n = Math.abs(rows); n > 0; n--) screen.dispatchEvent(new WheelEvent('wheel', { ...at, deltaY: Math.sign(rows), deltaMode: WheelEvent.DOM_DELTA_LINE }));
				return true;
			}
			const before = term.buffer.active.viewportY;
			term.scrollLines(rows);
			look();
			return !rows || term.buffer.active.viewportY !== before;
		};
		this.toEnd = () => {
			term.scrollToBottom();
			look();
		};
		this.setFontSize = (px) => {
			if (term.options.fontSize === px) return;
			term.options.fontSize = px;
			measure();
			say(false);
		};
		this.bracketed = () => term.modes.bracketedPasteMode;
		let connected = false;
		this.wake = () => {
			this.seen();
			if (!connected) {
				connected = true;
				void connect(false);
			} else {
				this.use();
			}
			if (!phone) term.focus();
		};
		/** A phone that is locked or shows another app keeps no connection: it lets go now, and connects as it comes back. */
		const shown = () => {
			if (!connected) return;
			if (document.visibilityState === 'hidden') drop();
			else if (!ws) void connect(false);
		};
		const offline = () => {
			drop();
			if (document.visibilityState === 'visible') again(0);
		};
		if (phone) {
			document.addEventListener('visibilitychange', shown);
			window.addEventListener('offline', offline);
			window.addEventListener('online', shown);
		}

		const typed = term.onData((d) => send(encoder.encode(d)));
		// xterm sends \r for Shift+Enter as for Enter. ESC CR (Option+Enter's bytes) is what Claude Code and pi read as a
		// new line in the prompt; false stops xterm's own \r, on keypress and keyup too.
		term.attachCustomKeyEventHandler((e) => {
			if (e.key !== 'Enter' || !e.shiftKey || e.altKey || e.ctrlKey || e.metaKey) return true;
			if (e.type === 'keydown') send(encoder.encode('\x1b\r'));
			return false;
		});
		const binary = term.onBinary((d) => send(Uint8Array.from(d, (c) => c.charCodeAt(0))));
		// Each size draws the whole screen again in every view, so a box being dragged is measured once it rests.
		let resting: ReturnType<typeof setTimeout> | undefined;
		const observer = new ResizeObserver(() => {
			clearTimeout(resting);
			resting = setTimeout(() => {
				measure();
				if (String(room) !== saidRoom) say(false);
			}, 100);
		});
		observer.observe(box);

		return () => {
			this.wake = this.use = this.toEnd = () => {};
			this.type = this.setFontSize = () => {};
			this.scroll = () => false;
			this.text = () => [];
			this.linkAt = () => undefined;
			parsed.dispose();
			provider.dispose();
			stopped = true;
			clearTimeout(resting);
			clearTimeout(retry);
			clearTimeout(doubt);
			clearTimeout(late);
			document.removeEventListener('visibilitychange', shown);
			window.removeEventListener('offline', offline);
			window.removeEventListener('online', shown);
			observer.disconnect();
			typed.dispose();
			binary.dispose();
			box.removeEventListener('focusin', this.seen);
			for (const event of USES) box.removeEventListener(event, used, true);
			ws?.close();
			term.dispose();
		};
	}
}
