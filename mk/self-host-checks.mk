# One public closeout owns the typed capability surface, generated std
# contracts, thin Make dispatch, browser-manifest
# consumers, documentation validation, and release-promotion orchestration.
# Every prerequisite reuses the compiler and sealed images from the shared
# bootstrap boundary.
terlan-self-validation-check: \
	terlan-self-validation-clean-checkout-check \
	terlan-self-validation-capabilities-check \
	terlan-make-recipe-thinness-check \
	stdlib-summary-drift-check \
	stdlib-native-artifacts-check \
	stdlib-rust-backed-manifest-check \
	stdlib-release-manifest-check \
	docs-light-check \
	browser-package-preflight \
	web-profile-preflight \
	release-promotion-pipeline-check
	@echo "[terlan-self-validation] direct-AOT validation passed without unapproved host scripts"


# Runs the sealed self-validation-checkout image against the repository root.
terlan-self-validation-clean-checkout-check: terlan-self-validation-checkout-bootstrap
	$(TERLAN_SELF_VALIDATION_CHECKOUT) "$(CURDIR)"


