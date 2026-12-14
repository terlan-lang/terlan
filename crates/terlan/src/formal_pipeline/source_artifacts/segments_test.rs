use super::*;

fn chain(depth: usize) -> SyntaxModuleOutput {
    let operands = vec!["true"; depth + 1].join(" and ");
    let source = format!(
        "module fixture.Conditions.\npub first(): Bool -> {operands}.\npub second(): Bool -> false and ({operands}).\n"
    );
    crate::terlan_syntax::parse_module_as_syntax_output(&source).unwrap()
}

#[test]
fn long_bodies_preserve_branch_order_and_spans_across_segments() {
    let syntax = chain(124);
    let original = serde_json::to_vec(&syntax).unwrap();
    assert!(serde_json::from_slice::<SyntaxModuleOutput>(&original).is_err());
    let encoded = serde_json::to_vec(&Segments::split(syntax.clone())).unwrap();
    let decoded = serde_json::from_slice::<Segments>(&encoded).unwrap();
    assert_eq!(decoded.restore().unwrap(), syntax);
}

#[test]
fn segment_boundaries_are_lossless_and_malformed_lists_are_rejected() {
    for depth in [0, 31, 32, 33, 63, 64, 65, 95, 96, 97] {
        let syntax = chain(depth);
        assert_eq!(Segments::split(syntax.clone()).restore().unwrap(), syntax);
    }
    let mut missing = Segments::split(chain(65));
    assert!(missing.levels[1].pop().is_some());
    assert!(missing.restore().is_none());
    let mut extra = Segments::split(chain(1));
    extra.levels[0].push(Vec::new());
    assert!(extra.restore().is_none());
}

#[test]
fn disk_hit_reconstructs_the_same_bodies_and_invalidates_edits() {
    use super::super::{open, parse_with_status, CacheStatus};
    let root = tempfile::tempdir().unwrap();
    let operands = vec!["true"; 125].join(" and ");
    let source = format!("module fixture.Check.\npub check(): Bool -> {operands}.\n");
    let path = "fixture/Check.terl";
    let read = |source: &str| {
        let cache = open(root.path()).unwrap();
        parse_with_status(Some(&cache), path, source).unwrap()
    };
    let original = crate::terlan_syntax::parse_module_as_syntax_output(&source).unwrap();
    assert_eq!(read(&source), (original.clone(), CacheStatus::Miss));
    assert_eq!(read(&source), (original.clone(), CacheStatus::Hit));
    let edited = source.replacen("true", "false", 1);
    let (changed, status) = read(&edited);
    assert_eq!(status, CacheStatus::Miss);
    assert_ne!(changed, original);
    assert_eq!(read(&source), (original, CacheStatus::Hit));
}

#[test]
fn malformed_boundary_is_a_cache_miss() {
    use super::super::{open, parse_with_status, CacheStatus};
    let root = tempfile::tempdir().unwrap();
    let cache = open(root.path()).unwrap();
    let path = "fixture/Small.terl";
    let source = "module fixture.Small.\npub value(): Bool -> true.\n";
    let mut broken = Segments::split(chain(1));
    broken.levels[0].push(Vec::new());
    cache
        .get_or_try_insert(path.as_bytes(), source.as_bytes(), || Ok::<_, ()>(broken))
        .unwrap();
    let expected = crate::terlan_syntax::parse_module_as_syntax_output(source).unwrap();
    assert_eq!(
        parse_with_status(Some(&cache), path, source).unwrap(),
        (expected, CacheStatus::Miss)
    );
}
