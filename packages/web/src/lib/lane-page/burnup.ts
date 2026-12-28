// A lane's burnup as lines in a frame: scope and done per UTC day, today, and a projection to the expected finish. Every
// number is Anvil's (anvil_core::lanes); this only places it.
import type { BurnupDay, LaneProgress } from '../../client/anvil/v1/issue_pb.ts';

export const PAD = 8;
const DAY = 86_400_000;

export const day = (ms: bigint) => new Date(Number(ms)).toLocaleDateString();
/** The burnup's days are UTC. */
export const utcDay = (ms: bigint | number) => new Date(Number(ms)).toLocaleDateString(undefined, { timeZone: 'UTC' });

/** In a frame `width` by `height`: x from the first day to the later of now and the finish, y from 0 to the largest scope. */
export function burnup(p: Pick<LaneProgress, 'burnup' | 'finishMs'> | undefined, now: number, width: number, height: number) {
	const days = p?.burnup ?? [];
	if (!p || !days.length) return undefined;
	const x0 = Number(days[0].dayMs);
	const x1 = Math.max(now, Number(p.finishMs), x0 + DAY);
	const top = Math.max(1, ...days.map((d) => d.scope));
	const x = (ms: number) => PAD + ((ms - x0) / (x1 - x0)) * (width - 2 * PAD);
	const y = (n: number) => height - PAD - (n / top) * (height - 2 * PAD);
	const line = (f: (d: BurnupDay) => number) => days.map((d) => `${x(Number(d.dayMs))},${y(f(d))}`).join(' ');
	const last = days[days.length - 1];
	return {
		scope: line((d) => d.scope),
		done: line((d) => d.done),
		today: x(now),
		projection: p.finishMs ? { x1: x(now), y1: y(last.done), x2: x(Number(p.finishMs)), y2: y(last.scope) } : undefined,
		slots: days.map((d) => ({ d, x: x(Number(d.dayMs)), w: Math.max(2, x(Number(d.dayMs) + DAY) - x(Number(d.dayMs))) }))
	};
}

/** The day drawn nearest to `x`: a finger is wider than a day. */
export const nearestDay = <S extends { x: number }>(slots: S[], x: number): S | undefined => slots.reduce<S | undefined>((best, s) => (best && Math.abs(best.x - x) <= Math.abs(s.x - x) ? best : s), undefined);
