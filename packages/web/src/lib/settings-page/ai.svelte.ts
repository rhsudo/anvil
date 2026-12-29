// Settings › AI, Pair and Briefings: which model each runs, saved with its thinking level, and their limits.
import { ai } from '#lib/ai.svelte.ts';
import { AgentKind, type Ai as Model } from '../../client/anvil/v1/settings_pb.ts';
import { Setting, whole, type Saves } from './setting.svelte.ts';

interface Pick {
	model: string;
	thinking: string;
}
const read = (m?: Pick | Model): Pick => ({ model: m?.model ?? '', thinking: m?.thinking ?? '' });
export const levelsOf = (model: string) => ai.models.find((m) => m.id === model)?.thinking ?? [];
/** A level the model lacks isn't sent. With no levels known (pi unavailable, or the model gone), the stored one is kept. */
const fitting = ({ model, thinking }: Pick, levels = levelsOf(model)): Pick => ({ model, thinking: !levels.length || levels.includes(thinking) ? thinking : '' });

/** A model select's options: the empty default, a stored model pi no longer lists (kept as it is rather than turning
 * into the default on the next save), then pi's models. */
export function modelOptions(empty: string, current: string) {
	const gone = current && ai.models.length && !ai.models.some((m) => m.id === current);
	return [
		{ value: '', label: empty },
		...(gone ? [{ value: current, label: `${current} · not in models.json` }] : []),
		...ai.models.map((m) => ({ value: m.id, label: `${m.name} · ${m.id}` }))
	];
}
export const levelOptions = (levels: string[], empty = 'Lowest') => [{ value: '', label: empty }, ...levels.map((l) => ({ value: l, label: l }))];

export class Ai {
	readonly model: Setting<Pick>;
	readonly modelCalls: Setting<string>;
	readonly reviewMinutes: Setting<string>;
	readonly stallMinutes: Setting<string>;
	/** The CLI and model a group's review session runs. */
	readonly reviewSession: Setting<{ kind: AgentKind; model: string }>;
	readonly settings;

	constructor(saves: Saves) {
		this.model = new Setting(saves, { picked: true, read: (s) => read(s.ai), change: (v) => ({ case: 'ai', value: fitting(v) }) });
		// Emptied, each of the three is its default again.
		this.modelCalls = new Setting(saves, { read: (s) => String(s.modelCalls?.atOnce || 1), change: (n) => ({ case: 'modelCalls', value: whole(n, 0) }) });
		this.reviewMinutes = new Setting(saves, { read: (s) => String(s.reviewLimit?.minutes || 120), change: (n) => ({ case: 'reviewMinutes', value: whole(n, 0) }) });
		this.stallMinutes = new Setting(saves, { read: (s) => String(s.stallLimit?.minutes || 5), change: (n) => ({ case: 'stallMinutes', value: whole(n, 0) }) });
		this.reviewSession = new Setting<{ kind: AgentKind; model: string }>(saves, {
			read: (s) => ({ kind: s.reviewSession?.kind || AgentKind.PI, model: s.reviewSession?.model ?? '' }),
			change: (value) => ({ case: 'reviewSession', value })
		});
		this.settings = [this.model, this.modelCalls, this.reviewMinutes, this.stallMinutes, this.reviewSession];
	}
}

/** Its own model and thinking (empty uses Settings › AI's) and per-answer budgets. */
export class Pair {
	readonly model: Setting<Pick>;
	readonly searches: Setting<string>;
	readonly fetches: Setting<string>;
	readonly settings;
	#ai: Ai;

	constructor(saves: Saves, ai: Ai) {
		this.#ai = ai;
		this.model = new Setting(saves, { picked: true, read: (s) => read(s.pair), change: (v) => ({ case: 'pair', value: fitting(v, this.levels(v.model)) }) });
		this.searches = new Setting(saves, { read: (s) => String(s.pair?.maxSearches ?? 3), change: (n) => ({ case: 'pairSearches', value: whole(n) }) });
		this.fetches = new Setting(saves, { read: (s) => String(s.pair?.maxFetches ?? 3), change: (n) => ({ case: 'pairFetches', value: whole(n) }) });
		this.settings = [this.model, this.searches, this.fetches];
	}

	levels = (model = this.model.value.model) => levelsOf(model || this.#ai.model.value.model);
}

/** An empty model uses the AI model with thinking off. */
export class Briefings {
	readonly model: Setting<Pick>;
	readonly settings;

	constructor(saves: Saves) {
		this.model = new Setting(saves, { picked: true, read: (s) => read(s.briefings), change: (v) => ({ case: 'briefings', value: fitting(v) }) });
		this.settings = [this.model];
	}
}
