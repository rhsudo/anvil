/** Keeps a scrolling box at its end as content arrives; scrolling up pauses it, back at the end it follows again. */
export function tail(node: HTMLElement) {
	let pinned = true;
	const onscroll = () => (pinned = node.scrollHeight - node.scrollTop - node.clientHeight < 8);
	const follow = new MutationObserver(() => {
		if (pinned) node.scrollTop = node.scrollHeight;
	});
	node.addEventListener('scroll', onscroll);
	follow.observe(node, { childList: true, characterData: true, subtree: true });
	node.scrollTop = node.scrollHeight;
	return {
		destroy: () => {
			follow.disconnect();
			node.removeEventListener('scroll', onscroll);
		}
	};
}
