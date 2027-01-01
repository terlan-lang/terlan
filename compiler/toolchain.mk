# Only an explicitly supplied native seed or the trusted VM and image
# can rebuild these tools. No Cargo or system compiler fallback.
.DEFAULT_GOAL := build
.PHONY: build seed test test-image test-direct test-saved test-sources test-self-host check
build:
	@bash compiler/build.sh $(if $(filter seed,$(MAKECMDGOALS)),--seed)

# Package the exact pair validated under the build lock.
seed: build

# Use the same rebuilt pair for plan admission and all subsequent suites.
# A parallel MAKEFLAGS must not start a later goal before admission.
ifneq ($(filter ci-plan ci-verify-plan,$(MAKECMDGOALS)),)
.NOTPARALLEL:
endif
.PHONY: ci-plan ci-verify-plan
ci-plan: build
	@bash scripts/ci/candidate_plan.sh plan

ci-verify-plan: build
	@bash scripts/ci/candidate_plan.sh verify-plan

test: build
	@bash compiler/test.sh native

test-image: build
	@bash compiler/test.sh image

# The caller supplies the tested toolchain. Never rebuild it during packaging.
.PHONY: terlan-tvm-package-consumer-bootstrap
terlan-tvm-package-consumer-bootstrap:
	@bash scripts/ci/release_promotion.sh build-consumer

# The web toolchain is optional for applications without browser assets.
.PHONY: test-web
test-web: build
	@bash compiler/web-test.sh

# Only registry clients need the grant-scoped standards adapter.
.PHONY: test-registry
test-registry: build
	@bash compiler/registry-test.sh

.PHONY: test-crypto test-sessions
test-crypto: build
	@bash compiler/crypto-test.sh

test-sessions: build
	@bash compiler/session-test.sh

.PHONY: test-cpp-bindings
test-cpp-bindings: build
	@bash compiler/cpp-test.sh

.PHONY: terlan-self-validation-capabilities-check
terlan-self-validation-capabilities-check: build
	@bash compiler/test.sh capabilities

.PHONY: std-test-property-check
std-test-property-check: build
	@bash compiler/test.sh properties

.PHONY: stdlib-release-manifest-check stdlib-release-api-tests-check
stdlib-release-manifest-check: build
	@bash compiler/test.sh release-manifest

stdlib-release-api-tests-check: stdlib-release-manifest-check

test-sources: build
	@bash compiler/test.sh sources

# Keep the uninterrupted interpreter check independent of the AOT bootstrap.
test-self-host: build
	@bash compiler/test.sh self-host

test-direct: build
	@bash compiler/test.sh direct

test-saved: build
	@bash compiler/test.sh saved

# Compare this invocation's reports only. Run every gate after a failure.
check: build
	@set -e; TERLAN_SUITE_REPORTS=$$(mktemp -d "$$PWD/compiler/frontend/_build/reports.XXXXXXXX"); \
	trap 'rm -r -- "$$TERLAN_SUITE_REPORTS"' EXIT; \
	export TERLAN_SUITE_REPORTS; \
	status=0; for mode in native image direct saved; do \
		bash compiler/test.sh "$$mode" || status=1; \
	done; \
	bash compiler/test.sh parity || status=1; \
	$(proof_check) || status=1; exit $$status

# Keep the entire test loop inert during a dry run.
proof_check = $(MAKE) --no-print-directory proof-check
