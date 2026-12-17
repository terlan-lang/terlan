//! The persistent entry is a syntax summary, never a resolved graph.
use super::*;
use terlan_source_cache::CacheStatus::{Hit, Miss};

const CHILD: &str = "module fixture.Child. import fixture.Base.{Base}. pub struct Child includes Base { tag: Int }. pub read(child: Child): Int -> child.tag. pub read(): Int -> 2.";

#[test]
fn provider_entries_bind_revision_path_imports_and_source() {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("artifacts");
    let first = dir.path().join("Child.terl");
    let other = dir.path().join("copy/Child.terl");
    let check = |revision: &[u8], path: &Path, text: &str, expected| {
        let cache = DiskSourceCache::open(&database, revision, 16, 1024 * 1024).unwrap();
        let mut scan = cache.scan();
        let (entry, status) = provider_entry(&mut scan, path, text).unwrap();
        assert_eq!(status, expected);
        let syntax =
            super::super::super::parse_source_as_syntax_output(&path.to_string_lossy(), text)
                .unwrap();
        assert_eq!(
            entry.imports,
            crate::commands::source_layout::syntax_module_source_provider_identities(&syntax)
        );
        assert_eq!(
            entry.provider.interface,
            syntax_module_output_to_interface(&syntax)
        );
        assert_eq!(entry.provider.includes, Some(syntax));
        for arity in [0, 1] {
            assert!(entry
                .provider
                .interface
                .functions
                .contains_key(&("read".to_owned(), arity)));
        }
        scan.finish();
    };
    check(b"revision-a", &first, CHILD, Miss);
    check(b"revision-a", &first, CHILD, Hit);
    check(b"revision-a", &other, CHILD, Miss);
    check(
        b"revision-a",
        &first,
        &CHILD.replace("-> 2.", "-> 3."),
        Miss,
    );
    check(
        b"revision-a",
        &first,
        &CHILD.replace("fixture.Base", "fixture.Other"),
        Miss,
    );
    check(b"revision-b", &first, CHILD, Miss);
    check(b"revision-b", &first, CHILD, Hit);
}

#[test]
fn cached_import_scan_preserves_graph_local_parent_expansion() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Child.terl");
    let open = || super::super::super::source_artifacts::open(dir.path()).unwrap();
    {
        let cache = open();
        let mut scan = cache.scan();
        assert_eq!(
            FrontierInputs::cached_imports(&mut scan, &path, CHILD)
                .unwrap()
                .1,
            Miss
        );
        scan.finish();
    }
    for name in ["first", "changed"] {
        let mut inputs = FrontierInputs::default();
        inputs.set_provider_cache(Some(open()));
        inputs.capture(&path, CHILD.to_owned());
        let inputs = Arc::new(inputs);
        let base = crate::terlan_syntax::parse_module_as_syntax_output(&format!(
            "module fixture.Base. pub struct Base {{ {name}: Int }}."
        ))
        .unwrap();
        LinkInterfaces::default().with_frontier(&inputs, |worker| {
            let provider = worker.raw_provider(path.to_str().unwrap(), CHILD).unwrap();
            assert_eq!(inputs.provider_hits.load(Ordering::Relaxed), 1);
            assert_eq!(inputs.provider_parses.load(Ordering::Relaxed), 0);
            let mut graph = HashMap::from([
                (
                    base.module_name.clone(),
                    syntax_module_output_to_interface(&base),
                ),
                ("fixture.Child".into(), provider.interface.clone()),
            ]);
            let declarations = BTreeMap::from([(
                "fixture.Child".to_owned(),
                provider.includes.clone().unwrap(),
            )]);
            expand_source_interface_includes(&declarations, &mut graph);
            let fields = &graph["fixture.Child"].struct_fields["Child"];
            assert_eq!(
                fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
                [name, "tag"]
            );
            assert_eq!(provider.interface.struct_fields["Child"].len(), 1);
        });
    }
}

#[test]
fn malformed_provider_does_not_publish_imports() {
    let dir = tempfile::tempdir().unwrap();
    let cache = super::super::super::source_artifacts::open(dir.path()).unwrap();
    let path = dir.path().join("Child.terl");
    for _ in 0..2 {
        let mut scan = cache.scan();
        assert!(FrontierInputs::cached_imports(
            &mut scan,
            &path,
            "module fixture.Child. pub struct"
        )
        .is_err());
        scan.finish();
    }
    let mut scan = cache.scan();
    assert_eq!(
        FrontierInputs::cached_imports(&mut scan, &path, CHILD)
            .unwrap()
            .1,
        Miss
    );
}
