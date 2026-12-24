// What a goal's group runs now (`finishing`: GoalGroup's and the terminal session's), in words.

export const FINISHING: Record<string, string> = {
	touched: 'running the tests its commits touch',
	review: 'tests done · waiting for the review',
	tests: 'running tests in the container',
	goal_verify: "running each fact's test, with and without the goal's change",
	final_review: 'tests done · waiting for the AI review of the whole diff'
};

/** The tool whose call runs it. */
export const ranBy = (finishing: string) =>
	finishing === 'tests' ? 'run_tests' : finishing === 'goal_verify' || finishing === 'final_review' ? 'final_gate' : 'finish_group';

/** What runs, in one line; a review that waits its turn on its model says what it `waitsFor` (`reviewWaitsFor`). */
export const finishingText = (finishing: string, waitsFor: string) =>
	`${ranBy(finishing)}: ${finishing === 'review' && waitsFor ? `Waiting: ${waitsFor}` : `${FINISHING[finishing] ?? finishing}…`}`;
