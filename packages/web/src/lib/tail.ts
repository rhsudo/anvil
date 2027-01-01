/**
 * Keeps a scrolling box at its end as content arrives or sizes change; the reader scrolling up, or opening a block, pauses
 * it, and back at the end it follows again. `paused` is told the way back to the end, or nothing once it follows.
 */
export function tail(node: HTMLElement, paused?: (back?: () => void) => void) {
	let pinned = true;
	// The box as last seen, to tell the reader's scroll from the browser's own.
	let top = 0;
	let content = 0;
	let box = 0;
	const see = () => {
		top = node.scrollTop;
		content = node.scrollHeight;
		box = node.clientHeight;
	};
	const pin = (now: boolean) => {
		if (now !== pinned) paused?.(now ? undefined : toEnd);
		pinned = now;
	};
	const toEnd = () => {
		pin(true);
		node.scrollTop = node.scrollHeight;
		see();
	};
	const atEnd = (within: number) => node.scrollHeight - node.scrollTop - node.clientHeight < within;
	const onscroll = () => {
		const up = node.scrollTop < top;
		// The browser moves the box up itself when its content shrinks.
		const resized = node.scrollHeight !== content || node.clientHeight !== box;
		if (atEnd(up ? 2 : 8)) pin(true);
		else if (up && pinned && resized) return toEnd();
		else if (up) pin(false);
		see();
	};
	const follow = () => {
		if (pinned) toEnd();
		else if (atEnd(2)) pin(true);
	};
	// A block the reader opens or folds stays where they look (the keyboard clicks it too).
	const onclick = (e: Event) => (e.target as Element).closest('summary') && pin(false);
	const sized = new ResizeObserver(follow);
	const changed = new MutationObserver((changes) => {
		for (const c of changes) if (c.target === node) for (const n of c.addedNodes) if (n instanceof Element) sized.observe(n);
		follow();
	});
	node.addEventListener('scroll', onscroll);
	node.addEventListener('click', onclick);
	changed.observe(node, { childList: true, characterData: true, subtree: true });
	sized.observe(node);
	for (const child of node.children) sized.observe(child);
	toEnd();
	return {
		destroy: () => {
			changed.disconnect();
			sized.disconnect();
			node.removeEventListener('scroll', onscroll);
			node.removeEventListener('click', onclick);
		}
	};
}
