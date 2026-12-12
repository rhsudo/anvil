#!/usr/bin/env bash
# The PR checks' mode, from the PR's title in $PR_TITLE. A draft (`WIP:` as Anvil opens a goal's PR, or `[WIP]`, as
# anvil_core::pr::actions reads one) tests only what the change touches (`changed`); a PR ready for review runs
# everything (`light`). Removing the prefix starts that run.
case "${PR_TITLE:-}" in
  WIP:* | \[WIP\]*) echo changed ;;
  *) echo light ;;
esac
