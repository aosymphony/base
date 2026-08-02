# ao-base — library workspace (no CLI/deploy). See ../ao/LAYOUT-conventions.md.
.PHONY: build test doc fmt clippy

build:    ## cargo build the workspace
	cargo build --workspace

test:     ## run unit + integration tests
	cargo test --workspace

doc:      ## build API docs into target/doc/
	./scripts/admin/gen-docs.sh

fmt:
	cargo fmt --all

clippy:
	cargo clippy --workspace --all-targets
