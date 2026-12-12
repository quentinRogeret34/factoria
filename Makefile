.DEFAULT_GOAL := help

CARGO ?= cargo

# Workflow variables (override on the command line, e.g. make validate FACTORY=tests/fixtures/lamy)
FACTORY ?=
TASK    ?=
RUN_ID  ?=
SUITE   ?=
REF     ?=
COMPARE ?=
MODE    ?= interactive
LIMIT   ?= 5
JSON    ?=

.PHONY: help run dev build build-release install test check fmt fmt-check clippy deny typos machete lint ci hooks clean \
        validate server run-task score bench improve

##@ General

help: ## Show this help message
	@awk 'BEGIN {FS = ":.*##"; printf "\nUsage:\n  make \033[36m<target>\033[0m [VAR=value ...]\n"} \
		/^[a-zA-Z0-9_-]+:.*?##/ { printf "  \033[36m%-16s\033[0m %s\n", $$1, $$2 } \
		/^##@/ { printf "\n\033[1m%s\033[0m\n", substr($$0, 5) }' $(MAKEFILE_LIST)
	@printf "\n\033[1mVariables\033[0m\n"
	@printf "  \033[36m%-16s\033[0m %s\n" "FACTORY" "Factory name or path (optional for run/dev; required for validate/run-task/bench/improve)"
	@printf "  \033[36m%-16s\033[0m %s\n" "TASK" "Task description (required for run-task)"
	@printf "  \033[36m%-16s\033[0m %s\n" "RUN_ID" "Run identifier (required for score)"
	@printf "  \033[36m%-16s\033[0m %s\n" "SUITE" "Benchmark suite name (required for bench; optional for improve)"
	@printf "  \033[36m%-16s\033[0m %s\n" "REF" "Git ref of the factory repo to benchmark (optional for bench)"
	@printf "  \033[36m%-16s\033[0m %s\n" "COMPARE" "Second git ref to compare against (optional for bench)"
	@printf "  \033[36m%-16s\033[0m %s\n" "MODE" "Execution mode for run-task: interactive | headless (default: $(MODE))"
	@printf "  \033[36m%-16s\033[0m %s\n" "LIMIT" "Number of lowest-scored runs for improve (default: $(LIMIT))"
	@printf "  \033[36m%-16s\033[0m %s\n" "JSON" "Set non-empty (e.g. JSON=1) to emit JSON from validate"

##@ App & Build

run: ## Launch the standalone desktop app (release build; optional FACTORY=path)
	$(CARGO) run --release -- $(if $(FACTORY),app $(FACTORY),)

dev: ## Launch the standalone desktop app (debug build; optional FACTORY=path)
	$(CARGO) run -- $(if $(FACTORY),app $(FACTORY),)

build: ## Compile debug binary
	$(CARGO) build

build-release: ## Compile release binary
	$(CARGO) build --release

install: ## Install lfactory binary into Cargo bin directory
	$(CARGO) install --path .

clean: ## Remove build artifacts
	$(CARGO) clean

##@ Quality & Testing

test: ## Run all tests with warnings denied
	RUSTFLAGS="-D warnings" $(CARGO) test --all-targets

check: ## Type-check all targets with warnings denied
	RUSTFLAGS="-D warnings" $(CARGO) check --all-targets

fmt: ## Format Rust source files with rustfmt
	$(CARGO) fmt

clippy: ## Run clippy linter on all targets with warnings denied
	$(CARGO) clippy --all-targets -- -D warnings

fmt-check: ## Fail if Rust sources are not rustfmt-formatted
	$(CARGO) fmt --check

deny: ## Check dependency advisories, licenses and sources (cargo-deny)
	$(CARGO) deny check

typos: ## Spell-check sources and docs (typos-cli)
	typos

machete: ## Find unused dependencies (cargo-machete)
	cargo machete

lint: fmt-check clippy typos ## Fast local gate: formatting, clippy, spelling

ci: lint test deny machete ## Everything CI runs

hooks: ## Install the git pre-commit hook (runs `make lint`)
	git config core.hooksPath .githooks

##@ lfactory CLI Workflows

validate: ## Validate an OFS factory directory (FACTORY=path [JSON=1])
	$(if $(FACTORY),,$(error FACTORY is required, e.g. make validate FACTORY=tests/fixtures/lamy))
	$(CARGO) run -- validate $(FACTORY)$(if $(JSON), --json,)

server: ## Run the background daemon (SQLite state, Unix socket, UI snapshots)
	$(CARGO) run -- server

run-task: ## Start a factory run (FACTORY=name|path TASK="..." [MODE=interactive|headless])
	$(if $(FACTORY),,$(error FACTORY is required))
	$(if $(TASK),,$(error TASK is required))
	$(CARGO) run -- run $(FACTORY) "$(TASK)" --mode $(MODE)

score: ## Run all scorers on a finished run (RUN_ID=id)
	$(if $(RUN_ID),,$(error RUN_ID is required))
	$(CARGO) run -- score $(RUN_ID)

bench: ## Run a benchmark suite (FACTORY=name|path SUITE=name [REF=ref] [COMPARE=ref])
	$(if $(FACTORY),,$(error FACTORY is required))
	$(if $(SUITE),,$(error SUITE is required))
	$(CARGO) run -- bench $(FACTORY) $(SUITE)$(if $(REF), --ref $(REF),)$(if $(COMPARE), --compare $(COMPARE),)

improve: ## Run the self-improvement loop (FACTORY=name|path [LIMIT=5] [SUITE=name])
	$(if $(FACTORY),,$(error FACTORY is required))
	$(CARGO) run -- improve $(FACTORY) --limit $(LIMIT)$(if $(SUITE), --suite $(SUITE),)
