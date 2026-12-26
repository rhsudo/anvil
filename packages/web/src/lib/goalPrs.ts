import { GoalPrs } from '../client/anvil/v1/goal_pb.ts';

/** How many pull requests a goal opens, as the plan card and the goal page offer it. */
export const PRS = [
	{ id: String(GoalPrs.PER_GROUP), label: 'One per group' },
	{ id: String(GoalPrs.WHOLE_GOAL), label: 'One for the goal' }
];
