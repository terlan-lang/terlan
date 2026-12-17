use super::*;

/// Imported functional traits must select the explicitly requested List instance.
#[test]
fn imported_functional_traits_resolve_list_instances() {
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(
        r#"
module list_trait_dispatch.
import std.collections.List.
import std.core.Functional.{Functor, Monad}.
increment(value: Int): Int -> value + 1.
duplicate(value: Int): List[Int] -> [value, value].
pub mapped(values: List[Int]): List[Int] -> values.map(increment).
pub flattened(values: List[Int]): List[Int] -> values.flat_map(duplicate).
"#,
    )
    .expect("parse imported List trait calls");
    let interfaces = crate::terlan_hir::checked_in_std_interfaces_for_module(&syntax);
    let resolved =
        crate::terlan_hir::resolve_syntax_module_output_with_interfaces(&syntax, &interfaces)
            .module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
}

/// Calls with identical value arguments but different explicit targets cannot
/// share a trait-dispatch cache entry.
#[test]
fn interfaces_are_not_callable_for_associated_methods() {
    let diagnostics = check_syntax_output(
        r#"
module explicit_trait_cache.
pub trait Default[T] { value(): T. }.
pub impl Default[Int] for Int { value(): Int -> 42. }.
pub impl Default[Bool] for Bool { value(): Bool -> true. }.
pub integer(): Int -> Default[Int].value().
pub boolean(): Bool -> Default[Bool].value().
"#,
    );
    assert_eq!(
        diagnostics
            .iter()
            .filter(|diagnostic| diagnostic
                .message
                .contains("trait `Default` is not callable"))
            .count(),
        2,
        "{diagnostics:#?}"
    );
}

