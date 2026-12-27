<!--
	What can be done to a pull request, on a phone: the merge at the foot of Summary, the menu with every other action and
	why one cannot run now, and the sheets that ask before a merge or a close. Its behaviour is actions.svelte.ts's.
-->
<script lang="ts">
	import { PhoneRow, PhoneSelect, PhoneSheet, PhoneSwitch, PhoneTextField, phone } from '@anvil/design-system';
	import type { PrView } from './state.svelte.ts';

	let {
		view,
		foot,
		menu = $bindable(false)
	}: {
		view: PrView;
		/** The merge has its place under the page; without it, the menu has it too. */
		foot: boolean;
		menu?: boolean;
	} = $props();

	const { people, p } = $derived(view);
	const does = $derived(view.actions);
	const form = $derived(does.merge);
	const allowed = $derived(people.actions);

	/** The foot's action: cancel a scheduled merge, else the merge that can be asked for now. */
	const main = $derived(['cancel-auto-merge', 'auto-merge', 'merge'].map((id) => does.listed.find((a) => a.id === id)).find((a) => a));
	const rest = $derived(does.listed.filter((a) => !foot || a.id !== main?.id));

	/** Those that open a sheet say so with "…". */
	const words = (a: { id: string; label: string }) => (a.id === 'close' ? 'Close without merging…' : a.id === 'merge' || a.id === 'auto-merge' ? `${a.label}…` : a.label);
	async function choose(id: string) {
		if (people.busy) return;
		if (id === 'close' || id === 'merge' || id === 'auto-merge') menu = false;
		await does.act(id);
		// Refused: the menu stays, and says why.
		if (!does.error) menu = false;
	}
	const s = (n: number, one: string) => `${n} ${one}${n === 1 ? '' : 's'}`;

	const alert = 'text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]';
</script>

{#if foot && main}
	{@const failed = form.open ? '' : form.error || (menu || does.closing ? '' : does.error)}
	<div class={phone.foot} data-testid="merge-foot">
		{#if failed}<p role="alert" class="{alert} pb-2 font-sans">{failed}</p>{/if}
		{#if main.why}<p class="pb-2 font-sans text-[14px] text-muted-foreground">{main.why}</p>{/if}
		<button type="button" class="{phone.btn(main.id === 'cancel-auto-merge' ? 'default' : 'primary')} w-full" disabled={!!main.why || !!people.busy} onclick={() => does.act(main.id)}>{words(main)}</button>
	</div>
{/if}

<PhoneSheet title="Pull request" flush bind:open={menu}>
	{#if does.error}<p role="alert" class="{alert} px-4 pb-2">{does.error}</p>{/if}
	{#each rest as a (a.id)}
		<PhoneRow
			title={words(a)}
			sub={people.busy === a.id ? 'Working…' : a.why}
			tone={!a.why && (a.id === 'close' || a.id === 'delete-branch') ? 'danger' : undefined}
			one={!a.why && people.busy !== a.id}
			onclick={a.why ? undefined : () => choose(a.id)}
		/>
	{:else}
		{#if !allowed}<p class="px-4 pb-3 {people.error ? alert : 'text-muted-foreground'}" role={people.error ? 'alert' : 'status'}>{people.error || 'Loading…'}</p>{/if}
	{/each}
	{#if p?.url.startsWith('http')}
		<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the PR on Forgejo -->
		<a class={phone.row(true)} href={p.url} target="_blank" rel="noreferrer"><span class="{phone.rowText} {phone.rowTitle}">Open in Forgejo</span></a>
	{/if}
</PhoneSheet>

<PhoneSheet title={form.auto ? `Merge #${form.number} when checks succeed?` : `Merge #${form.number}?`} flush bind:open={form.open}>
	<p class="px-4 pb-3 text-muted-foreground [overflow-wrap:anywhere]">
		{does.viewed === view.files.length ? 'You’ve viewed every file.' : `You’ve viewed ${does.viewed} of ${s(view.files.length, 'file')}.`}
		{does.unsent ? `You have ${s(does.unsent, 'unsent comment')}.` : does.unsent === 0 ? 'No unsent comments.' : ''}
	</p>
	<div class={phone.fields}>
		<PhoneSelect label="Merge style" bind:value={form.method} options={form.methods} />
		{#if form.titled}
			<PhoneTextField label="Commit title" bind:value={form.title} placeholder="Forgejo's default" />
			<PhoneTextField label="Commit message" multiline bind:value={form.message} placeholder="Forgejo's default" />
		{/if}
		<PhoneSwitch label="Delete the branch after" help={allowed?.headBranch} bind:checked={form.deleteBranch} />
	</div>
	<div class="px-4 pt-3">
		{#if form.error}<p role="alert" class="{alert} pb-2">{form.error}</p>{/if}
		<button type="button" class="{phone.btn('primary')} w-full" disabled={form.busy} onclick={form.submit}>{form.auto ? 'Merge when checks succeed' : 'Confirm merge'}</button>
	</div>
</PhoneSheet>

<PhoneSheet title="Close #{form.number} without merging?" flush bind:open={does.closing}>
	<PhoneTextField label="Closing comment" multiline placeholder="Why close it? (optional)" bind:value={does.comment} />
	<div class="px-4 pt-3">
		{#if does.error}<p role="alert" class="{alert} pb-2">{does.error}</p>{/if}
		<button type="button" class="{phone.btn('danger')} w-full" disabled={!!people.busy} onclick={does.close}>Close pull request</button>
	</div>
</PhoneSheet>
