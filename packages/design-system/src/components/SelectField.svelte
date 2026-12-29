<script lang="ts">
	// A select drawn in the theme, not the OS list: a combobox button and a listbox popover. The keys a native select
	// has: arrows open and move, Enter or Space chooses, Escape closes, Home/End, and a letter jumps to an option.
	import { untrack } from 'svelte';
	import { menu, menuCaption, select, selectOption } from '../classes.ts';
	import Field from './Field.svelte';
	import Icon from './Icon.svelte';

	let {
		value = $bindable(''),
		label,
		options,
		help,
		error,
		note,
		disabled = false,
		id,
		ariaLabel,
		layout = 'stacked',
		compact = false,
		quiet = false,
		onchange
	}: {
		value?: string;
		label?: string;
		/** `group` heads a run of options with a caption (as an optgroup); `title` is the option's tooltip; a `disabled` one shows but can't be chosen. */
		options: { value: string; label: string; group?: string; title?: string; disabled?: boolean }[];
		help?: string;
		error?: string;
		/** What its save does now ("Saving…", "Saved"), under the control. */
		note?: string;
		disabled?: boolean;
		id?: string;
		ariaLabel?: string;
		layout?: 'stacked' | 'row';
		/** 26px tall, for a toolbar. */
		compact?: boolean;
		/** No border until hovered, as a property's value in a side panel. */
		quiet?: boolean;
		onchange?: (value: string) => void;
	} = $props();

	// Every label needs a target: a caller's id, or one unique to this field (a name is not unique on a page).
	const fallbackId = $props.id();
	const inputId = $derived(id ?? fallbackId);
	const listId = $derived(`${inputId}-list`);

	let open = $state(false);
	let active = $state(0);
	let button = $state<HTMLButtonElement>();
	let list = $state<HTMLDivElement>();
	let position = $state({ top: 0, left: 0, width: 0 });
	// Where the field was when the list opened: the list is placed from it.
	let anchor = { top: 0, left: 0 };

	const current = $derived(options.find((option) => option.value === value));

	function show() {
		if (disabled || !button) return;
		const rect = button.getBoundingClientRect();
		anchor = { top: rect.top, left: rect.left };
		const below = window.innerHeight - rect.bottom;
		const groups = new Set(options.map((option) => option.group).filter(Boolean)).size;
		const height = Math.min(options.length * 30 + groups * 24 + 8, 280);
		position = { top: below < height + 8 ? Math.max(8, rect.top - height - 2) : rect.bottom + 2, left: rect.left, width: rect.width };
		active = Math.max(0, options.findIndex((option) => option.value === value));
		open = true;
	}

	function choose(index: number) {
		const option = options[index];
		open = false;
		button?.focus();
		if (!option || option.disabled || option.value === value) return;
		value = option.value;
		onchange?.(option.value);
	}

	function keydown(event: KeyboardEvent) {
		const last = options.length - 1;
		if (!open) {
			if (['ArrowDown', 'ArrowUp', 'Enter', ' '].includes(event.key)) {
				event.preventDefault();
				show();
			}
			return;
		}
		const moves: Record<string, number> = { ArrowDown: Math.min(active + 1, last), ArrowUp: Math.max(active - 1, 0), Home: 0, End: last };
		if (event.key in moves) {
			event.preventDefault();
			active = moves[event.key];
		} else if (event.key === 'Enter' || event.key === ' ') {
			event.preventDefault();
			choose(active);
		} else if (event.key === 'Escape' || event.key === 'Tab') {
			if (event.key === 'Escape') event.preventDefault();
			open = false;
		} else if (event.key.length === 1) {
			const next = options.findIndex((option) => option.label.toLowerCase().startsWith(event.key.toLowerCase()));
			if (next >= 0) active = next;
		}
	}

	// The list is at least as wide as the field and may be wider: one that would run past the window's right edge
	// lines up with the field's right edge instead (a field at the right of the screen).
	$effect(() => {
		if (!open || !list || !button) return;
		const rect = button.getBoundingClientRect();
		const width = list.offsetWidth;
		// Untracked: this effect writes the position, so reading it here would run it again.
		if (rect.left + width > window.innerWidth - 8) position = { ...untrack(() => position), left: Math.max(8, rect.right - width) };
	});

	$effect(() => {
		if (!open) return;
		list?.querySelector(`#${CSS.escape(`${listId}-${active}`)}`)?.scrollIntoView({ block: 'nearest' });
	});

	$effect(() => {
		if (!open) return;
		const away = (event: Event) => {
			if (!button?.contains(event.target as Node) && !list?.contains(event.target as Node)) open = false;
		};
		const close = () => (open = false);
		// A scroll that moved the field leaves the list floating away from it. The list scrolling its own options does not,
		// nor a scroll that ended before the list opened (its event can arrive a frame later).
		const scrolled = (event: Event) => {
			if (list?.contains(event.target as Node)) return;
			const rect = button?.getBoundingClientRect();
			if (!rect || rect.top !== anchor.top || rect.left !== anchor.left) open = false;
		};
		document.addEventListener('pointerdown', away);
		window.addEventListener('resize', close);
		window.addEventListener('scroll', scrolled, true);
		return () => {
			document.removeEventListener('pointerdown', away);
			window.removeEventListener('resize', close);
			window.removeEventListener('scroll', scrolled, true);
		};
	});
</script>

<Field id={inputId} {label} {help} {error} {note} {layout}>
	<button
		bind:this={button}
		id={inputId}
		type="button"
		class="{select} {compact ? 'h-[26px]' : ''} {quiet ? '-ml-[11px] h-8 w-[calc(100%+11px)] border-transparent bg-transparent hover:bg-accent' : ''}"
		title={current?.title}
		role="combobox"
		aria-haspopup="listbox"
		aria-expanded={open}
		aria-controls={listId}
		aria-activedescendant={open ? `${listId}-${active}` : undefined}
		aria-label={ariaLabel}
		aria-invalid={error ? 'true' : undefined}
		{disabled}
		onclick={() => (open ? (open = false) : show())}
		onkeydown={keydown}
	>
		<span class="min-w-0 flex-1 truncate text-left">{current?.label ?? ''}</span>
		<Icon name="chevron-down" size={13} class="text-muted-foreground transition-transform duration-[var(--ds-motion)] {open ? 'rotate-180' : ''}" />
	</button>
</Field>

{#if open}
	<div
		bind:this={list}
		id={listId}
		class="{menu} max-h-[280px] overflow-y-auto"
		role="listbox"
		aria-label={label ?? ariaLabel}
		style:top="{position.top}px"
		style:left="{position.left}px"
		style:min-width="{position.width}px"
	>
		{#each options as option, index (option.value)}
			{#if option.group && option.group !== options[index - 1]?.group}<div class={menuCaption} role="presentation">{option.group}</div>{/if}
			<div
				title={option.title}
				aria-disabled={option.disabled || undefined}
				id="{listId}-{index}"
				class="{selectOption} aria-disabled:cursor-default aria-disabled:opacity-45"
				role="option"
				aria-selected={option.value === value}
				data-active={index === active || undefined}
				tabindex="-1"
				onpointerenter={() => (active = index)}
				onclick={() => choose(index)}
				onkeydown={keydown}
			>
				<!-- `truncate` clips at the line box, which `leading-none` makes the letters' height: pad it so descenders show, with no change to the row. -->
				<span class="-my-0.5 min-w-0 flex-1 truncate py-0.5">{option.label}</span>
				{#if option.value === value}<Icon name="check" size={13} class="text-primary" />{/if}
			</div>
		{/each}
	</div>
{/if}