/// Verifies local trait impl dispatch works for imported HKT constructors.
///
/// Inputs:
/// - A provider interface exporting a binary opaque `Map[K, V]` constructor.
/// - A consumer module defining and implementing `SecondMap[F[_, _]]` for
///   that imported constructor.
/// - A `SecondMap[Map].map` call over `Map[Binary, Int]`.
///
/// Output:
/// - No diagnostics; candidate filtering and final method inference both use
///   the provider-qualified `provider_map.Map` type.
///
/// Transformation:
/// - Prevents trait dispatch from accepting an imported constructor candidate
///   during matching and then rejecting the same candidate during function
///   unification because its scheme still contains the local import name.
#[test]
pub(super) fn syntax_output_resolves_local_hkt_trait_impl_for_imported_constructor() {
    let interface_source = "\
module provider_map.\n\
\n\
pub opaque type Map[K, V].\n\
\n\
pub new[K, V](): Map[K, V].\n\
";
    let diagnostics = check_syntax_output_with_interface(
        "\
module imported_constructor_hkt_trait_impl_dispatch.\n\
\n\
import provider_map.{Map, new}.\n\
\n\
import provider_map.Map.\n\
\n\
pub trait SecondMap[F[_, _]] {\n\
    (value: F[K, V]) map[K, V, U](f: (V) -> U): F[K, U].\n\
}.\n\
\n\
pub impl SecondMap for Map {\n\
    (value: Map[K, V]) map(f: (V) -> U): Map[K, U] ->\n\
        new().\n\
}.\n\
\n\
pub inc(value: Int): Int ->\n\
    value + 1.\n\
\n\
pub demo(value: Map[Binary, Int]): Map[Binary, Int] ->\n\
    value.map(inc).\n\
",
        interface_source,
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies HKT trait inheritance supports monadic abstractions.
///
/// Inputs:
/// - `Functor`, `Apply`, and `Monad` traits parameterized by a unary
///   type constructor.
/// - An `Option` implementation of `Monad`.
/// - A `Monad.flat_map` call from source.
///
/// Output:
/// - No diagnostics; inherited HKT traits and the concrete `Option`
///   implementation remain type-correct.
///
/// Transformation:
/// - Locks the standard advanced-FP hierarchy shape before the same contracts
///   are exposed from std.
#[test]
pub(super) fn syntax_output_resolves_hkt_monad_trait_hierarchy_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module hkt_monad_trait_hierarchy.\n\
\n\
pub type None = Atom[\"none\"].\n\
pub type Some[T] = {Atom[\"some\"], value: T}.\n\
pub type Option[T] = None | Some[T].\n\
\n\
pub trait Functor[F[_]] {\n\
    (value: F[A]) map[A, B](f: (A) -> B): F[B].\n\
}.\n\
\n\
pub trait Apply[F[_]] extends Functor[F] {\n\
    (f: F[(A) -> B]) apply[A, B](value: F[A]): F[B].\n\
}.\n\
\n\
pub trait Monad[F[_]] extends Apply[F] {\n\
    (value: F[A]) flat_map[A, B](f: (A) -> F[B]): F[B].\n\
}.\n\
\n\
pub impl Monad for Option {\n\
    (value: Option[A]) map(f: (A) -> B): Option[B] ->\n\
        case value {\n\
            None -> None;\n\
            Some(x) -> Some(f(x))\n\
        }.\n\
\n\
    (f: Option[(A) -> B]) apply(value: Option[A]): Option[B] ->\n\
        case f {\n\
            None -> None;\n\
            Some(unwrapped) ->\n\
                case value {\n\
                    None -> None;\n\
                    Some(x) -> Some(unwrapped(x))\n\
                }\n\
        }.\n\
\n\
    (value: Option[A]) flat_map(f: (A) -> Option[B]): Option[B] ->\n\
        case value {\n\
            None -> None;\n\
            Some(x) -> f(x)\n\
        }.\n\
}.\n\
\n\
pub positive(value: Int): Option[Int] ->\n\
    Some(value).\n\
\n\
pub demo(value: Option[Int]): Option[Int] ->\n\
    value.flat_map(positive).\n\
",
    );

    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_rejects_explicit_trait_impl_method_call_without_impl_on_formal_path() {
    let diagnostics = check_syntax_output(
        "\
module explicit_trait_impl_dispatch_missing.\n\
pub trait Identity[T] {\n\
    (value: T) id(): T.\n\
}.\n\
\n\
pub struct ExternalUser {\n\
    name: String\n\
}.\n\
\n\
pub roundtrip(value: ExternalUser): ExternalUser ->\n\
    value.id().\n\
",
    );

    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("no impl for trait method Identity.id")),
        "diagnostics: {:?}",
        diagnostics
    );
}

