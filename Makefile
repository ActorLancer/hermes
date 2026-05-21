.DEFAULT_GOAL := help
SHELL := /bin/bash

BACKEND_DIR := backend
COMPOSE := docker compose
CARGO := cargo
PKG ?= api-server

.PHONY: help dev-stack-up dev-stack-down dev-stack-logs dev-stack-check \
	backend-check backend-test backend-fmt backend-clippy backend-run \
	chain-env chain-deploy chain-up chain-down

help: ## Show available commands
	@awk 'BEGIN {FS = ":.*## "}; /^[a-zA-Z0-9_.-]+:.*## / {printf "\033[36m%-18s\033[0m %s\n", $$1, $$2}' $(MAKEFILE_LIST)

chain-env: ## Generate backend/.env chain wallets and local Anvil settings
	./scripts/bootstrap-chain-env.sh

dev-stack-up: ## Start local infrastructure dependencies
	./scripts/bootstrap-chain-env.sh
	$(COMPOSE) up -d

dev-stack-down: ## Stop local infrastructure dependencies
	$(COMPOSE) down

dev-stack-logs: ## Tail dependency logs
	$(COMPOSE) logs -f

dev-stack-check: ## Verify dependency health and connectivity
	./scripts/check-dev-stack.sh

backend-check: ## Run cargo check for the Rust workspace
	cd $(BACKEND_DIR) && $(CARGO) check --workspace

backend-test: ## Run cargo test for the Rust workspace
	cd $(BACKEND_DIR) && $(CARGO) test --workspace

backend-fmt: ## Format the Rust workspace
	cd $(BACKEND_DIR) && $(CARGO) fmt --all

backend-clippy: ## Run clippy with warnings denied
	cd $(BACKEND_DIR) && $(CARGO) clippy --workspace --all-targets -- -D warnings

backend-run: ## Run a backend package, e.g. make backend-run PKG=api-server
	cd $(BACKEND_DIR) && $(CARGO) run -p $(PKG)

chain-deploy: ## Deploy local chain contracts and sync generated addresses
	./scripts/bootstrap-chain-env.sh
	$(COMPOSE) up -d anvil
	$(COMPOSE) --profile chain run --rm contract-deployer
	./scripts/sync-chain-contracts.sh

chain-up: ## Start chain worker after deploying contracts to local Anvil
	./scripts/bootstrap-chain-env.sh
	$(COMPOSE) up -d postgres redis nats anvil mailpit minio presidio-analyzer presidio-anonymizer lakekeeper clickhouse
	$(COMPOSE) --profile chain run --rm contract-deployer
	./scripts/sync-chain-contracts.sh
	$(COMPOSE) --profile chain up -d --no-deps chain-worker

chain-down: ## Stop chain profile services
	$(COMPOSE) stop chain-worker anvil || true
