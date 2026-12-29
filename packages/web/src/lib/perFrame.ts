/** Hands over what was pushed since the last frame together, so a burst costs one draw. A hidden page has no frames: it
 * gets everything once it shows again. */
export function perFrame<T>(take: (items: T[]) => void) {
	let items: T[] = [];
	let frame = 0;
	/** Forgets what waits. */
	const drop = () => {
		cancelAnimationFrame(frame);
		frame = 0;
		items = [];
	};
	/** Hands over what waits now. */
	const flush = () => {
		const waiting = items;
		drop();
		if (waiting.length) take(waiting);
	};
	const push = (item: T) => {
		items.push(item);
		frame ||= requestAnimationFrame(flush);
	};
	return { push, flush, drop };
}