#[test]
pub(super) fn syntax_output_implements_trait_methods_are_synthesized_for_calls() {
    let diagnostics = check_syntax_output(
        "\
module implements_trait_calls.
pub trait Show[A] {
    (value: A) show(): Binary.
}.

pub struct User implements Show[User] {
    id: Int
}.

pub (user: User) show(): Binary ->
    \"user\".

pub describe(value: User): Binary ->
    value.show().
",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies imported type aliases are canonicalized on both sides of an impl.
#[test]
pub(super) fn syntax_output_accepts_short_imported_types_in_qualified_trait_impl() {
    let interface_source = "\
module provider_box.\n\
\n\
pub opaque type Box[T].\n\
";
    let diagnostics = check_syntax_output_with_interface(
        "\
module imported_trait_impl_aliases.\n\
\n\
import provider_box.{Box}.\n\
\n\
pub trait Visit[C, T] {\n\
    (collection: C) visit(callback: (T) -> Box[T]): Box[T].\n\
}.\n\
\n\
pub impl Visit[T] for provider_box.Box[T] {\n\
    (collection: Box[T]) visit(callback: (T) -> Box[T]): Box[T] ->\n\
        collection.\n\
}.\n\
",
        interface_source,
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

#[test]
fn primary_type_in_local_alias_keeps_its_owner_with_or_without_its_interface() {
    let contract = r#"
module catalog.Storage.
pub struct Loaded[Item] { value: Item }.
pub trait Load[Provider, Item] {
    (provider: Provider) load(): Loaded[Item].
}.
"#;
    let product = r#"
module catalog.Product.
import catalog.Storage.{Load, Loaded}.
pub struct Product { quantity: Int }.
pub struct Stock { available: Int }.
pub type Snapshot = Loaded[Product].
pub impl Load[Product] for Stock {
    (provider: Stock) load(): Snapshot ->
        Loaded(value = Product(quantity = provider.available)).
}.
"#;
    for interfaces in [vec![contract], vec![contract, product]] {
        let errors = check_syntax_output_with_interfaces(product, &interfaces);
        assert!(errors.is_empty(), "{errors:#?}");
    }

    let wrong = product.replace("Load[Product] for Stock", "Load[Stock] for Stock");
    let errors = check_syntax_output_with_interfaces(&wrong, &[contract, &wrong]);
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("method `load` return type")),
        "{errors:#?}"
    );
}

/// Verifies a resolved negative fact is accepted without granting conformance.
#[test]
pub(super) fn syntax_output_accepts_resolved_negative_trait_impl() {
    let diagnostics = check_syntax_output(
        "\
module negative_trait_impl_resolved.\n\
\n\
pub opaque type SecretKey.\n\
\n\
pub trait JsonEncode[T] {\n\
    (value: T) encode(): String.\n\
}.\n\
\n\
pub impl not JsonEncode[SecretKey].\n\
",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies visible names nested inside a generic denial target resolve.
#[test]
pub(super) fn syntax_output_accepts_nested_negative_trait_impl_target() {
    let diagnostics = check_syntax_output(
        "module nested_negative_target.\n\
pub opaque type SecretKey.\n\
pub opaque type Box[T].\n\
pub trait JsonEncode[T] { (value: T) encode(): String. }.\n\
pub impl not JsonEncode[Box[SecretKey]].\n",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies negative facts resolve only declared traits.
#[test]
pub(super) fn syntax_output_rejects_unknown_negative_trait_impl() {
    let diagnostics = check_syntax_output(
        "module negative_unknown_trait.\n\
pub opaque type SecretKey.\n\
pub impl not JsonEncode[SecretKey].\n",
    );

    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message == "unknown trait `JsonEncode` in negative impl"),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies unknown names nested inside a negative target are rejected.
#[test]
pub(super) fn syntax_output_rejects_unknown_negative_trait_impl_target() {
    let diagnostics = check_syntax_output(
        "module negative_unknown_target.\n\
pub opaque type Box[T].\n\
pub trait JsonEncode[T] { (value: T) encode(): String. }.\n\
pub impl not JsonEncode[Box[Missing]].\n",
    );

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic.message
            == "unknown type `Missing` in negative impl target `Box[Missing]`"),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies imported trait and type names resolve through ordinary imports.
#[test]
pub(super) fn syntax_output_accepts_imported_negative_trait_impl_target() {
    let diagnostics = check_syntax_output_with_interface(
        "module imported_negative_target.\n\
import negative_provider.{SecretKey}.\n\
pub trait JsonEncode[T] { (value: T) encode(): String. }.\n\
pub impl not JsonEncode[SecretKey].\n",
        "module negative_provider.\n\
pub opaque type SecretKey.\n\
",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies a public provider denial blocks a consumer-side positive impl.
#[test]
pub(super) fn syntax_output_rejects_positive_impl_conflicting_with_imported_negative_impl() {
    let diagnostics = check_syntax_output_with_interface(
        "module imported_negative_conflict.\n\
import negative_provider.{JsonEncode, SecretKey}.\n\
pub impl JsonEncode for SecretKey {\n\
    (value: SecretKey) encode(): String -> \"secret\".\n\
}.\n",
        "module negative_provider.\n\
pub opaque type SecretKey.\n\
pub trait JsonEncode[T] { (value: T) encode(): String. }.\n\
pub impl not JsonEncode[SecretKey].\n",
    );

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic.message
            == "conflicting positive and imported negative trait impls for `JsonEncode[negative_provider.SecretKey] for negative_provider.SecretKey`"),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies private provider denials remain isolated to their defining module.
#[test]
pub(super) fn syntax_output_accepts_positive_impl_when_imported_negative_impl_is_private() {
    let diagnostics = check_syntax_output_with_interface(
        "module private_negative_isolation.\n\
import negative_provider.{JsonEncode, SecretKey}.\n\
pub impl JsonEncode for SecretKey {\n\
    (value: SecretKey) encode(): String -> \"secret\".\n\
}.\n",
        "module negative_provider.\n\
pub opaque type SecretKey.\n\
pub trait JsonEncode[T] { (value: T) encode(): String. }.\n\
impl not JsonEncode[SecretKey].\n",
    );

    assert!(diagnostics.is_empty(), "diagnostics: {:?}", diagnostics);
}

/// Verifies an imported positive conformance blocks a local negative fact.
#[test]
pub(super) fn syntax_output_rejects_negative_impl_conflicting_with_imported_positive_impl() {
    let diagnostics = check_syntax_output_with_interface(
        "module imported_positive_conflict.\n\
import positive_provider.{JsonEncode, SecretKey}.\n\
pub impl not JsonEncode[SecretKey].\n",
        "module positive_provider.\n\
pub opaque type SecretKey.\n\
pub trait JsonEncode[T] { (value: T) encode(): String. }.\n\
pub impl JsonEncode for SecretKey {\n\
    (value: SecretKey) encode(): String.\n\
}.\n",
    );

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic.message
            == "conflicting imported positive and negative trait impls for `JsonEncode[positive_provider.SecretKey] for positive_provider.SecretKey`"),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies imported denial metadata never grants trait method dispatch.
#[test]
pub(super) fn syntax_output_rejects_method_dispatch_from_imported_negative_impl() {
    let diagnostics = check_syntax_output_with_interface(
        "module imported_negative_dispatch.\n\
import negative_provider.{JsonEncode, SecretKey}.\n\
pub encode(value: SecretKey): String -> value.encode().\n",
        "module negative_provider.\n\
pub opaque type SecretKey.\n\
pub trait JsonEncode[T] { (value: T) encode(): String. }.\n\
pub impl not JsonEncode[SecretKey].\n",
    );

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("no impl for trait method JsonEncode.encode")),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies the compact negative syntax is limited to unary trait facts.
#[test]
pub(super) fn syntax_output_rejects_non_unary_negative_trait_impl() {
    let diagnostics = check_syntax_output(
        "module negative_trait_arity.\n\
pub opaque type SecretKey.\n\
pub trait Convert[From, To] { (value: From) convert(): To. }.\n\
pub impl not Convert[SecretKey].\n",
    );

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic.message
            == "negative impl trait `Convert` expects 2 type parameter(s), found 1"),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies repeated denial facts are rejected deterministically.
#[test]
pub(super) fn syntax_output_rejects_duplicate_negative_trait_impl() {
    let diagnostics = check_syntax_output(
        "module duplicate_negative_trait.\n\
pub opaque type SecretKey.\n\
pub trait JsonEncode[T] { (value: T) encode(): String. }.\n\
pub impl not JsonEncode[SecretKey].\n\
pub impl not JsonEncode[SecretKey].\n",
    );

    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic.message
            == "duplicate negative trait impl for `JsonEncode[SecretKey] for SecretKey`"),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Verifies a type cannot both implement and deny the same trait instance.
#[test]
pub(super) fn syntax_output_rejects_positive_negative_trait_impl_conflict() {
    let diagnostics = check_syntax_output(
        "module conflicting_negative_trait.\n\
pub opaque type SecretKey.\n\
pub trait JsonEncode[T] { (value: T) encode(): String. }.\n\
pub impl JsonEncode for SecretKey {\n\
    (value: SecretKey) encode(): String -> \"secret\".\n\
}.\n\
pub impl not JsonEncode[SecretKey].\n",
    );

    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.message
        == "conflicting positive and negative trait impls for `JsonEncode[SecretKey] for SecretKey`"
        }),
        "diagnostics: {:?}",
        diagnostics
    );
}

/// Each argument of an imported generic conformance shares the same variable namespace.
#[test]
fn imported_conversion_traits_keep_key_and_value_parameters_distinct() {
    let diagnostics = check_syntax_output_with_interface(
        r#"module conversion.Consumer.
import conversion.Entries.{Table, ToTable}.
pub convert(values: List[{String, Int}]): Table[String, Int] -> values.to_table().
pub generic[V](values: List[{String, V}]): Table[String, V] -> values.to_table().
"#,
        r#"module conversion.Entries.
pub opaque type Table[K, V].
pub trait ToTable[Source, K, V] {
    (values: Source) to_table(): Table[K, V].
}.
pub impl ToTable[K, V] for List[{K, V}] {}.
"#,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// A declaration binder shadows an imported provider type of the same name.
#[test]
fn declared_implements_binder_shadows_imported_type() {
    let diagnostics = check_syntax_output_with_interface(
        r#"module collision.Consumer.
import collision.Provider.{Inspect, State}.
pub struct Holder[State] implements Inspect[Holder[State], State] {
    value: State,
}.
"#,
        r#"module collision.Provider.
pub opaque type State.
pub trait Inspect[Value, State] {}.
"#,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// A trait method binder shadows an imported provider type of the same name.
#[test]
fn declared_method_binder_shadows_imported_type() {
    let diagnostics = check_syntax_output_with_interface(
        r#"module collision.MethodConsumer.
import collision.MethodProvider.{Convert, State}.
pub struct Holder implements Convert[Holder] {}.
pub (holder: Holder) convert[State](state: State): State -> state.
"#,
        r#"module collision.MethodProvider.
pub opaque type State.
pub trait Convert[Owner] {
    (owner: Owner) convert[State](state: State): State.
}.
"#,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Declared conformance binders shadow provider types with the same names.
#[test]
fn imported_conformance_binders_shadow_provider_types() {
    let mut interface = ModuleInterface {
        module: "provider.Streaming".into(),
        ..Default::default()
    };
    interface.opaque_types.insert("State".into());
    interface.opaque_types.insert("Observation".into());
    let interfaces = HashMap::from([(interface.module.clone(), interface.clone())]);
    let generic_params = vec!["State".into(), "Observation".into()];

    assert_eq!(
        qualify_interface_trait_type_args(
            &["Observation".into(), "State".into()],
            &generic_params,
            &interface,
            &interfaces,
        ),
        vec!["Observation", "State"]
    );
    assert_eq!(
        qualify_interface_trait_type_text("State", &generic_params, &interface, &interfaces,),
        Some("State".into())
    );
}

/// Imported constructor results and imported index implementations denote the same nominal type.
#[test]
fn imported_constructors_keep_index_trait_identity() {
    let syntax = crate::terlan_syntax::parse_module_as_syntax_output(
        r#"module constructors.IndexIdentity.
import std.collections.Index.{IndexGet, IndexSet}.
import std.native.collections.Vector.
pub update(): Int ->
    let values = Vector(1, 2);
    values[0] = 42;
    values[0].
pub view(values: std.native.collections.Vector.Vector[Int]): Vector[Int] -> values.
"#,
    )
    .expect("constructor index source");
    let interfaces = crate::terlan_hir::checked_in_std_interfaces_for_module(&syntax);
    let resolved =
        crate::terlan_hir::resolve_syntax_module_output_with_interfaces(&syntax, &interfaces)
            .module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn missing_receiver_diagnostics_do_not_depend_on_cached_provider_traits() {
    let source = r#"
module app.Entry.
pub works(): Bool ->
    let value = Missing(1);
    value.validate().
"#;
    let provider = r#"
module app.Validate.
pub trait Validate[T] {
    (value: T) validate(): Bool.
}.
"#;
    let messages = |interfaces: &[&str]| {
        check_syntax_output_with_interfaces(source, interfaces)
            .into_iter()
            .map(|diagnostic| diagnostic.message)
            .collect::<Vec<_>>()
    };
    let clean = messages(&[]);
    assert!(clean
        .iter()
        .any(|message| message.contains("unknown constructor Missing")));
    assert_eq!(messages(&[provider]), clean);
}
