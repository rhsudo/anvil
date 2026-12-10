// Anvil's own: how the workbench reaches its server. Chase's ran on a TCP port the page reached directly; Anvil's server
// listens only on a private Unix socket, which Anvil relays (docs/decisions.md, Workbench relay).
import { Emitter } from '@codingame/monaco-vscode-api/vscode/vs/base/common/event';
import type {
	IWebSocket,
	IWebSocketCloseEvent,
	IWebSocketFactory
} from '@codingame/monaco-vscode-remote-agent-service-override/vscode/vs/platform/remote/browser/browserSocketFactory';

/** The part of `WebSocket` the relay uses; the app's `IpcSocket` (ui/src/lib/ipc.ts) has it too. */
export type SocketLike = {
	binaryType: string;
	onopen: (() => void) | null;
	onmessage: ((e: { data: ArrayBuffer }) => void) | null;
	onclose: (() => void) | null;
	send(data: Uint8Array): void;
	close(): void;
};

/** Where a connection goes: over the app's IPC when `ipc` is given, else Anvil's HTTP relay with its token. */
export type Relay = { token: string; ipc?: (query: string) => SocketLike };

/** VS Code's query, kept; Anvil passes only its reconnection parameters on. */
export function relayUrl(vscodeUrl: string, origin: string): string {
	const url = new URL('/workbench/socket', origin.replace(/^http/, 'ws'));
	url.search = new URL(vscodeUrl).search;
	return url.toString();
}

export function relaySocketFactory(relay: Relay): IWebSocketFactory {
	return {
		create(url: string): IWebSocket {
			const query = new URL(url).search.slice(1);
			const socket: SocketLike = relay.ipc
				? relay.ipc(query)
				: (new WebSocket(relayUrl(url, location.origin), [relay.token]) as unknown as SocketLike);
			return adapt(socket);
		}
	};
}

/** VS Code's `IWebSocket` over a `SocketLike`. A close before the open is an error, which is what VS Code waits for. */
export function adapt(socket: SocketLike): IWebSocket {
	const onData = new Emitter<ArrayBuffer>();
	const onOpen = new Emitter<void>();
	const onClose = new Emitter<IWebSocketCloseEvent | void>();
	const onError = new Emitter<unknown>();
	let open = false;
	let closed = false;
	socket.binaryType = 'arraybuffer';
	socket.onopen = () => {
		open = true;
		onOpen.fire(undefined);
	};
	socket.onmessage = (e) => onData.fire(e.data);
	socket.onclose = () => {
		if (closed) return;
		closed = true;
		if (!open) onError.fire(new Error('The workbench server could not be reached'));
		onClose.fire();
	};
	return {
		onData: onData.event,
		onOpen: onOpen.event,
		onClose: onClose.event,
		onError: onError.event,
		send(data: ArrayBuffer | ArrayBufferView) {
			if (closed) return;
			socket.send(data instanceof ArrayBuffer ? new Uint8Array(data) : new Uint8Array(data.buffer, data.byteOffset, data.byteLength));
		},
		close() {
			closed = true;
			socket.close();
		}
	};
}
