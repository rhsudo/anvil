// Proposals waiting for your decision (goals/new-issue), as the server last sent them. They arrive on the terminals
// stream (terminals.svelte.ts), not one of their own: a browser allows 6 connections to Anvil and every stream holds one.
import type { Proposal } from '../client/anvil/v1/issue_pb.ts';

export const proposals = $state({ list: [] as Proposal[] });

export const waiting = (sessionId: string) => proposals.list.some((p) => p.sessionId === sessionId);
