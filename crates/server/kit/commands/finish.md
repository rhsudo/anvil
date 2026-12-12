---
description: Finish the running group, answer its review, and open its pull request
---
Finish the group this session works on.

1. Commit everything, then **finish_group** with short notes for the pull request: what changed, the tests, anything a reviewer should know.
2. Red tests: fix the cause and call **finish_group** again. A test that also fails on the base may be skipped with **skip_test** and a reason.
3. Findings: check each against the code, then **record_verdicts** (Confirmed / Partly / Not a bug / Intended, with evidence). Fix every Confirmed and Partly one with a test that fails without the fix, commit, and call **finish_group** again.
4. `finished` closes the group: Anvil pushes the branch and opens or updates the goal's pull request, and starts the goal's next group in this session. Read its brief and go on. Only if the close refused, fix it and call **group_close**.

$ARGUMENTS
