// Anvil's addition to VS Code's webview host page (`patch.ts`). Under the app's `tauri://` window
// WebKit's service worker sees no clients: `clients.claim()` takes no page and a message to a client never arrives
// (docs/decisions.md, "Workbench on loopback HTTP"). Messages through a port do, so this page gives the worker one
// (`worker.js`) and passes on what comes through it as the worker's own messages, which VS Code's code listens for.
(() => {
	const sw = navigator.serviceWorker;
	if (!sw) return;
	// VS Code registers its worker as a module, whose script Chromium fetches without cookies: Anvil's check would refuse
	// it (crates/server/src/access/http.rs). The worker uses nothing of a module's (`patch.ts` checks), so it is a script.
	const register = sw.register.bind(sw);
	sw.register = (url, options) => register(url, { ...options, type: 'classic' });
	/** @type {MessagePort | undefined} */
	let port;
	const hello = () => {
		const worker = sw.controller;
		if (!worker) return;
		port?.close();
		const channel = new MessageChannel();
		port = channel.port1;
		port.onmessage = (event) => sw.dispatchEvent(new MessageEvent('message', { data: /** @type {unknown} */ (event.data), ports: [...event.ports] }));
		// Its own address: the message may come through the relay frame (below), whose address is not this page's.
		worker.postMessage({ channel: 'anvil-host', url: location.href }, [channel.port2]);
	};
	sw.addEventListener('controllerchange', hello);
	hello();
	// A worker that stops when idle starts again without the port: give it a new one now and then.
	setInterval(hello, 5000);
	// A first worker never takes this page, which then cannot message it, and VS Code waits until one does. Once it is
	// active, a hidden page of this origin loaded after (so controlled from the start) carries this page's messages:
	// its worker stands in as this page's controller. The webview's own frame is likewise controlled from its start.
	void sw.ready.then(() => {
		if (sw.controller) return;
		const frame = document.createElement('iframe');
		frame.hidden = true;
		frame.src = 'anvil-webview-relay.html';
		frame.onload = () => {
			const worker = frame.contentWindow?.navigator.serviceWorker.controller;
			if (!worker) return;
			Object.defineProperty(sw, 'controller', { configurable: true, get: () => worker });
			sw.dispatchEvent(new Event('controllerchange'));
		};
		document.documentElement.append(frame);
	});
})();
