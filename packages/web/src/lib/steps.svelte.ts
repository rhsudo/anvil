// The reader's ticks on a group's steps; Anvil decides what a tick does.
import { ConnectError } from '@connectrpc/connect';
import { goal } from './api.ts';

export class StepTicks {
	error = $state('');
	busy = $state(false);
	/** The step being ticked past its verify, and the reader's reason. */
	past = $state<string>();
	reason = $state('');
	readonly #goalId: () => string;
	readonly #ticked?: () => void;

	constructor(goalId: () => string, ticked?: () => void) {
		this.#goalId = goalId;
		this.#ticked = ticked;
	}

	tick = async (stepId: string, reason = '') => {
		this.busy = true;
		this.error = '';
		try {
			await goal.tickStep({ goalId: this.#goalId(), stepId, reason });
			this.stop();
			this.#ticked?.();
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
		} finally {
			this.busy = false;
		}
	};

	/** Leaves the reason. */
	stop = () => {
		this.past = undefined;
		this.reason = '';
	};
}
