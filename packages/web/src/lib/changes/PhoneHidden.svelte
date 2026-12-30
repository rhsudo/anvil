<!-- On a phone: how much the diff hides, each switch, and what is hidden, with Show. In a sheet; `done` closes it. -->
<script lang="ts">
	import { phone, PhoneSwitch } from '@anvil/design-system';
	import { hides, LEVELS, levelOf, QUIET_KINDS } from '#lib/appearance.ts';
	import { phoneAppearance, savePhoneAppearance } from '#lib/diff.svelte.ts';
	import { aboutRow, Hidden, type HiddenOf } from './hidden.svelte.ts';

	let { of, done }: { of: HiddenOf; done: () => void } = $props();
	const hidden = new Hidden(() => ({ ...of, quiet: phoneAppearance.quiet }));
	const level = $derived(levelOf(phoneAppearance.quiet));
</script>

<div class="px-4 py-3">
	<p class={phone.fieldLabel}>How much to hide</p>
	<div class="{phone.btns} mt-2" role="group" aria-label="How much to hide">
		{#each LEVELS as l (l.id)}
			<button
				type="button"
				class="{phone.btn('default', true)} aria-pressed:bg-muted"
				aria-pressed={level.id === l.id}
				onclick={() => {
					phoneAppearance.quiet = { ...l.quiet };
					savePhoneAppearance();
				}}>{l.label}</button
			>
		{/each}
	</div>
	<p class={phone.fieldHelp}>{level.label}: {level.says}</p>
</div>
<div class={phone.fields}>
	{#each QUIET_KINDS as k (k.key)}
		{@const covered = k.key === 'whitespace' && phoneAppearance.quiet.formatting}
		<PhoneSwitch
			label={k.label}
			help={covered ? 'Included in formatting' : undefined}
			checked={hides(phoneAppearance.quiet, k.key)}
			disabled={covered}
			onchange={(on: boolean) => {
				phoneAppearance.quiet[k.key] = on;
				savePhoneAppearance();
			}}
		/>
	{/each}
</div>
<div data-testid="hidden-list" aria-busy={hidden.loading}>
	{#if hidden.error}
		<p role="alert" class="px-4 py-3 text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{hidden.error}</p>
	{:else}
		<p class="px-4 pt-4 pb-2 font-[550] tabular-nums" role="status">{hidden.says || 'Loading…'}</p>
	{/if}
	{#if hidden.rows.length}
		<ul aria-label="Hidden changes">
			{#each hidden.rows as r (r.path + r.changes[0].key)}
				<li class={phone.row()}>
					<span class={phone.rowText}>
						<span class="block font-[550] leading-[1.35] [overflow-wrap:anywhere]">{r.path}</span>
						<span class="{phone.rowSub} tabular-nums">{aboutRow(r)}</span>
					</span>
					<button
						type="button"
						class={phone.btn('default', true)}
						aria-label="Show {aboutRow(r)} in {r.path}"
						onclick={() => {
							done();
							hidden.show(r);
						}}>Show</button
					>
				</li>
			{/each}
		</ul>
	{:else if hidden.says}
		<p class="px-4 pb-4 text-muted-foreground">Nothing is hidden.</p>
	{/if}
</div>
