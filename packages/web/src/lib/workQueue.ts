/** The Work queue page's note when the open-PR limit holds a started queue with items waiting; '' otherwise. */
export function limitNote(started: boolean, waiting: number, openPrs: number, prLimit: number): string {
	return started && waiting > 0 && prLimit > 0 && openPrs >= prLimit ? `Waiting: ${openPrs} of ${prLimit} PRs open. Merge one to start the next.` : '';
}
