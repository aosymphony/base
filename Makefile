# ao-base — library workspace (no CLI/deploy). See ../ao/LAYOUT-conventions.md.
.PHONY: help build tests unit-tests integration-tests doc-tests \
mutation-tests cli-tests catalog gui-tests doc man fmt clippy examples

help:              ## list the targets
	@grep -hE '^[a-z][a-z0-9-]*:.*##' $(MAKEFILE_LIST) \
	  | sed -e 's/:[^#]*##/	/' | sort | expand -t 20

build:    ## cargo build the workspace
	cargo build --workspace

tests:             ## the five TEST suites; catalog + mutants are opt-in
	bash tests/test.sh --skip mutants --skip catalog

unit-tests:        ## the #[cfg(test)] modules inside the crates
	bash tests/test.sh unit

integration-tests: ## tests/*.rs — each its own crate, public API only
	bash tests/test.sh integration

doc-tests:         ## the examples in the doc comments
	bash tests/test.sh doc

mutation-tests:    ## does a test actually ASSERT? (cargo-mutants; slow)
	bash tests/test.sh mutants

cli-tests:         ## the shell scenario suite (tests/cli/scenarios.tab)
	bash tests/test.sh cli

catalog:           ## what is testable here, and what tests it
	bash tests/test.sh catalog

gui-tests:         ## the GUI suite (tests/gui/run-all.sh)
	bash tests/test.sh gui

doc:      ## build API docs into target/doc/
	./scripts/admin/gen-docs.sh

man:               ## regenerate committed man pages from the clap tree
	./scripts/admin/gen-man.sh

fmt:
	cargo fmt --all

clippy:
	cargo clippy --workspace --all-targets

examples:          ## run the shipped examples as smoke tests
	bash examples/run-all.sh
