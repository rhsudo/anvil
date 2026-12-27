<script lang="ts">
	// The prototype's line icons, one path set for chrome. Decorative by default: a control that needs a name carries
	// one in its own label, so the glyph stays aria-hidden.
	import type { IconName } from '../types.ts';

	let {
		name,
		size = 16,
		class: className = '',
		label
	}: { name: IconName; size?: number; class?: string; label?: string } = $props();

	const paths: Record<IconName, string> = {
		overview: 'M4 6h16M4 12h10M4 18h7',
		queue: 'M4 5h16M4 10h16M4 15h16M4 20h9',
		folder: 'M4 7a2 2 0 0 1 2-2h4l2 2h6a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2z',
		target: 'M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16ZM12 8.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7Z',
		chat: 'M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H9l-5 4z',
		settings: 'M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6ZM12 3v3M12 18v3M4.5 7.5l2 2M17.5 14.5l2 2M3 12h3M18 12h3M4.5 16.5l2-2M17.5 9.5l2-2',
		plus: 'M12 5v14M5 12h14',
		search: 'M11 5a6 6 0 1 0 0 12 6 6 0 0 0 0-12ZM16 16l4 4',
		filter: 'M4 6h16l-6 7v5l-4 2v-7z',
		refresh: 'M20 12a8 8 0 1 1-2.3-5.6M20 4v4h-4',
		close: 'M6 6l12 12M18 6L6 18',
		'chevron-down': 'M6 9l6 6 6-6',
		'chevron-left': 'M15 5l-7 7 7 7',
		'chevron-right': 'M9 6l6 6-6 6',
		inbox: 'M4 5h16v14H4zM4 14h4l1.5 2.5h5L16 14h4',
		menu: 'M4 7h16M4 12h16M4 17h16',
		more: 'M5 11a1 1 0 1 0 0 2 1 1 0 0 0 0-2ZM12 11a1 1 0 1 0 0 2 1 1 0 0 0 0-2ZM19 11a1 1 0 1 0 0 2 1 1 0 0 0 0-2Z',
		'pull-request': 'M6 4a2 2 0 1 0 0 4 2 2 0 0 0 0-4ZM6 16a2 2 0 1 0 0 4 2 2 0 0 0 0-4ZM18 16a2 2 0 1 0 0 4 2 2 0 0 0 0-4ZM6 8v8M18 16V9a3 3 0 0 0-3-3h-3',
		external: 'M14 4h6v6M20 4l-9 9M18 14v4a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h4',
		star: 'M12 3.5l2.6 5.4 5.9.8-4.3 4.2 1 5.9L12 16.9 6.8 19.8l1-5.9-4.3-4.2 5.9-.8z',
		check: 'M5 12.5l4.5 4.5L19 7',
		x: 'M6 6l12 12M18 6L6 18',
		comment: 'M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H9l-5 4zM8 8h8M8 11h5',
		file: 'M6 3h7l5 5v13H6zM13 3v5h5',
		terminal: 'M4 5h16v14H4zM7 9l3 3-3 3M12 15h5',
		branch: 'M6 4v16M6 8a4 4 0 0 0 4 4h4a4 4 0 0 1 4 4M18 4v4',
		alert: 'M12 4l9 16H3zM12 10v4M12 17h.01',
		info: 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18ZM12 11v5M12 8h.01',
		panel: 'M3 4h18v16H3zM9 4v16',
		command: 'M9 6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3z',
		sun: 'M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8ZM12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4',
		moon: 'M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5Z',
		monitor: 'M3 4h18v12H3zM8 20h8M12 16v4',
		copy: 'M9 9h11v11H9zM5 15H4V4h11v1',
		trash: 'M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5',
		archive: 'M3 4h18v4H3zM5 8v12h14V8M10 12h4',
		play: 'M7 4l13 8-13 8z',
		stop: 'M6 6h12v12H6z',
		'arrow-up': 'M12 20V4M5 11l7-7 7 7',
		'arrow-down': 'M12 4v16M5 13l7 7 7-7',
		clock: 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18ZM12 7v5l3 2',
		edit: 'M4 20h4L19 9l-4-4L4 16zM13.5 6.5l4 4',
		'split-right': 'M3 4h18v16H3zM12 4v16',
		pin: 'M9 4h6M10 4v6l-3 4h10l-3-4V4M12 14v6',
		'split-down': 'M3 4h18v16H3zM3 12h18',
		maximize: 'M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5',
		minimize: 'M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5',
		flask: 'M9 3h6M10 3v6l-5 9a2 2 0 0 0 1.7 3h10.6a2 2 0 0 0 1.7-3l-5-9V3M7.5 14h9'
	};

	const filled = new Set<IconName>(['star', 'play']);
</script>

<svg
	viewBox="0 0 24 24"
	width={size}
	height={size}
	fill={filled.has(name) ? 'currentColor' : 'none'}
	stroke={filled.has(name) ? 'none' : 'currentColor'}
	stroke-width="1.6"
	stroke-linecap="round"
	stroke-linejoin="round"
	class="inline-block flex-none {className}"
	role={label ? 'img' : undefined}
	aria-label={label}
	aria-hidden={label ? undefined : 'true'}
>
	<path d={paths[name]} />
</svg>
