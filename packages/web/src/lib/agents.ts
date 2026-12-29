// An agent from Settings › Agents (a CLI and its model), as the issue page's pick and the Work queue name it.
import { AgentKind } from '../client/anvil/v1/settings_pb.ts';
import { AgentSource, type WorkItem } from '../client/anvil/v1/work_pb.ts';

export type AgentLike = { kind: AgentKind; model: string };

/** "Claude Code · opus", "pi · its default model". */
export const agentLabel = (a: AgentLike) => `${a.kind === AgentKind.PI ? 'pi' : 'Claude Code'} · ${a.model.trim() || 'its default model'}`;

/** One value per CLI and model, for a select. */
export const agentKey = (a: AgentLike) => `${a.kind}/${a.model.trim()}`;

/** The choices of a select: the agents of Settings › Agents, once each, and the `kept` one even when it has left them since. */
export const agentOptions = (pool: AgentLike[], kept?: AgentLike) =>
	Object.values(Object.fromEntries([...pool, ...(kept ? [kept] : [])].map((a) => [agentKey(a), { value: agentKey(a), label: agentLabel(a) }])));
/** The one `key` names, of the same choices. */
export const agentOf = (key: string, pool: AgentLike[], kept?: AgentLike) => [...pool, ...(kept ? [kept] : [])].find((a) => agentKey(a) === key);

const FROM = { [AgentSource.PICK]: 'named', [AgentSource.DEFAULT]: 'the default', [AgentSource.GOAL]: "its goal's" } as Record<number, string>;
/** The agent a queue item runs on, and where that comes from: "pi · qwen (named)". */
export const runsOnLabel = (i: WorkItem) => (i.runsOn ? `${agentLabel(i.runsOn)} (${FROM[i.agentSource]})` : "the pool's turn");
