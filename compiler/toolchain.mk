# Only an explicitly supplied native seed or the trusted VM and image
# can rebuild these tools. No Cargo or system compiler fallback.
.DEFAULT_GOAL := build
.PHONY: build seed test test-image test-direct test-saved test-sources check
build:
	@bash compiler/build.sh $(if $(filter seed,$(MAKECMDGOALS)),--seed)

# Package the exact pair validated under the build lock.
seed: build

test: build
	@bash compiler/test.sh native

test-image: build
	@bash compiler/test.sh image

test-sources: build
	@bash compiler/test.sh sources

test-direct: build
	@bash compiler/test.sh direct

test-saved: build
	@bash compiler/test.sh saved

# Run each gate even if an earlier test process reports a failure.
check: build
	@status=0; for mode in native image direct saved; do \
		bash compiler/test.sh "$$mode" || status=1; \
	done; \
	$(proof_check) || status=1; exit $$status

# Keep the entire test loop inert during a dry run.
proof_check = $(MAKE) --no-print-directory proof-check
