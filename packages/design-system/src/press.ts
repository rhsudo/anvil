// A button that starts work shows it. `press` wraps its action, for a button's `onclick` or a form's `onsubmit`: the
// pressed button (a form's: the one that sent it) spins, says it is busy and takes no second press until the action's
// promise ends, whichever way. The ring is theme.css's `[data-working]`.
//
//   onclick={press(() => view.queue())}
//   onsubmit={press(() => view.save())}
//
// The action ends when the page shows its result, not when the server answers. It shows its own failure.
export function press(action: (event: Event) => Promise<unknown>) {
	return async (event: Event) => {
		if (event.type === 'submit') event.preventDefault();
		const from = event.currentTarget as HTMLElement;
		// A form sent by Enter in a field names its submit button too.
		const button = (event as SubmitEvent).submitter ?? from;
		if ('working' in from.dataset || 'working' in button.dataset) return;
		const all = [from, button];
		for (const e of all) e.dataset.working = '';
		button.setAttribute('aria-busy', 'true');
		button.setAttribute('aria-disabled', 'true');
		try {
			await action(event);
		} finally {
			for (const e of all) delete e.dataset.working;
			button.removeAttribute('aria-busy');
			button.removeAttribute('aria-disabled');
		}
	};
}
