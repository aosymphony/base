# base — the declarative trees

`specs/` is what this family DECLARES, as data: what it runs, how it
deploys, and what tests it. Code lives in `lib/` and `cli/`; the entry
points that act on these trees live in `scripts/`.

| tree | holds |
|---|---|
| `run/` | the CLI surface spec, workflow templates, self-service cards |
| `deploy/` | deployment content per category — Dockerfile, manifests, chart, units |
| `test/` | the CLI and GUI scenario suites |

Driven by `scripts/aoex.sh`: its commands `run`, `install`, `uninstall`, `verify` and `test`.
