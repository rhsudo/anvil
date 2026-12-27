// Whether AI is on: pi's models and why it can't run (ListModels only reads models.json, so loading it does no model
// work: invariant 6). Re-read on every mount that shows it, so it is never stale.
import { agent } from './api.ts';
import type { Model } from '../client/anvil/v1/agent_pb.ts';

export const ai = $state<{ models: Model[]; unavailable: string; loaded: boolean }>({ models: [], unavailable: '', loaded: false });

export async function loadAi() {
	try {
		const r = await agent.listModels({});
		ai.models = r.models;
		ai.unavailable = r.unavailable;
	} catch (e) {
		ai.models = [];
		ai.unavailable = (e as Error).message;
	}
	ai.loaded = true;
}

/** pi's default (an empty value), then its models. A `kept` one that pi no longer lists stays, as it is what would run. */
export const piModels = (kept: string) => [
	{ value: '', label: "pi's default" },
	...(kept && !ai.models.some((m) => m.id === kept) ? [{ value: kept, label: kept }] : []),
	...ai.models.map((m) => ({ value: m.id, label: m.id }))
];

/** AI is off: known, and pi can't run. */
export const aiOff = () => ai.loaded && !!ai.unavailable;
