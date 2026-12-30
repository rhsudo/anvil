// A goal's record in words: its proposals and reports by kind and version, who decided them, and what each group took.
// Sums over what Anvil sent, with no call in them.
import type { GetGoalResponse, GoalGroupCounts, GoalStage } from '../../client/anvil/v1/goal_pb.ts';

type Got = Pick<GetGoalResponse, 'stages' | 'groups' | 'proposals'>;

export const KINDS: Record<string, string> = { interview: 'Interview', facts: 'Facts', council: 'Council', plan: 'Plan', groups: 'Groups', draft: 'Group plans', review: 'Checkpoints', final: 'Final gate' };
const KIND_WORDS: Record<string, string> = { interview: 'interview', facts: 'facts', plan: 'plan', draft: 'plan', verify: 'verify correction' };

/** The record's kinds, in the order they first happened. */
export const kindsOf = (stages: GoalStage[]) => [...new Set(stages.map((s) => s.stage))];

export function versionLabel(stage: string, n: number, json: string) {
	const j = JSON.parse(json || '{}') as { group?: number; proposal?: { group?: number } };
	if (stage === 'review') return `Group ${j.group}`;
	if (stage === 'draft') return `Group ${j.proposal?.group} · ${n}`;
	return String(n);
}

const byWhom = (decidedBy: string) => (decidedBy === 'contact' ? 'the point of contact' : decidedBy === 'anvil' ? 'Anvil' : 'you');

/** Who decided a version, once someone did; nobody decides a report. */
export function decidedBy(got: Got | undefined, { stage, n }: Pick<GoalStage, 'stage' | 'n'>) {
	const p = got?.proposals.find((p) => p.kind === stage && p.n === n && p.decision);
	return p ? byWhom(p.decidedBy) : '';
}

/** Who decided each of a group's proposals (0: the setup's), by kind: "facts: denied by you, approved by you". */
export function deciders(got: Got | undefined, n: number, kinds: string[]): string[] {
	return kinds.flatMap((kind) => {
		const decided = (got?.proposals ?? []).filter((p) => p.groupN === n && p.kind === kind && p.decision);
		if (!decided.length) return [];
		return [`${KIND_WORDS[kind]}: ${decided.map((p) => `${p.decision.replaceAll('_', ' ')} by ${byWhom(p.decidedBy)}`).join(', ')}`];
	});
}

/** A group's non-zero counts, in words. */
export function counts(c: GoalGroupCounts | undefined): string[] {
	if (!c) return [];
	const n = (k: number, one: string, many: string) => (k ? [`${k} ${k === 1 ? one : many}`] : []);
	return [
		...n(c.planDenials, 'plan denial', 'plan denials'),
		...n(c.failedVerifies, 'failed verify', 'failed verifies'),
		...n(c.verifyCorrections, 'verify correction', 'verify corrections'),
		...(c.important || c.nit || c.preExisting ? [`${c.important} important · ${c.nit} nit · ${c.preExisting} pre-existing`] : [])
	];
}

export function decision(stage: string, json: string) {
	const j = JSON.parse(json || '{}') as { decision?: string; group?: number; passed?: string };
	if (stage === 'review') return `group ${j.group}`;
	// The council reports; no one decides it.
	if (stage === 'council') return 'report';
	// Read from the approved plan: nothing left to decide.
	if (stage === 'groups') return 'from the plan';
	if (stage === 'final') return j.passed ? 'passed' : 'open';
	return (j.decision ?? 'not decided').replaceAll('_', ' ');
}

/** What a stage holds as a list, drawn as cards; any other stage shows its markdown. */
type Listed = {
	feedback?: string;
	proposal?: { facts?: { id: string; text: string; test?: string }[] };
	challenges?: { id: string; text: string; resolution: string }[] | null;
	groups?: { n: number; title: string; facts: string[]; steps: unknown[] }[];
};
export function listOf(stage: string, json: string) {
	const j = JSON.parse(json || '{}') as Listed;
	return {
		facts: (stage === 'facts' && j.proposal?.facts) || [],
		/** The reader's words on them, which the cards would leave out. */
		feedback: j.feedback ?? '',
		challenges: (stage === 'council' && j.challenges) || [],
		groups: (stage === 'groups' && j.groups) || []
	};
}

/** Group `n`'s plan: its plan session's, once approved in Anvil (or, from before the plan stage, a session's recorded one). */
export function approvedDraft(got: Got | undefined, n: number) {
	const latest = (got?.stages ?? [])
		.filter((s) => s.stage === 'draft')
		.map((s) => ({ s, j: JSON.parse(s.json || '{}') as { decision?: string; proposal?: { group?: number } } }))
		.filter(({ j }) => j.proposal?.group === n)
		.sort((a, b) => b.s.n - a.s.n)[0];
	const d = latest?.j.decision ?? '';
	return latest && (d.startsWith('approved') || d === 'recorded') ? [{ ...latest.s, recorded: d === 'recorded' }] : [];
}

/** The pull requests End goal leaves open: groups can share one. */
export const openPrsOf = (groups: GetGoalResponse['groups']) => [...new Set(groups.filter((x) => x.prOpen && x.prUrl && x.state !== 'done').map((x) => x.prUrl))];
