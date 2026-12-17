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
    for depth in [0, 23, 24, 25, 47, 48, 49, 71, 72, 73, 95, 96, 97] {
        let syntax = chain(depth);
        assert_eq!(Segments::split(syntax.clone()).restore().unwrap(), syntax);
    }
    let mut missing = Segments::split(chain(65));
    assert!(missing.levels[1].pop().is_some());
    assert!(missing.restore().is_none());
    let mut extra = Segments::split(chain(1));
    extra.levels[0].push(Expr::placeholder());
    assert!(extra.restore().is_none());
}

#[test]
fn disk_hit_reconstructs_the_same_bodies_and_invalidates_edits() {
    use super::super::{open, parse_with_status, CacheStatus};
    let root = tempfile::tempdir().unwrap();
    let operands = vec!["true"; 200].join(" and ");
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
    broken.levels[0].push(Expr::placeholder());
    cache
        .get_or_try_insert(path.as_bytes(), source.as_bytes(), || Ok::<_, ()>(broken))
        .unwrap();
    let expected = crate::terlan_syntax::parse_module_as_syntax_output(source).unwrap();
    assert_eq!(
        parse_with_status(Some(&cache), path, source).unwrap(),
        (expected, CacheStatus::Miss)
    );
}

#[test]
fn nested_branch_and_field_chains_survive_a_fresh_process_cache() {
    use super::super::{open, parse_with_status, CacheStatus};
    let root = tempfile::tempdir().unwrap();
    let operands = vec!["true"; 100].join(" and ");
    let source = format!(
        "module fixture.Nested.\npub struct Flag {{ value: Bool }}.\n\
         pub choose(ok: Bool): Flag -> if {{ ok -> Flag {{ value: {operands} }}; \
         _ -> Flag {{ value: false and ({operands}) }} }}.\n"
    );
    let expected = crate::terlan_syntax::parse_module_as_syntax_output(&source).unwrap();
    let raw = serde_json::to_vec(&expected).unwrap();
    assert!(serde_json::from_slice::<SyntaxModuleOutput>(&raw).is_err());
    for status in [CacheStatus::Miss, CacheStatus::Hit] {
        let cache = open(root.path()).unwrap();
        let (actual, observed) =
            parse_with_status(Some(&cache), "fixture/Nested.terl", &source).unwrap();
        assert_eq!(observed, status);
        assert_eq!(actual, expected);
    }
}

#[test]
fn refuses_overwriting_existing_syntax_at_an_attachment_point() {
    let mut parts = Segments::split(chain(63));
    let mut touched = false;
    boundary(&mut parts.module, None, |expr| {
        expr.text = Some("unexpected".into());
        touched = true;
    });
    assert!(touched);
    assert!(parts.restore().is_none());
}
