/** A document for a diagram's iframe. A fence's CSS and HTML are untrusted, so a diagram is drawn (mermaid.ts) and shown
 * (DiagramCanvas.svelte) only in a sandboxed frame without `allow-same-origin`, where this policy lets nothing load. A
 * script runs only with `nonce`. */
export const framePage = (body: string, nonce?: string) =>
	`<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:${nonce ? `; script-src 'nonce-${nonce}'` : ''}">${body}`;
