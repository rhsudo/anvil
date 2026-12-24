// The line the diffs' structure requests wait in. They read files from Forgejo on a cold server, and a browser opens at
// most 6 connections to a host: unlimited, they fill every one, and the highlighter's language chunks queue behind
// them, so no diff draws. A place that frees goes to the request nearest the reader at that moment (they scroll while a
// big diff loads), and one that was replaced while it waited is never sent.
const AT_ONCE = 2;

interface Waiting {
	/** How far from the reader, asked each time a place frees: the smallest goes first, equals in order. */
	distance: () => number;
	start: () => void;
}
let running = 0;
let waiting: Waiting[] = [];

function next() {
	while (running < AT_ONCE && waiting.length) {
		const far = waiting.map((w) => w.distance());
		const [first] = waiting.splice(far.indexOf(Math.min(...far)), 1);
		running++;
		first.start();
	}
}

/** Runs `request` in its turn. `drop` takes it out of the line while it still waits: its promise then never settles. */
export function queued<T>(request: () => Promise<T>, distance: () => number): { answer: Promise<T>; drop: () => void } {
	const { promise, resolve } = Promise.withResolvers<T>();
	const entry: Waiting = {
		distance,
		start: () => {
			// `then` first: a request that throws at once frees its place too.
			resolve(
				Promise.resolve()
					.then(request)
					.finally(() => {
						running--;
						next();
					})
			);
		}
	};
	waiting.push(entry);
	next();
	return { answer: promise, drop: () => (waiting = waiting.filter((w) => w !== entry)) };
}

/** On screen 0, elsewhere in the tab that shows 1, in a hidden tab 2. */
export function distanceOf(el: HTMLElement | undefined): number {
	if (!el?.offsetParent) return 2;
	// The diffs scroll in a box below the page's header: a file scrolled out of it can still be inside the window.
	let box = el.parentElement;
	while (box && !/auto|scroll/.test(getComputedStyle(box).overflowY)) box = box.parentElement;
	const view = box?.getBoundingClientRect() ?? { top: 0, bottom: innerHeight };
	const { top, bottom } = el.getBoundingClientRect();
	return bottom > view.top && top < view.bottom ? 0 : 1;
}
