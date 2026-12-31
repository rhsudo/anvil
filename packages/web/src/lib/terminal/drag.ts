/** How long a finger rests to hold, ms: an iPhone's own. */
const HOLD = 500;

/** How much of its speed a glide keeps each ms, as an iPhone's own pages do. */
const KEEPS = 0.998;

/** A glide at `speed` px/ms after `ms`: how far it went and its speed then. By time, so any screen's frame rate goes as far. */
export function glide(speed: number, ms: number): { moved: number; speed: number } {
	const left = speed * KEEPS ** ms;
	return { moved: (left - speed) / Math.log(KEEPS), speed: left };
}

/**
 * Follows a finger on `el`: `move` is told how far it went up (px), and goes on being told while it glides on, until it
 * answers false: there is nothing further. `tap` is a touch that went nowhere, or a click, and where;
 * `hold` one that rested there, told before it lifts. Returns what ends it.
 */
export function drag(el: HTMLElement, { move, tap, hold }: { move: (up: number) => boolean; tap: (x: number, y: number) => void; hold: (x: number, y: number) => void }): () => void {
	let at = 0;
	/** The finger moved, or stopped a glide: its touch is no tap. */
	let dragged = false;
	let frame = 0;
	let resting: ReturnType<typeof setTimeout> | undefined;
	let held = false;
	/** Where the finger was, for its speed as it leaves. */
	let trail: { y: number; t: number }[] = [];

	const start = (e: TouchEvent) => {
		// Another finger, while one still holds.
		if (held) return;
		dragged = frame !== 0;
		cancelAnimationFrame(frame);
		frame = 0;
		const { clientX, clientY } = e.touches[0];
		at = clientY;
		trail = [{ y: at, t: e.timeStamp }];
		clearTimeout(resting);
		// A second finger is no hold.
		if (e.touches.length > 1) return;
		resting = setTimeout(() => {
			held = dragged = true;
			hold(clientX, clientY);
		}, HOLD);
	};
	const go = (e: TouchEvent) => {
		const y = e.touches[0].clientY;
		if (held || (!dragged && Math.abs(at - y) < 8)) return;
		clearTimeout(resting);
		dragged = true;
		move(at - y);
		at = y;
		trail = [...trail.filter((p) => e.timeStamp - p.t < 100), { y, t: e.timeStamp }];
	};
	const end = (e: TouchEvent) => {
		clearTimeout(resting);
		// Its click would go to what the hold opened, under the finger.
		if (held) {
			held = e.touches.length > 0;
			return e.preventDefault();
		}
		const first = trail.find((p) => e.timeStamp - p.t < 100);
		if (!dragged || !first || e.timeStamp <= first.t) return;
		let speed = (first.y - at) / (e.timeStamp - first.t);
		let last = performance.now();
		const step = (now: number) => {
			const next = glide(speed, Math.max(0, now - last));
			last = now;
			speed = next.speed;
			frame = move(next.moved) && Math.abs(speed) > 0.05 ? requestAnimationFrame(step) : 0;
		};
		if (Math.abs(speed) > 0.1) frame = requestAnimationFrame(step);
	};
	const cancel = () => {
		clearTimeout(resting);
		held = false;
	};
	const click = (e: MouseEvent) => {
		if (!dragged) tap(e.clientX, e.clientY);
		dragged = false;
	};
	const wheel = (e: WheelEvent) => {
		e.preventDefault();
		move(e.deltaY);
	};
	el.addEventListener('touchstart', start, { passive: true });
	el.addEventListener('touchmove', go, { passive: true });
	el.addEventListener('touchend', end);
	el.addEventListener('touchcancel', cancel);
	el.addEventListener('click', click);
	el.addEventListener('wheel', wheel, { passive: false });
	return () => {
		cancelAnimationFrame(frame);
		clearTimeout(resting);
		el.removeEventListener('touchstart', start);
		el.removeEventListener('touchmove', go);
		el.removeEventListener('touchend', end);
		el.removeEventListener('touchcancel', cancel);
		el.removeEventListener('click', click);
		el.removeEventListener('wheel', wheel);
	};
}
