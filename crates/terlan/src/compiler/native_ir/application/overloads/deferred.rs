//! Defers generic trait choices until concrete instantiation.

use super::*;

/// Assigns unique internal identities to typed overloads and rewrites calls.
///
/// Source interfaces remain keyed by their public Terlan name. The native
/// application closure instead receives a distinct name for every parameter
/// vector so its compact `(name, arity)` resolver cannot merge overloads.
#[derive(Debug)]
pub(in crate::compiler::native_ir::application) struct DeferredOverloads(
    HashMap<OverloadKey, Vec<OverloadCandidate>>,
);

impl DeferredOverloads {
    /// Instantiated bodies now have concrete types and retain caller visibility.
    pub(in crate::compiler::native_ir::application) fn resolve(
        self,
        cores: &mut [CoreModule],
    ) -> NativeIrResult<()> {
        rewrite_application(cores, &self.0)
    }
}

pub(in crate::compiler::native_ir::application) fn resolve_typed_overloads(
    cores: &mut [CoreModule],
) -> NativeIrResult<DeferredOverloads> {
    let mut groups = collect_overload_groups(cores)?;
    rename_overload_declarations(cores, &groups)?;
    // A module and its namesake trait share the bare owner path. That path
    // belongs to the declared function when present. Checked trait calls use
    // distinct instance or bound owners, even when another root imports both.
    let mut dispatch = HashMap::new();
    trait_methods::collect(cores, &mut dispatch);
    if !dispatch.is_empty() {
        for core in cores.iter() {
            for function in &core.functions {
                dispatch.remove(&(core.module.clone(), function.name.clone(), function.arity));
            }
        }
        for (key, candidates) in dispatch {
            groups.entry(key).or_insert(candidates);
        }
    }
    rewrite_application(cores, &groups)?;
    Ok(DeferredOverloads(groups))
}

/// Ordinary imports and same-named trait dispatch keep distinct bodies even
/// when both providers are retained by separate roots in one application.
#[cfg(test)]
#[test]
fn selected_function_keeps_its_body_beside_same_named_trait() {
    crate::compiler::native_ir::source_constructor_test::check_source_roots(
        &[
            r#"
module priority.Direct.
import priority.Rank.{rank}.
apply(value: Int, callback: (Int) -> Int): Int -> callback(value).
pub check(): Bool -> rank(1) == 11 and apply(1, (value) -> rank(value)) == 11.
"#,
            r#"
module priority.Bound.
import priority.Rank.{Rank}.
by_trait[T: Rank[T]](value: T): Int -> value.rank().
pub check(): Bool -> by_trait(1) == 21 and by_trait(true) == 30.
"#,
            r#"
module priority.Rank.
pub trait Rank[T] { (value: T) rank(): Int. }.
pub rank(value: Int): Int -> value + 10.
pub impl Rank[Int] for Int {
    (value: Int) rank(): Int -> value + 20.
}.
pub impl Rank[Bool] for Bool {
    (_value: Bool) rank(): Int -> 30.
}.
"#,
        ],
        &[0, 1],
    );
}
