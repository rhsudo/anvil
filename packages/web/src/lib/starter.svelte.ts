// The agent a start form starts, for every form: it opens on the repository's default agent and its model (chosen on the
// Work queue page), else on Claude Code, until the reader picks another.
import { AgentKind } from '../client/anvil/v1/settings_pb.ts';
import type { AgentLike } from './agents.ts';
import { agentChoices } from './ai.svelte.ts';
import { settings } from './api.ts';

export type Cli = 'claude' | 'pi';

/** Create it as a component starts; `cwd` is a folder of the repository, or empty while none is known. */
export class Starter {
	/** The repository's default agent. */
	preset = $state<AgentLike>();
	/** What the reader picked here; the rest is the default agent's. */
	picks = $state<{ cli?: Cli; piModel?: string }>({});

	constructor(cwd: () => string) {
		const at = $derived(cwd());
		$effect(() => {
			this.preset = undefined;
			if (!at) return;
			let over = false;
			// With no answer the form stays on Claude Code, and says so.
			void settings.getRepoAgent({ cwd: at }).then(
				(r) => over || (this.preset = r.agent),
				() => {}
			);
			return () => (over = true);
		});
	}

	get cli() {
		return this.picks.cli ?? (this.preset?.kind === AgentKind.PI ? 'pi' : 'claude');
	}
	set cli(cli: Cli) {
		this.picks.cli = cli;
	}
	/** pi's model; empty is its default. */
	get piModel() {
		return this.picks.piModel ?? (this.preset?.kind === AgentKind.PI ? this.preset.model : '');
	}
	set piModel(model: string) {
		this.picks.piModel = model;
	}
	/** Claude Code's model: the default agent's when that is Claude Code, else its own default. The forms offer no other. */
	readonly claudeModel = $derived(this.preset?.kind === AgentKind.CLAUDE ? this.preset.model : '');

	/** The model `cli` starts with. */
	model = (cli: Cli = this.cli) => (cli === 'pi' ? this.piModel : this.claudeModel);
	/** The name on a start button; pi's model has its own field. */
	label = (cli: Cli = this.cli) => (cli === 'pi' ? 'pi' : `Claude Code${this.claudeModel && ` · ${this.claudeModel}`}`);

	/** The phone's one list: every agent, pi once for each model. */
	readonly choices = $derived(agentChoices(this.piModel, this.claudeModel));
	get choice() {
		return this.cli === 'pi' ? `pi ${this.piModel}` : this.cli;
	}
	set choice(value: string) {
		this.picks = value.startsWith('pi ') ? { cli: 'pi', piModel: value.slice(3) } : { ...this.picks, cli: 'claude' };
	}
}
