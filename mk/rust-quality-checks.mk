# ---- Rust implementation quality checks ----

# Checks the pinned cargo-audit version and runs a deny-on-warnings security audit.
rust-security-audit-check:
	@cargo-audit --version | grep -Fx 'cargo-audit 0.22.2'
	@test -z "$$(cargo tree --locked --workspace --all-features --target all --invert chrono 2>/dev/null)"
	cargo-audit audit --deny warnings


# Validates which Rust build features ship in release artifacts.
rust-build-feature-shipping-check: | terlan-tvm-platform-matrix-bootstrap
	$(RUST_TEST) -p terlan --lib --features validation-union rust_build_feature_shipping_test
	$(TERLAN_QUALITY) rust-build-feature-shipping


# Aliases the build-owner bootstrap for cache-admission consumers
rust-build-cache-bootstrap: terlan-build-owner-bootstrap


# Admits the build under the minimum-free-space policy via terlan-build-cache
rust-build-resource-admission: rust-build-cache-bootstrap
	mkdir -p target/quality
	$(TERLAN_PREPARATION_OWNER) timeout 120s \
		target/debug/terlan-build-cache admit --minimum-free-bytes "$(TERLAN_BUILD_MINIMUM_FREE_BYTES)"


# Audits the Rust incremental build cache
rust-incremental-cache-audit:
	test -x target/debug/terlan-build-cache
	timeout 120s target/debug/terlan-build-cache audit


# Prunes the Rust incremental build cache
rust-incremental-cache-prune:
	test -x target/debug/terlan-build-cache
	timeout 120s target/debug/terlan-build-cache prune


# Runs the disjoint hosted compiler suites against one prepared Cargo tree.
TERLAN_HOSTED_RUST_REPORT_DIR ?= $(CURDIR)/target/quality/rust-test-suite-hosted
TERLAN_HOSTED_RUST_RECEIPT_DIR ?= $(CURDIR)/target/validation-results/rust-phases
TERLAN_HOSTED_RUST_SHARDS := 1 2 3 4 5 6 7 8 9 10 11 12 13 14
TERLAN_HOSTED_RUST_SHARD_TARGETS := $(addprefix hosted-rust-library-shard-,$(TERLAN_HOSTED_RUST_SHARDS))
TERLAN_HOSTED_RUST_WORKSPACE_SCOPES := support integration-terlan integration-types integration-support platform
TERLAN_HOSTED_RUST_WORKSPACE_TARGETS := $(addprefix hosted-rust-workspace-,$(addsuffix -check,$(TERLAN_HOSTED_RUST_WORKSPACE_SCOPES)))

.PHONY: hosted-rust-suite-check hosted-rust-contracts-check $(TERLAN_HOSTED_RUST_WORKSPACE_TARGETS) $(TERLAN_HOSTED_RUST_SHARD_TARGETS)

hosted-rust-suite-check: hosted-rust-contracts-check $(TERLAN_HOSTED_RUST_SHARD_TARGETS) $(TERLAN_HOSTED_RUST_WORKSPACE_TARGETS)
	@set -eu; \
	test -s "$(TERLAN_HOSTED_RUST_REPORT_DIR)/contracts.json"; \
	for report in $(TERLAN_HOSTED_RUST_SHARDS); do \
		test -s "$(TERLAN_HOSTED_RUST_REPORT_DIR)/library-$$report.json"; \
	done; \
	for report in $(TERLAN_HOSTED_RUST_WORKSPACE_SCOPES); do \
		test -s "$(TERLAN_HOSTED_RUST_REPORT_DIR)/workspace-$$report.json"; \
	done

$(TERLAN_HOSTED_RUST_SHARD_TARGETS): hosted-rust-library-shard-%: rust-cargo-metadata-report
	@mkdir -p "$(TERLAN_HOSTED_RUST_REPORT_DIR)" "$(TERLAN_HOSTED_RUST_RECEIPT_DIR)"
	+TERLAN_VALIDATION_BOOTSTRAPPED=1 \
	TERLAN_RUST_SUITE_REPORT="$(TERLAN_HOSTED_RUST_REPORT_DIR)/library-$*.json" \
	TERLAN_RUST_PHASE_RECEIPT_DIR="$(TERLAN_HOSTED_RUST_RECEIPT_DIR)" \
	TERLAN_TEST_SUITE_SCOPE="library-shard-$*" \
		$(TERLAN_RUST_ORCHESTRATOR)

hosted-rust-contracts-check: rust-cargo-metadata-report
	@mkdir -p "$(TERLAN_HOSTED_RUST_REPORT_DIR)" "$(TERLAN_HOSTED_RUST_RECEIPT_DIR)"
	+TERLAN_VALIDATION_BOOTSTRAPPED=1 \
	TERLAN_RUST_SUITE_REPORT="$(TERLAN_HOSTED_RUST_REPORT_DIR)/contracts.json" \
	TERLAN_RUST_PHASE_RECEIPT_DIR="$(TERLAN_HOSTED_RUST_RECEIPT_DIR)" \
	TERLAN_TEST_SUITE_SCOPE=contracts \
		$(TERLAN_RUST_ORCHESTRATOR)

$(TERLAN_HOSTED_RUST_WORKSPACE_TARGETS): hosted-rust-workspace-%-check: rust-cargo-metadata-report
	@mkdir -p "$(TERLAN_HOSTED_RUST_REPORT_DIR)" "$(TERLAN_HOSTED_RUST_RECEIPT_DIR)"
	+TERLAN_VALIDATION_BOOTSTRAPPED=1 \
	TERLAN_RELEASE_COVERAGE_OWNS_TERLC_TESTS=1 \
	TERLAN_RUST_SUITE_REPORT="$(TERLAN_HOSTED_RUST_REPORT_DIR)/workspace-$*.json" \
	TERLAN_RUST_PHASE_RECEIPT_DIR="$(TERLAN_HOSTED_RUST_RECEIPT_DIR)" \
	TERLAN_TEST_SUITE_SCOPE="workspace-$*" \
		$(TERLAN_RUST_ORCHESTRATOR)


