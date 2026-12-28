/**
 * Runs `read` when the reader comes back to the page: it shows again, or its window has the focus again (one left open beside
 * a phone never stopped showing). A return that is both is one. Its answer stops it.
 */
export function onReturn(read: () => void, page: Pick<Window, 'addEventListener' | 'removeEventListener'> & { document: Document } = window): () => void {
	let last = -Infinity;
	const back = () => {
		if (page.document.visibilityState !== 'visible' || Date.now() - last < 500) return;
		last = Date.now();
		read();
	};
	page.document.addEventListener('visibilitychange', back);
	page.addEventListener('focus', back);
	return () => {
		page.document.removeEventListener('visibilitychange', back);
		page.removeEventListener('focus', back);
	};
}
