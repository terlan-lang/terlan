//! Physical representations belong to specific standard declarations.
//! Bare constructors also occur in compiler-generated intrinsic signatures.

use crate::terlan_typeck::{CoreTupleTypeElem, CoreType};

/// Early overload inference and final storage must agree on callback arity.
/// Only a qualified standard Callable has a checked effect row. The row
/// constrains admission and never becomes a runtime argument.
pub(super) fn callable_arrow(constructor: &str, args: &[CoreType]) -> Option<CoreType> {
    match (constructor, args) {
        (
            crate::terlan_hir::CALLABLE_MODULE | crate::terlan_hir::CALLABLE_TYPE_PATH,
            [domain, result, _effects],
        ) => {
            let params = match domain {
                CoreType::Tuple(items) => items
                    .iter()
                    .map(|item| match item {
                        CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => {
                            ty.clone()
                        }
                    })
                    .collect(),
                CoreType::Named(name) if CoreType::is_unit_name(name) => Vec::new(),
                ty => vec![ty.clone()],
            };
            Some(CoreType::Arrow {
                params,
                return_type: Box::new(result.clone()),
            })
        }
        _ => None,
    }
}

/// Keep source contracts intact when inspecting a callable before alias expansion.
pub(super) fn invocation(ty: &CoreType) -> std::borrow::Cow<'_, CoreType> {
    if let CoreType::Apply { constructor, args } = ty {
        if let Some(arrow) = callable_arrow(constructor, args) {
            return std::borrow::Cow::Owned(arrow);
        }
    }
    std::borrow::Cow::Borrowed(ty)
}

/// Calls can change from a lexical name to a computed callee as lowering
/// proceeds. Project the same result contract in either representation.
pub(super) fn invocation_result(ty: &CoreType, arity: usize) -> Option<CoreType> {
    match invocation(ty).as_ref() {
        CoreType::Arrow {
            params,
            return_type,
        } if params.len() == arity => Some((**return_type).clone()),
        _ => None,
    }
}

/// Recognize the standard byte buffer across intrinsic and imported signatures.
pub(super) fn bytes(name: &str) -> bool {
    matches!(
        name,
        "Bytes" | "std.binary.Bytes" | "std.vm.Bytes" | "std.vm.Bytes.Bytes"
    )
}

/// A user-defined record can share the last segment of any standard name.
pub(super) fn binary(name: &str) -> bool {
    matches!(
        name,
        "Binary"
            | "BitString"
            | "std.binary.Binary"
            | "std.vm.BitString"
            | "std.vm.BitString.BitString"
    )
}

pub(super) fn process_scalar(name: &str) -> bool {
    matches!(
        name,
        "Timer"
            | "ExitReason"
            | "SchedulingClass"
            | "std.vm.Process.Timer"
            | "std.vm.Process.ExitReason"
            | "std.vm.Process.SchedulingClass"
    )
}

pub(super) fn effect(name: &str) -> bool {
    matches!(
        name,
        "Effect" | "std.core.Effect" | "std.core.Effect.Effect"
    )
}

/// Checked applications can retain a short standard name or either
/// qualified spelling. A provider's own type always keeps its owner.
pub(super) fn option(name: &str) -> bool {
    matches!(
        name,
        "Option" | "std.core.Option" | "std.core.Option.Option"
    )
}

pub(super) fn result(name: &str) -> bool {
    matches!(
        name,
        "Result" | "std.core.Result" | "std.core.Result.Result"
    )
}

pub(super) fn tagged_application(name: &str, arity: usize) -> bool {
    match arity {
        1 => option(name),
        2 => result(name),
        _ => false,
    }
}

pub(super) fn list(name: &str) -> bool {
    matches!(
        name,
        "List" | "std.collections.List" | "std.collections.List.List"
    )
}

/// Intrinsic and qualified standard lists carry the same element contract.
pub(super) fn list_element(ty: &CoreType) -> Option<&CoreType> {
    match ty {
        CoreType::List(element) => Some(element),
        CoreType::Apply { constructor, args } if list(constructor) && args.len() == 1 => {
            Some(&args[0])
        }
        _ => None,
    }
}

pub(super) fn set(name: &str) -> bool {
    matches!(
        name,
        "Set" | "std.collections.Set" | "std.collections.Set.Set"
    )
}

