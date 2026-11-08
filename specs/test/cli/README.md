# base — the CLI scenario suite

`scenarios.tab` is the table: one row per scenario, with its tier
(single command, or a journey). `scripts/aoex.sh test cli all` executes them, one sandbox
each, reporting by name — exit 77 from a case means SKIP.

Scenarios are WORKFLOWS: `wf/<name>.yaml` is the scenario, and the shell
half is a thin launcher. Assertions go through `aoex util assert`.
