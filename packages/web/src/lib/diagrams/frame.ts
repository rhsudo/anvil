/** A document for a diagram's iframe. A fence's CSS and HTML are untrusted, so a diagram is drawn (mermaid.ts) and shown
 * (DiagramCanvas.svelte) only in a sandboxed frame without `allow-same-origin`, where this policy lets nothing load. A
 * script runs only with `nonce`. */
export const framePage = (body: string, nonce?: string) =>
	`<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:${nonce ? `; script-src 'nonce-${nonce}'` : ''}">${body}`;

/** The nonce for a frame's scripts. A `srcdoc` frame inherits the app window's policy (tauri.conf.json), which only lets
 * its own nonce run, so the frame takes that one. In a browser nothing replaces the token: a new one each time. */
export function scriptNonce(): string {
	const page = document.querySelector<HTMLScriptElement>('#script-nonce')?.nonce;
	return page && page !== '__TAURI_SCRIPT_NONCE__' ? page : crypto.randomUUID();
}
