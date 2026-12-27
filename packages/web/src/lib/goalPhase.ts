import { GoalPhaseState, type GoalPhase } from '../client/anvil/v1/goal_pb.ts';

/** The phase to say when there is room for one: the reader's turn when any is, else where the goal is. */
export const goalPhase = (phases: GoalPhase[]) => phases.find((p) => p.state === GoalPhaseState.YOUR_TURN) ?? phases.find((p) => p.current);
