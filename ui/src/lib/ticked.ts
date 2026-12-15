import type { GoalStep } from '../client/anvil/v1/goal_pb.ts';

/** Who ticked a step past its verify, and why: the reader, or the point of contact with the command it ran. Empty: no tick. */
export function tickedLabel(st: Pick<GoalStep, 'tickedReason' | 'tickedBy' | 'tickedCommand'>): string {
	if (st.tickedBy) {
		return `Ticked by the point of contact (session ${st.tickedBy}) after it ran \`${st.tickedCommand}\`: ${st.tickedReason}`;
	}
	return st.tickedReason ? `Ticked by you: ${st.tickedReason}` : '';
}
