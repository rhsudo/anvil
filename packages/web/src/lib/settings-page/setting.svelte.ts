// A setting's field for both layouts: what it shows, and its save (machine.ts), through `ChangeSetting`.
import { create, type MessageInitShape } from '@bufbuild/protobuf';
import { createActor } from 'xstate';
import { settings } from '#lib/api.ts';
import { SettingsSchema, type ChangeSettingRequestSchema, type Settings } from '../../client/anvil/v1/settings_pb.ts';
import { same, settingMachine, type Answer } from './machine.ts';

type Change = NonNullable<MessageInitShape<typeof ChangeSettingRequestSchema>['change']>;

interface Options<T> {
	/** Its value among the stored settings. */
	read: (s: Settings) => T;
	/** The call's change that stores `value`; what it throws refuses the value. */
	change: (value: T, was: T) => Change;
	/** A switch or a pick: it saves at once, and goes back when it is refused. */
	picked?: boolean;
	/** After each answer. */
	after?: () => void;
}

/** What the page says of its saves, for a screen reader and for the field that went out of view. */
export class Saves {
	#running = $state(0);
	#last = $state('');
	readonly line = $derived(this.#running ? 'Saving…' : this.#last);

	async track(call: () => Promise<Answer>): Promise<Answer> {
		this.#running++;
		try {
			const answer = await call();
			this.#last = answer.kind === 'saved' ? 'Saved' : answer.kind === 'refused' ? `Not saved: ${answer.why}` : ELSEWHERE;
			return answer;
		} catch (e) {
			this.#last = `Not saved: ${e instanceof Error ? e.message : String(e)}`;
			throw e;
		} finally {
			this.#running--;
		}
	}

	clear() {
		this.#last = '';
	}
}

const ELSEWHERE = 'Not saved: changed elsewhere meanwhile. This is what is stored now.';

export class Setting<T> {
	#saves: Saves;
	#options: Options<T>;
	#actor;
	#at;

	constructor(saves: Saves, options: Options<T>) {
		this.#saves = saves;
		this.#options = options;
		this.#actor = createActor(settingMachine, {
			input: {
				// What an Anvil with nothing stored has, until the stored settings load.
				value: options.read(create(SettingsSchema)),
				picked: !!options.picked,
				send: (value, was) => saves.track(() => this.#send(value as T, was as T))
			}
		});
		this.#at = $state.raw(this.#actor.getSnapshot());
		this.#actor.subscribe((s) => (this.#at = s));
		this.#actor.start();
	}

	get value() {
		return this.#at.context.value as T;
	}
	set value(value: T) {
		// A number field hands its input over as a number, or as null when it is empty.
		const typed = typeof this.stored === 'string' ? String(value ?? '') : value;
		this.#actor.send({ type: 'EDIT', value: typed });
	}
	get stored() {
		return this.#at.context.stored as T;
	}
	/** Why it isn't saved. */
	get error() {
		if (this.#at.matches('elsewhere')) return ELSEWHERE;
		return this.#at.context.error && `Not saved: ${this.#at.context.error}`;
	}
	/** Its save, beside the field. */
	get note() {
		return this.#at.matches('saving') ? 'Saving…' : this.#at.matches('saved') ? 'Saved' : '';
	}

	load(s: Settings) {
		this.#actor.send({ type: 'LOAD', value: this.#options.read(s) });
	}
	/** Saves it when it changed: on leaving a field or Enter, or as a switch or a pick changes. */
	commit = () => {
		if (same(this.value, this.stored)) this.#saves.clear();
		this.#actor.send({ type: 'COMMIT' });
	};
	pick(value: T) {
		this.value = value;
		this.commit();
	}
	reset() {
		this.#actor.send({ type: 'RESET' });
	}

	async #send(value: T, was: T): Promise<Answer> {
		const { read, change, after } = this.#options;
		try {
			const { outcome } = await settings.changeSetting({ change: change(value, was) });
			switch (outcome.case) {
				case 'saved':
					return { kind: 'saved', value: read(outcome.value) };
				case 'refused':
					return { kind: 'refused', why: outcome.value };
				case 'agentsChanged':
					return { kind: 'elsewhere', value: read(create(SettingsSchema, { agents: outcome.value })) };
				default:
					throw new Error('Anvil gave no answer.');
			}
		} finally {
			after?.();
		}
	}
}

/** A number as typed. Empty is `empty`; where empty means nothing, it is refused. */
export function whole(typed: string, empty?: number): number {
	if (typed.trim() === '' && empty !== undefined) return empty;
	if (!/^\d+$/.test(typed.trim())) throw new Error('Type a whole number, 0 or more.');
	return Number(typed);
}
