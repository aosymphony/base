# tests/ — how testing works here

Full architecture: **`ao-test/docs/md/test-architecture.md`** (sibling
checkout). The short version:

Every file here is a thin **entry point** that delegates to the
fleet-shared runner in `ao-test/scripts/` — it ALWAYS exists, and says
"nothing to run" where this repo ships nothing of that kind. The
Makefile targets call them:

| target | entry point | what runs |
|---|---|---|
| `make unit-tests` | `tests/rust.sh unit` | the `#[cfg(test)]` modules inside each crate (see private items) |
| `make integration-tests` | `tests/rust.sh integration` | `tests/*.rs` — own crate each, public API only |
| `make doc-tests` | `tests/rust.sh doc` | the examples in `///` comments |
| `make cli-tests` | `tests/cli/run-all.sh` | the shell scenario suite (`tests/cli/scenarios.tab`; the yaml IS the scenario) |
| `make gui-tests` | `tests/gui/run-all.sh` | the `gui/<app>` suites |
| `make tests` | — | all of the above |
| `make mutation-tests` | `tests/mutants.sh` | cargo-mutants: perturbs the code, re-runs the tests; a mutation no test catches = an assertion gap. Slow — deliberately outside `make tests` |
| `make catalog` | `tests/catalog.sh` | the derived inventory: every unit, what tests it, every test name, every scenario |

Listing instead of running:

- all Rust testcases by name: `tests/rust.sh list`
- all mutants that would be tried: `tests/mutants.sh --list`
- all CLI scenarios: `cat tests/cli/scenarios.tab`
- the whole inventory to a file: `tests/catalog.sh --out FILE`

Scenario tiers state the integration type (`single`, `journey`) and
depth: a `-fake` suffix means the scenario runs against a stand-in
(partial integration); unsuffixed means the real components.

## Concepts

- **unit test** — a test in a `#[cfg(test)]` module *inside* a crate;
  it sees private items. Tests one unit (function/type) in isolation.
- **integration test** — a file under `tests/*.rs`; compiled as its
  OWN crate, so it can only use the public API — it tests the crate as
  a consumer would.
- **doc test** — a code example in a `///` comment, compiled and run;
  proves the documentation is true.
- **scenario (CLI test)** — an end-to-end case running the real
  binaries in a sandbox, defined by a row in `scenarios.tab`; its
  **tier** states the type (`single` = one command, `journey` = a real
  ladder) and its **depth** (`-fake` suffix = runs against a stand-in
  binary = partial integration; unsuffixed = real components =
  complete).
- **mutant** — NOT a testcase, and not a parameterized test: a
  parameterized test varies the test *inputs* and keeps the code
  fixed; mutation testing varies the *code* and keeps the tests fixed
  — it tests the tests. A mutant is the source code with ONE
  deliberate change applied by
  cargo-mutants (a return value replaced, `||` flipped to `&&`, `+=`
  to `*=`, a match arm defaulted). The tests are re-run against each
  mutant: suite fails = **caught** (an assertion covers that
  behaviour); suite still passes = **missed** (the code runs under
  test but nothing asserts on it — an assertion gap); doesn't compile
  = **unviable** (neutral).
- **coverage vs adequacy** — coverage (`cargo llvm-cov`) says which
  lines *ran*; mutation testing says which behaviour is *asserted*.
  A line can be 100% covered and 0% asserted.
- **catalog** — the derived inventory answering "which units exist and
  which tests exercise them"; generated from the tree, never
  hand-maintained, so it cannot go stale.
