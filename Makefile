# Development workflows for the soilmotif R package.
# Excluded from package builds by .Rbuildignore (^Makefile$).

SHELL := /bin/bash
.DEFAULT_GOAL := help
.PHONY: help wrappers vendor document install test test-rust build check clean all

R            ?= R
PKG          := $(shell sed -n 's/^Package: *//p' DESCRIPTION)
VERSION      := $(shell sed -n 's/^Version: *//p' DESCRIPTION)
TARBALL      := $(PKG)_$(VERSION).tar.gz

help: ## Show this help
	@awk 'BEGIN {FS = ":.*?## "} /^[a-zA-Z_-]+:.*?## / {printf "  \033[36m%-10s\033[0m %s\n", $$1, $$2}' $(MAKEFILE_LIST)

wrappers: ## Regenerate R/000-wrappers.R, src/init.c and src/rust/api.h (savvy-cli)
	savvy-cli update . src/rust

vendor: ## Vendor the Rust crates into src/rust/vendor.tar.xz (release tarball only)
	sh tools/vendor-rust.sh

test-rust: ## Run the Rust tests of the binding crate
	cd src/rust && cargo test --locked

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

clean: ## Remove build artifacts and vendored sources (keeps src/rust/ sources)
	$(R) -q -e 'devtools::clean_dll()'
	rm -rf $(PKG)_*.tar.gz $(PKG).Rcheck src/rust/target src/rust/vendor src/rust/.cargo src/rust/vendor.tar.xz

all: document test check ## Document, test, then check
