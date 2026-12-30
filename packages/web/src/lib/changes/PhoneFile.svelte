<!--
	The open file on a phone, with the whole screen: its name leads back to the list, its diff scrolls, and the button at the
	foot goes on to the next one. Only this file is drawn. The walk is state.svelte.ts's.
-->
<script lang="ts">
	import { Icon, PhoneSheet, PhoneSwitch, phone } from '@anvil/design-system';
	import { QUIET_KINDS } from '#lib/appearance.ts';
	import { phoneAppearance, savePhoneAppearance } from '#lib/diff.svelte.ts';
	import TopBar from '#lib/shell/TopBar.svelte';
	import type { PrFile } from '../../client/anvil/v1/pr_pb.ts';
	import PhoneDiff from './PhoneDiff.svelte';
	import { anchor, type Changes } from './state.svelte.ts';

	let { changes, file }: { changes: Changes; file: PrFile } = $props();

	const viewed = $derived(changes.viewed(file.path));
	const noise = $derived(changes.noise(file.path));
	const [name, folder] = $derived([file.path.slice(file.path.lastIndexOf('/') + 1), file.path.slice(0, Math.max(0, file.path.lastIndexOf('/')))]);
	const about = $derived(
		[viewed && 'Viewed', file.status !== 'modified' && file.status, file.previousPath && `from ${file.previousPath}`, noise?.allHidden ? noise.label : noise?.stat, folder].filter(Boolean).join(' · ')
	);
	const last = $derived(changes.after?.label ?? 'done');
	const main = $derived(changes.next ? (viewed ? 'Next file' : 'Viewed, next file') : viewed ? last[0].toUpperCase() + last.slice(1) : `Viewed, ${last}`);

	let options = $state(false);
	function wrap() {
		phoneAppearance.wrap = !phoneAppearance.wrap;
		savePhoneAppearance();
	}
</script>

<TopBar sub="File {changes.at + 1} of {changes.order.length}" back={changes.back ?? changes.href()}>
	<button type="button" class="{phone.iconBtn} px-2 font-sans text-[14px] font-[550] aria-pressed:bg-muted" aria-label="Wrap long lines" aria-pressed={phoneAppearance.wrap} onclick={wrap}>Wrap</button>
	<button type="button" class={phone.iconBtn} aria-label="Diff options" aria-haspopup="dialog" onclick={() => (options = true)}><Icon name="filter" size={20} /></button>
</TopBar>

<div class="flex flex-none items-center border-b border-border bg-sidebar font-sans">
	<button type="button" class={phone.iconBtn} aria-label="Previous file" disabled={changes.at === 0} onclick={() => changes.step(-1)}><Icon name="chevron-left" size={20} /></button>
	<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- this page's own address, without its open file -->
	<a class="flex min-h-[52px] min-w-0 flex-1 items-center gap-2 active:bg-muted" href={changes.href()} aria-label="{name}: choose another file" data-testid="open-file" data-viewed={viewed}>
		<span class="min-w-0 flex-1">
			<b class="block truncate text-[15px] font-[600] leading-[1.35]">{name}</b>
			<span class="block truncate text-[12px] leading-[1.35] text-muted-foreground">{about}</span>
		</span>
		<span class="flex-none font-mono text-[12px]">
			<span class="text-[color:var(--color-success)]">+{noise?.stat ? noise.codeAdded : file.additions}</span>
			<span class="text-[color:var(--color-danger)]">−{noise?.stat ? noise.codeDeleted : file.deletions}</span>
		</span>
		<Icon name="menu" size={18} class="flex-none text-muted-foreground" />
	</a>
	<button type="button" class={phone.iconBtn} aria-label="Next file, without a mark" disabled={changes.at === changes.order.length - 1} onclick={() => changes.step(1)}><Icon name="chevron-right" size={20} /></button>
</div>

{#key file.path}
	<div class="min-h-0 flex-1 overflow-y-auto bg-[#22272e]" data-testid="diff-scroller" bind:this={changes.scroller}>
		<section id={anchor(file.path)} aria-label={file.path}><PhoneDiff prRef={changes.prRef} {file} commit={changes.commit?.sha ?? ''} moves={changes.moved} cameBack={changes.cameBack(file.path)} onjump={changes.jump} /></section>
	</div>
{/key}

<div class={phone.foot}>
	{#each changes.failed as t, i (i)}<p role="alert" class="pb-2 font-sans text-[14px] text-[var(--ds-danger)]">Viewed not saved: {t.error}</p>{/each}
	<div class="flex gap-2.5">
		{#if changes.undoes}<button type="button" class={phone.btn()} aria-label="Undo: {changes.undoes} not viewed after all" onclick={changes.undo}>Undo</button>{/if}
		<button type="button" class="{phone.btn('primary')} min-w-0 flex-1" onclick={changes.readNext}>{main}</button>
	</div>
</div>

<PhoneSheet title="Diff options" flush bind:open={options}>
	<div class={phone.fields}>
		<PhoneSwitch label="Viewed" help={name} checked={viewed} onchange={(on: boolean) => changes.mark(file.path, on)} />
		<!-- A commit's diff hides nothing. -->
		{#each changes.commit ? [] : QUIET_KINDS as k (k.key)}
			{@const covered = k.key === 'whitespace' && phoneAppearance.quiet.formatting}
			<PhoneSwitch
				label={k.label}
				help={covered ? 'Included in formatting' : undefined}
				checked={covered || phoneAppearance.quiet[k.key]}
				disabled={covered}
				onchange={(on: boolean) => {
					phoneAppearance.quiet[k.key] = on;
					savePhoneAppearance();
				}}
			/>
		{/each}
	</div>
</PhoneSheet>
