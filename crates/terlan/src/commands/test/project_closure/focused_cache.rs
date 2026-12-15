use super::TestProjectContext;
use std::path::PathBuf;

/// Focused tests only publish the reachable subset of this inventory.
/// Keep that mutable subset separate from standalone bundles, directory
/// builds and other projects using the same explicit cache. The project
/// root is canonical and the ordered compilation roots define its scope.
pub(in crate::commands::test) fn focused_cache_dir(context: &TestProjectContext) -> PathBuf {
    use sha2::{Digest, Sha256};

    let mut digest = Sha256::new();
    for root in std::iter::once(&context.project_root).chain(&context.compilation_source_roots) {
        let bytes = root.as_os_str().as_encoded_bytes();
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    }
    let key: String = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    context.cache_dir.join("focused-v1").join(key)
}

#[cfg(test)]
mod focused_inventory_tests {
    use super::super::prepare_project_source_interface_closure;
    use super::*;
    use crate::CliState;

    #[test]
    fn removed_test_leaves_live_unimported_sibling_and_other_projects_intact() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("first");
        std::fs::create_dir_all(root.join("probe")).unwrap();
        let mut context = TestProjectContext {
            project_root: root.clone(),
            compilation_source_roots: vec![root.clone()],
            coverage_source_roots: vec![root.clone()],
            cache_dir: dir.path().join("shared"),
            native_helper_environment: vec![],
            native_helper_candidates: vec![],
        };
        let first = focused_cache_dir(&context);
        context.project_root = dir.path().join("second");
        let second = focused_cache_dir(&context);
        assert_ne!(first, second);
        context.project_root = root.clone();
        context.cache_dir = first.clone();
        let state = CliState {
            cache_dir: Some(first.clone()),
            incremental: true,
            ..CliState::default()
        };
        for module in ["OldTest", "SiblingTest"] {
            let file = root.join("probe").join(format!("{module}.terl"));
            std::fs::write(
                &file,
                format!("module probe.{module}. pub works(): Bool -> true."),
            )
            .unwrap();
            for cache in [&first, &second] {
                crate::commands::interface_cache::publish_checked_source(
                    cache,
                    &file,
                    &crate::commands::interface_cache::InterfacePublication {
                        module: format!("probe.{module}"),
                        interface: format!("module probe.{module}. pub works(): Bool."),
                        manifest: None,
                    },
                )
                .unwrap();
            }
        }
        std::fs::remove_file(root.join("probe/OldTest.terl")).unwrap();
        let current = root.join("probe/NewTest.terl");
        let source = "module probe.NewTest. pub works(): Bool -> true.";
        std::fs::write(&current, source).unwrap();
        prepare_project_source_interface_closure(
            &context,
            &state,
            current.to_str().unwrap(),
            source,
        )
        .unwrap();
        use crate::commands::interface_cache::read_interface;
        assert!(read_interface(&first, "probe.OldTest").is_none());
        assert!(read_interface(&first, "probe.SiblingTest").is_some());
        assert!(read_interface(&second, "probe.OldTest").is_some());
    }
}
