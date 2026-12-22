//! Shared identities for compiler-owned annotation paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnotationKind {
    Test,
    Benchmark,
    Pure,
    Inline,
    Intrinsic,
    Native,
    TargetVm,
    TargetJs,
    UnknownReserved,
    User,
}

impl AnnotationKind {
    /// Match complete path segments. Only compiler and target reserve a subtree.
    pub fn classify<'a>(mut path: impl Iterator<Item = &'a str>) -> Self {
        match (path.next(), path.next(), path.next()) {
            (Some("test"), None, None) => Self::Test,
            (Some("benchmark"), None, None) => Self::Benchmark,
            (Some("pure"), None, None) => Self::Pure,
            (Some("compiler"), Some("inline"), None) => Self::Inline,
            (Some("compiler"), Some("intrinsic"), None) => Self::Intrinsic,
            (Some("compiler"), Some("native"), None) => Self::Native,
            (Some("target"), Some("vm"), None) => Self::TargetVm,
            (Some("target"), Some("js"), None) => Self::TargetJs,
            (Some("compiler" | "target"), _, _) => Self::UnknownReserved,
            _ => Self::User,
        }
    }
}
