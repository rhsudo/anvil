// A goal's stage bars, shared by the goal page and the lane page: the setup's interview · facts · plan, a group's
// plan · build · review · CI.
import type { Tone } from "@anvil/design-system";
import { stateWord } from "#lib/duration.ts";

export const STAGE_TONES: Record<string, Tone> = {
  interview: "info",
  facts: "warn",
  plan: "ok",
  group_plan: "info",
  build: "ok",
  review: "warn",
  ci: "merged",
};
export const STAGE_WORDS: Record<string, string> = {
  interview: stateWord("interview"),
  facts: stateWord("facts"),
  plan: stateWord("plan"),
  group_plan: "Plan",
  build: "Build",
  review: "Review",
  ci: "CI",
};
