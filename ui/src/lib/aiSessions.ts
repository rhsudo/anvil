import { short } from './duration.ts';

type Session = { id: string; kind: string; purpose: string; state: string; running: boolean; startedAt: string; goalId: string };

/** How the status bar stops a running AI session: a verifier's round, a purpose session paused (it resumes in the same
 * conversation), an ordinary agent session stopped. */
export type Stop = 'verify' | 'pause' | 'stop';

/** Every running AI session (an agent CLI, not a shell), newest first as listed, each with how long it has run at
 * `now` and how it is stopped (`undefined`: it can't be from here, e.g. it is restarting after a crash). */
export function aiSessions<S extends Session>(list: S[], now: number): { s: S; elapsed: string; stop?: Stop }[] {
	return list
		.filter((s) => s.running && s.kind !== 'shell')
		.map((s) => ({
			s,
			elapsed: short(now - Date.parse(s.startedAt)),
			stop: s.purpose === 'verify' && s.goalId ? 'verify' : s.state === 'running' ? 'pause' : s.state ? undefined : 'stop'
		}));
}