/// Reduce only known standard spellings when interpreting a self-host ABI type.
/// A qualified application name stays qualified even when its suffix is built in.
pub(super) fn primitive_name(name: &str) -> &str {
    if CoreType::is_qualified_string_name(name) {
        return "String";
    }
    if bytes(name) {
        return "Bytes";
    }
    if binary(name) {
        return if name.ends_with("BitString") {
            "BitString"
        } else {
            "Binary"
        };
    }
    match name.strip_prefix("std.core.") {
        Some(primitive @ ("Unit" | "Bool" | "Int" | "Float" | "Atom" | "Never")) => primitive,
        _ => name,
    }
}

pub(super) fn mailbox_handle(name: &str) -> bool {
    matches!(
        name,
        "Process"
            | "Entry"
            | "Monitor"
            | "std.vm.Process"
            | "std.vm.Process.Process"
            | "std.vm.Process.Entry"
            | "std.vm.Process.Monitor"
    )
}

pub(super) fn process_handle(name: &str) -> bool {
    mailbox_handle(name)
        || matches!(
            name,
            "ResourceKind" | "Resource" | "std.vm.Process.ResourceKind" | "std.vm.Process.Resource"
        )
}

/// A process handle stores a VM identifier. Its protocol participates in
/// type checking and mailbox selection, but no value of that type resides
/// in the handle. Message[T] and ordinary applications still carry values.
pub(super) fn stored_arguments<'a, T>(constructor: &str, args: &'a [T]) -> &'a [T] {
    if args.len() == 1 && process_handle(constructor) {
        &[]
    } else {
        args
    }
}

pub(super) fn message(name: &str) -> bool {
    matches!(
        name,
        "Message" | "std.vm.Message" | "std.vm.Message.Message"
    )
}

pub(super) fn map(name: &str) -> bool {
    matches!(
        name,
        "Map" | "std.collections.Map" | "std.collections.Map.Map"
    )
}

/// Both Core IR and the self-hosted ABI must identify the declaration
/// before checking arity or assigning a physical collection layout.
pub(super) enum Collection<'a, T> {
    List(&'a T),
    Map(&'a T, &'a T),
    Set(&'a T),
    InvalidArity,
    Other,
}

pub(super) fn collection<'a, T>(name: &str, args: &'a [T]) -> Collection<'a, T> {
    match args {
        [element] if list(name) => Collection::List(element),
        [key, value] if map(name) => Collection::Map(key, value),
        [element] if set(name) => Collection::Set(element),
        _ if list(name) || map(name) || set(name) => Collection::InvalidArity,
        _ => Collection::Other,
    }
}

pub(super) fn iterator(name: &str) -> bool {
    matches!(
        name,
        "Iterator" | "std.collections.Iterator" | "std.collections.Iterator.Iterator"
    )
}

pub(super) fn iterator_element(ty: &CoreType) -> Option<&CoreType> {
    match ty {
        CoreType::Apply { constructor, args } if iterator(constructor) && args.len() == 1 => {
            args.first()
        }
        _ => None,
    }
}

