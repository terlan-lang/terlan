//! Explicit development and release policy for native object generation.

/// Native code-generation policy selected by the build command or runtime tool.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NativeCodegenPolicy {
    /// Fast code generation with independently reusable module objects.
    Development,
    /// Preserve source calls when the caller requested explicit declaration coverage.
    DeclarationCoverage,
    /// Speed-optimized generated code with modular units for live serving.
    Serve,
    /// Speed-optimized whole-application code generation and optimized linking.
    Release,
    /// Release optimization and linking with independently reusable module objects.
    IncrementalRelease,
}

impl NativeCodegenPolicy {
    /// Select the object layout before looking up any cached image or IR.
    pub(crate) fn for_build(self, incremental: bool) -> Self {
        match (self, incremental) {
            (Self::Release, true) => Self::IncrementalRelease,
            _ => self,
        }
    }

    /// Both release layouts produce the same public bundle format.
    pub(crate) fn is_release(self) -> bool {
        matches!(self, Self::Release | Self::IncrementalRelease)
    }

    /// Returns the stable cache identity for this policy.
    pub(crate) fn cache_identity(self) -> &'static str {
        match self {
            Self::Development => "development-cranelift-none-modular-link-v1",
            Self::DeclarationCoverage => "coverage-cranelift-none-modular-link-v1",
            Self::Serve => "serve-cranelift-speed-modular-link-v1",
            Self::IncrementalRelease => "release-cranelift-speed-modular-link-v1",
            Self::Release => "release-cranelift-speed-whole-application-link-v1",
        }
    }

    /// Returns the Cranelift optimization level selected by this policy.
    pub(super) fn cranelift_opt_level(self) -> &'static str {
        match self {
            Self::Development | Self::DeclarationCoverage => "none",
            Self::Serve | Self::Release | Self::IncrementalRelease => "speed",
        }
    }

    /// Reports whether independently cacheable module objects are preferred.
    pub(crate) fn uses_incremental_module_units(self) -> bool {
        matches!(
            self,
            Self::Development | Self::DeclarationCoverage | Self::Serve | Self::IncrementalRelease
        )
    }

    /// Reports whether the final native linker should optimize the image.
    pub(crate) fn optimizes_link(self) -> bool {
        self.is_release()
    }
}
