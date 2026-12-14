# Development workflows for the soilmotif R package.
# Excluded from package builds by .Rbuildignore (^Makefile$).

SHELL := /bin/bash
.DEFAULT_GOAL := help
.PHONY: help sync wrappers vendor document install test build check clean all

SOILMOTIF_RS ?= ../soilmotif-rs
R            ?= R
PKG          := $(shell sed -n 's/^Package: *//p' DESCRIPTION)
VERSION      := $(shell sed -n 's/^Version: *//p' DESCRIPTION)
TARBALL      := $(PKG)_$(VERSION).tar.gz

help: ## Show this help
	@awk 'BEGIN {FS = ":.*?## "} /^[a-zA-Z_-]+:.*?## / {printf "  \033[36m%-10s\033[0m %s\n", $$1, $$2}' $(MAKEFILE_LIST)

sync: ## Copy soilmotif-core/-r from $(SOILMOTIF_RS) into src/rust/, then regenerate wrappers
	sh $(SOILMOTIF_RS)/scripts/sync-r-package.sh .
	$(MAKE) wrappers

wrappers: ## Regenerate R/000-wrappers.R and src/init.c (savvy-cli)
	savvy-cli update . src/rust/soilmotif-r

vendor: ## Vendor Rust crates into src/rust/vendor.tar.xz (after the last sync)
	sh tools/vendor-rust.sh

document: ## Regenerate man/ and NAMESPACE (roxygen2)
	$(R) -q -e 'devtools::document()'

install: ## Install the package from the working tree
	$(R) CMD INSTALL --no-byte-compile .

test: ## Run the testthat suite
	$(R) -q -e 'devtools::test()'

build: vendor ## Vendor crates, then build the source tarball
	$(R) CMD build .

check: build ## Build, then R CMD check --as-cran offline on the tarball
	CARGO_NET_OFFLINE=true $(R) CMD check --as-cran $(TARBALL)

clean: ## Remove build artifacts and vendored sources (keeps src/rust/ crates)
	$(R) -q -e 'devtools::clean_dll()'
	rm -rf $(PKG)_*.tar.gz $(PKG).Rcheck src/rust/target src/rust/vendor src/rust/.cargo src/rust/vendor.tar.xz src/rust/vendor-config.toml

all: document test check ## Document, test, then check
