# ao-base — library workspace (no CLI/deploy). See ../ao/LAYOUT-conventions.md.
.PHONY: help build tests unit-tests integration-tests doc-tests cli-tests \
catalog gui-tests doc man fmt clippy examples

help:              ## list the targets
	@grep -hE '^[a-z][a-z0-9-]*:.*##' $(MAKEFILE_LIST) \
	  | sed -e 's/:[^#]*##/	/' | sort | expand -t 20

build:    ## cargo build the workspace
	cargo build --workspace

tests: unit-tests integration-tests doc-tests cli-tests gui-tests  ## every suite

unit-tests:        ## the #[cfg(test)] modules inside the crates
	cargo test --workspace --lib --bins

integration-tests: ## tests/*.rs — each its own crate, public API only
	cargo test --workspace --test '*'

doc-tests:         ## the examples in the doc comments
	cargo test --workspace --doc

cli-tests:         ## the shell scenario suite (tests/cli/scenarios.tab)
	bash tests/cli/run-all.sh

catalog:           ## what is testable here, and what tests it
	bash tests/catalog.sh

gui-tests:         ## the GUI suite (tests/gui/run-all.sh)
	bash tests/gui/run-all.sh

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
