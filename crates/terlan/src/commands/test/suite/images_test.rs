use super::*;

#[test]
fn split_only_an_oversized_application_before_execution() {
    const LIMIT: &str = "native_ir.application_specialization_budget";
    let cases = [(0, 0), (0, 1), (1, 0), (2, 0), (2, 1)];
    let mut images = TestImages::new(&cases);
    let all = images.next().unwrap();
    assert!(!images.retry_smaller(all, "native_ir.specialization_limit"));
    assert!(!images.retry_smaller(all, "native_ir.generic_argument"));
    assert!(images.retry_smaller(all, LIMIT));
    assert_eq!(images.next().unwrap(), &cases[..2]);
    assert!(images.has_pending_images());
    let remaining = images.next().unwrap();
    assert!(images.retry_smaller(remaining, LIMIT));
    assert!(images.has_pending_images());
    let single = images.next().unwrap();
    assert_eq!(single, &cases[2..3]);
    assert!(!images.retry_smaller(single, LIMIT));
    assert_eq!(images.next().unwrap(), &cases[3..]);
    assert!(!images.has_pending_images());
    assert!(images.next().is_none());
}

#[test]
fn even_one_large_module_preserves_order_without_dropping_cases() {
    let cases = (0..2 * TARGET_ROOTS + 1)
        .map(|test| (0, test))
        .collect::<Vec<_>>();
    let images = TestImages::new(&cases).collect::<Vec<_>>();
    assert!(images
        .iter()
        .all(|tests| !tests.is_empty() && tests.len() <= TARGET_ROOTS));
    assert_eq!(images.concat(), cases);
    assert!(TestImages::new(&[]).next().is_none());
}
