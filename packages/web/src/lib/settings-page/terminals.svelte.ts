// Settings › Terminals: the commands sessions start, the agents that take queued work with the point of contact, and
// revoking agents' access.
import { ConnectError } from '@connectrpc/connect';
import { terminal } from '#lib/api.ts';
import { AgentKind } from '../../client/anvil/v1/settings_pb.ts';
import { Setting, type Saves } from './setting.svelte.ts';

export const LOSES_ACCESS = "Every running agent loses Anvil's tools until you restart it.";

export const cliOptions = [
	{ value: String(AgentKind.CLAUDE), label: 'Claude Code' },
	{ value: String(AgentKind.PI), label: 'pi' }
];
export const contactOptions = [{ value: String(AgentKind.UNSPECIFIED), label: 'None: I answer' }, ...cliOptions];

/** An empty model is the CLI's default. */
interface Agent {
	kind: AgentKind;
	model: string;
}
interface Agents {
	agents: Agent[];
	/** The repository session that answers in the reader's place (UNSPECIFIED: none). */
	contact: AgentKind;
	contactDecides: boolean;
	contactMerges: boolean;
}

export class Terminals {
	readonly claudeCommand: Setting<string>;
	readonly piCommand: Setting<string>;
	/** Saved as one, over the list it was shown: a list changed elsewhere meanwhile shows instead. */
	readonly agents: Setting<Agents>;
	readonly settings;

	constructor(saves: Saves) {
		this.claudeCommand = new Setting(saves, { read: (s) => s.terminals?.claudeCommand ?? '', change: (value) => ({ case: 'claudeCommand', value }) });
		this.piCommand = new Setting(saves, { read: (s) => s.terminals?.piCommand ?? '', change: (value) => ({ case: 'piCommand', value }) });
		this.agents = new Setting<Agents>(saves, {
			read: ({ agents: a }) => ({
				agents: (a?.agents ?? []).map(({ kind, model }) => ({ kind, model })),
				contact: a?.contact ?? AgentKind.UNSPECIFIED,
				contactDecides: a?.contactDecides ?? false,
				contactMerges: a?.contactMerges ?? false
			}),
			change: (agents, was) => ({ case: 'agents', value: { agents, was } })
		});
		this.settings = [this.claudeCommand, this.piCommand, this.agents];
	}

	/** The agents that take queued work, in turn. */
	get list() {
		return this.agents.value.agents;
	}
	#with = (i: number, change: Partial<Agent>) => ({ ...this.agents.value, agents: this.list.map((a, j) => (j === i ? { ...a, ...change } : a)) });
	/** Typed: saved on leaving its field. */
	typeModel = (i: number, model: string) => (this.agents.value = this.#with(i, { model }));
	pickModel = (i: number, model: string) => this.agents.pick(this.#with(i, { model }));
	pickCli = (i: number, kind: AgentKind) => this.agents.pick(this.#with(i, { kind }));
	add = () => this.agents.pick({ ...this.agents.value, agents: [...this.list, { kind: AgentKind.CLAUDE, model: '' }] });
	remove = (i: number) => this.agents.pick({ ...this.agents.value, agents: this.list.filter((_, j) => j !== i) });
	move(i: number, by: number) {
		const agents = [...this.list];
		[agents[i], agents[i + by]] = [agents[i + by], agents[i]];
		this.agents.pick({ ...this.agents.value, agents });
	}

	/** None turns both switches off with it: picking a CLI again starts from off. */
	setContact(contact: AgentKind) {
		const on = contact !== AgentKind.UNSPECIFIED;
		const { contactDecides, contactMerges } = this.agents.value;
		this.agents.pick({ ...this.agents.value, contact, contactDecides: on && contactDecides, contactMerges: on && contactMerges });
	}
	/** Merging goes off with deciding. */
	setDecides = (contactDecides: boolean) => this.agents.pick({ ...this.agents.value, contactDecides, contactMerges: contactDecides && this.agents.value.contactMerges });
	setMerges = (contactMerges: boolean) => this.agents.pick({ ...this.agents.value, contactMerges });

	revokeBusy = $state(false);
	revokeMessage = $state('');
	revoke = async () => {
		if (!confirm(`Revoke agents' access? ${LOSES_ACCESS}`)) return;
		this.revokeBusy = true;
		try {
			await terminal.revokeAgentAccess({});
			this.revokeMessage = 'Revoked. Restart an agent to give it access again.';
		} catch (e) {
			this.revokeMessage = `Not revoked: ${ConnectError.from(e).rawMessage}`;
		} finally {
			this.revokeBusy = false;
		}
	};
}
