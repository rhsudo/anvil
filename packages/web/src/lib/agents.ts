// An agent from Settings › Agents (a CLI and its model), as the issue page's pick and the Work queue name it.
import { AgentKind } from '../client/anvil/v1/settings_pb.ts';

export type AgentLike = { kind: AgentKind; model: string };

/** "Claude Code · opus", "pi · its default model". */
export const agentLabel = (a: AgentLike) => `${a.kind === AgentKind.PI ? 'pi' : 'Claude Code'} · ${a.model.trim() || 'its default model'}`;

/** One value per CLI and model, for a select. */
export const agentKey = (a: AgentLike) => `${a.kind}/${a.model.trim()}`;
