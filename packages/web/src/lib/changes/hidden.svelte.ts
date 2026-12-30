// The list of everything the diff hides, for both layouts. Create it as its panel opens: it asks the server then, and again
// as what is hidden changes.
import { ConnectError } from '@connectrpc/connect';
import { pr } from '#lib/api.ts';
import type { Quiet } from '#lib/appearance.ts';
import { spotsIn } from '#lib/comments.svelte.ts';
import { openHidden, review, type Place, type PrRef } from '#lib/review.svelte.ts';
import type { GetHiddenResponse, PrFile } from '../../client/anvil/v1/pr_pb.ts';
import { keysOf, stillHidden, youRead, type HiddenRow } from './hidden.ts';

/** The diff a list is for. */
export interface HiddenOf {
	prRef: PrRef;
	files: PrFile[];
	/** The files whose hunks read before fold. */
	cameBack: string[];
	jump: (path: string, place?: Place) => unknown;
}

export class Hidden {
	readonly #of: () => HiddenOf & { quiet: Quiet };
	#answer = $state.raw<GetHiddenResponse>();
	loading = $state(true);
	error = $state('');
	readonly rows = $derived.by(() => stillHidden(this.#answer?.hidden ?? [], review.opened, (path) => ({ spots: spotsIn(path, true).split(' ').filter(Boolean), aim: review.aims[path] })));
	/** "You read 12 of 40 changed lines"; empty before the first answer. */
	readonly says = $derived.by(() => (this.#answer ? youRead(this.#answer.changed, this.rows) : ''));

	constructor(of: () => HiddenOf & { quiet: Quiet }) {
		this.#of = of;
		$effect(() => this.#ask());
	}

	#ask() {
		const { prRef, files, cameBack, quiet } = this.#of();
		// A mark or its undoing changes what was read; new files, everything.
		void [files, Object.values(review.answers)];
		let current = true;
		this.loading = true;
		pr.getHidden({ pr: prRef, quiet: { ...quiet }, cameBack })
			.then((r) => {
				if (current) [this.#answer, this.error] = [r, ''];
			})
			.catch((e) => {
				if (current) [this.#answer, this.error] = [undefined, ConnectError.from(e).rawMessage];
			})
			.finally(() => {
				if (current) this.loading = false;
			});
		return () => void (current = false);
	}

	/** Opens it in the diff and goes there. */
	readonly show = ({ path, changes }: HiddenRow) => {
		openHidden(path, changes.flatMap(keysOf));
		// A place in the file also unfolds a file marked Viewed.
		const line = changes[0].newStart || 1;
		void this.#of().jump(path, { side: 'after', line, end: line });
	};
}

/** "L5–9 · 2 lines": where it is and how much. */
export const aboutRow = (r: HiddenRow) => [r.label, r.at, r.lines && `${r.lines.toLocaleString()} ${r.lines === 1 ? 'line' : 'lines'}`].filter(Boolean).join(' · ');
