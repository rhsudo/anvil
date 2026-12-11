// Anvil's addition to VS Code's webview service worker (`patch.ts`), before its own code. Under the
// app's `tauri://` window WebKit's worker sees no clients: `clients.matchAll()` is empty and a client's `postMessage`
// never arrives, so VS Code finds no host to ask for a webview's files and answers 404 (docs/decisions.md, "Workbench
// on loopback HTTP"). Each host hands this worker a port (`host.js`); when `matchAll` finds no page, the hosts stand in
// as clients whose `postMessage` goes through their port. In a browser `matchAll` answers and this does nothing.
{
	/**
	 * The worker's own `clients`: the app's types are the page's (DOM), which have no service worker scope.
	 * @typedef {{ type?: string, includeUncontrolled?: boolean }} MatchOptions
	 * @typedef {{ matchAll(options?: MatchOptions): Promise<readonly unknown[]> }} Clients
	 */
	const clients = /** @type {{ clients: Clients }} */ (/** @type {unknown} */ (self)).clients;
	/**
	 * A host's webview id → a stand-in for its client: what VS Code's worker uses of one (`url`, `postMessage`).
	 * @type {Map<string | null, { id: string, url: string, type: string, port: MessagePort, postMessage(message: unknown, transfer?: Transferable[]): void }>}
	 */
	const hosts = new Map();
	self.addEventListener('message', (/** @type {MessageEvent<unknown>} */ event) => {
		const [port] = event.ports;
		const data = /** @type {{ channel?: unknown, url?: unknown } | null} */ (event.data);
		if (data?.channel !== 'anvil-host' || typeof data.url !== 'string' || !port) return;
		const { url } = data;
		const webview = new URL(url).searchParams.get('id');
		hosts.get(webview)?.port.close();
		hosts.set(webview, {
			id: `anvil-host:${webview}`,
			url,
			type: 'window',
			port,
			/** @param {unknown} message @param {Transferable[]} [transfer] */
			postMessage: (message, transfer = []) => port.postMessage(message, transfer)
		});
	});
	const matchAll = clients.matchAll.bind(clients);
	/** @param {MatchOptions} [options] */
	clients.matchAll = async (options) => {
		const found = await matchAll(options);
		const pages = !options?.type || options.type === 'window' || options.type === 'all';
		return found.length || !pages ? found : [...hosts.values()];
	};
}
