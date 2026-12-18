import type { Exploration } from '../../client/anvil/v1/guide_pb.ts';

/** Ported from the donor's lib/diagram-exploration.ts `diagramFocus`: focus only the explicit, immediate
 * relationships; never imply transitive execution. */
export function diagramFocus(exploration: Pick<Exploration, 'entities' | 'relationships'>, selected: string | null): string[] {
	if (!selected) return [];
	const relationship = exploration.relationships.find((r) => r.id === selected);
	if (relationship) return [relationship.id, relationship.from, relationship.to];
	if (!exploration.entities.some((e) => e.id === selected)) return [];
	return [
		...new Set([selected, ...exploration.relationships.filter((r) => r.from === selected || r.to === selected).flatMap((r) => [r.id, r.from, r.to])])
	];
}
