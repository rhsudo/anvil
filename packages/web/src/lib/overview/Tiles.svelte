<script lang="ts">
	// Eight big numbers in two rows, each counted by the server and linking to the page that lists its items.
	import { resolve } from '$app/paths';
	import { StatTile } from '@anvil/design-system';
	import type { DashboardRepository, DashboardTiles } from '../../client/anvil/v1/overview_pb.ts';
	import { mainCiTile } from '../overview.ts';

	let { tiles, repositories }: { tiles: DashboardTiles | undefined; repositories: DashboardRepository[] } = $props();

	const name = (path: string) => repositories.find((r) => r.path === path)?.name ?? path;
	const ci = $derived(mainCiTile(tiles?.mainCi ?? [], name));
	const n = (v: number | undefined) => v ?? 0;
</script>

<div class="grid grid-cols-2 gap-3 md:grid-cols-4">
	<StatTile label="Open" value={n(tiles?.open)} href={resolve('/issues')} />
	<StatTile label="In progress" value={n(tiles?.inProgress)} href={resolve('/issues')} />
	<StatTile label="Queued" value={n(tiles?.queued)} detail="Ready and in the queue" href={resolve('/work')} />
	<StatTile label="Parked" value={n(tiles?.parked)} href={resolve('/issues')} />
	<StatTile label="Needs you" value={n(tiles?.needsYou)} href={resolve('/inbox')} />
	<StatTile
		label="PRs open"
		value={n(tiles?.prsOpen)}
		detail="{n(tiles?.prsReview)} wait on your review"
		href={resolve('/queue')}
	/>
	<StatTile
		label="Sessions running"
		value={n(tiles?.sessionsRunning)}
		detail={tiles?.sessionLimit ? `of ${tiles.sessionLimit}` : 'running now'}
		href="#sessions-running"
	/>
	<StatTile label="Main's CI" value={ci.value} detail={ci.detail} href={resolve('/inbox')} />
</div>