pub(super) fn set_element(ty: &CoreType) -> Option<&CoreType> {
    match ty {
        CoreType::Apply { constructor, args } if set(constructor) && args.len() == 1 => {
            args.first()
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::compiler::native_ir::{
        native_type, source_constructor_test::check_sources, NativeType,
    };
    use crate::terlan_typeck::CoreType;

    #[test]
    fn collection_suffixes_cannot_admit_open_user_applications() {
        for name in [
            "Array", "List", "Map", "Set", "Option", "Result", "Iterator",
        ] {
            let apply = |item| CoreType::Apply {
                constructor: format!("user.collections.{name}"),
                args: vec![item],
            };
            assert!(matches!(
                NativeType::from_core(&apply(CoreType::String)),
                Some(NativeType::ManagedRef(_))
            ));
            for unbound in [
                CoreType::Dynamic,
                CoreType::Term,
                CoreType::Named("T".into()),
            ] {
                assert_eq!(NativeType::from_core(&apply(unbound)), None);
            }
        }
    }

    #[test]
    fn standard_sum_identities_require_their_declared_owner_and_arity() {
        use super::tagged_application;
        use crate::compiler::native_ir::collection_values::applied_variant_payload;
        for (short, arity, tag) in [("Option", 1, "some"), ("Result", 2, "ok")] {
            for name in [
                short.to_owned(),
                format!("std.core.{short}"),
                format!("std.core.{short}.{short}"),
                format!("provider.{short}"),
                format!("provider.std.core.{short}.{short}"),
            ] {
                let standard = !name.starts_with("provider.");
                assert_eq!(tagged_application(&name, arity), standard);
                assert!(!tagged_application(&name, 3 - arity));
                let ty = CoreType::Apply {
                    constructor: name,
                    args: vec![CoreType::String; arity],
                };
                assert_eq!(
                    applied_variant_payload(&ty, tag),
                    standard.then_some(&CoreType::String)
                );
                assert_eq!(
                    applied_variant_payload(&ty, "error"),
                    (standard && arity == 2).then_some(&CoreType::String)
                );
            }
        }
    }

    #[test]
    fn only_standard_collections_enforce_collection_arity() {
        use super::{collection, Collection};
        for short in ["List", "Map", "Set"] {
            for name in [
                short.to_owned(),
                format!("std.collections.{short}"),
                format!("std.collections.{short}.{short}"),
            ] {
                assert!(matches!(
                    collection::<()>(&name, &[]),
                    Collection::InvalidArity
                ));
                match short {
                    "List" => assert!(matches!(collection(&name, &[1]), Collection::List(1))),
                    "Map" => assert!(matches!(collection(&name, &[1, 2]), Collection::Map(1, 2))),
                    "Set" => assert!(matches!(collection(&name, &[1]), Collection::Set(1))),
                    _ => unreachable!(),
                }
            }
            let user = format!("user.collections.{short}");
            for args in [&[][..], &[1], &[1, 2]] {
                assert!(matches!(collection(&user, args), Collection::Other));
            }
        }
    }

    #[test]
    fn user_records_keep_fields_when_named_like_standard_handles() {
        check_sources(&[r#"
module user_records.
pub struct Map[K, V] { key: K, value: V }.
pub struct Entry[T] { number: Int, item: T }.
pub struct Message[T] { item: T }.
pub struct Iterator[T] { item: T }.

choose[T](items: List[Entry[T]], fallback: T): T ->
    case items { [] -> fallback; [first | _] -> first.item }.
read[T](items: List[Message[T]], fallback: T): T ->
    case items { [] -> fallback; [first | _] -> first.item }.
current[T](items: List[Iterator[T]], fallback: T): T ->
    case items { [] -> fallback; [first | _] -> first.item }.

payload[K, V](item: Map[K, V]): V ->
    case item { Map {value: found} -> found; _ -> item.value }.

pub check(): Bool ->
    payload(Map {key: 1, value: 42}) == 42
        and choose([Entry {number: 0, item: 12}], 42) == 12
        and read([Message {item: 23}], 42) == 23
        and current([Iterator {item: 34}], 42) == 34.
"#]);
    }

    #[test]
    fn standard_handles_and_collections_keep_their_physical_types() {
        let applied = |name: &str| {
            let ty = CoreType::Apply {
                constructor: name.to_owned(),
                args: vec![CoreType::String],
            };
            native_type(Some(&ty), &ty.contract_text())
        };
        for handle in ["Process", "Entry", "Monitor", "ResourceKind", "Resource"] {
            assert_eq!(applied(handle), Some(NativeType::Int));
            assert_eq!(
                applied(&format!("std.vm.Process.{handle}")),
                Some(NativeType::Int)
            );
            assert!(matches!(
                applied(&format!("user.Process.{handle}")),
                Some(NativeType::ManagedRef(_))
            ));
        }
        assert_eq!(
            applied("std.vm.Message.Message"),
            Some(NativeType::StringRef)
        );
        assert!(matches!(
            applied("user.Message.Message"),
            Some(NativeType::ManagedRef(_))
        ));
        let list = CoreType::List(Box::new(CoreType::String));
        let storage = native_type(Some(&list), &list.contract_text());
        assert!(matches!(storage, Some(NativeType::ManagedRef(_))));
        assert_eq!(applied("std.collections.Iterator.Iterator"), storage);
        assert_ne!(applied("user.Iterator.Iterator"), storage);
    }
}
