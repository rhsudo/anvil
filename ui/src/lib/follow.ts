// Which session the dock follows on its own (ui/src/lib/terminals.svelte.ts).

type Row = { id: string; purpose: string; running: boolean; goalId: string };

/** A verifier that just started: its id, to open in the dock in the foreground, as a group session opens when it
 * starts. New with its goal: a verifier's row is listed a moment before Anvil links it to its round, and so to its
 * goal. */
export function verifierToFollow(before: Row[], now: Row[]): string | undefined {
	return now.find((s) => s.purpose === 'verify' && s.running && s.goalId !== '' && !before.some((b) => b.id === s.id && b.goalId === s.goalId))?.id;
}
