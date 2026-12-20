use super::*;

fn canonical_callable_bounds(
    bounds: &[String],
    parameters: &[String],
) -> Vec<crate::terlan_typeck::CoreType> {
    crate::terlan_typeck::core_generic_bounds_from_texts(bounds, parameters)
        .expect("interface constraints must retain a Core representation")
}

#[test]
fn interface_head_bounds_preserve_imported_nested_and_output_obligations() {
    let source = parse_interface_module_as_syntax_output(
        r#"
module head_interface.
pub trait Functor[F[_]] { map[A](value: F[A]): F[A]. }.
pub map[F[_]: Functor[F], A](value: F[A]): F[A].
pub output[T: dependency.Transfer[T]](): T.
pub nested[T: dependency.Transfer[{first: T, second: String}]](value: T): T.
"#,
    )
    .expect("parse interface constraints");
    let original = syntax_module_output_to_interface(&source);
    let text = original.to_terlan_interface_text();
    assert!(!text.contains(")["), "{text}");
    let reparsed = parse_interface_module_as_syntax_output(&text).expect("parse head constraints");
    let restored = syntax_module_output_to_interface(&reparsed);
    assert_eq!(restored.to_terlan_interface_text(), text);
    for (key, signature) in &original.functions {
        let actual = &restored.functions[key];
        assert_eq!(actual.generic_params, signature.generic_params);
        assert_eq!(actual.return_type, signature.return_type);
        assert_eq!(
            canonical_callable_bounds(&actual.generic_bounds, &actual.generic_params),
            canonical_callable_bounds(&signature.generic_bounds, &signature.generic_params)
        );
    }
}

#[test]
fn direct_trait_parameter_interfaces_preserve_named_relationships() {
    let source = parse_module_as_syntax_output(
        r#"
module direct_interface.
pub trait Policy[Value] { (value: Value) accepts(): Bool. }.
pub trait Decode[Decoder, Value] { (decoder: Decoder) read(): Value. }.
pub trait Convert[Output, Input] { (value: Input) convert(): Output. }.
pub convert_or[I, O](fallback: O, value: Convert[O, I]): O -> value.convert().
pub decode[D, V](decoder: Decode[D, V], fallback: V): V -> decoder.read().
pub keep[T](value: Policy[T], other: T): T -> other.
pub accept(value: Policy): Bool -> value.accepts().
pub type Host.
pub (host: Host) apply(value: Policy): Bool -> value.accepts().
pub trait Compose[Owner] {
    (owner: Owner) apply(value: Policy): Bool.
}.
"#,
    )
    .expect("parse direct trait interface source");
    let interface = syntax_module_output_to_interface(&source);
    let rendered = interface.to_terlan_interface_text();
    assert!(
        rendered.contains("keep[T](value: Policy[T], other: T): T."),
        "{rendered}"
    );
    assert!(!rendered.contains(")[Policy["), "{rendered}");
    assert!(
        rendered.contains("decode[D, V](decoder: Decode[D, V], fallback: V): V."),
        "{rendered}"
    );
    let converted = &interface.functions[&("convert_or".to_owned(), 2)];
    assert_eq!(converted.params[0].annotation, "O");
    assert_eq!(converted.params[1].annotation, "I");
    assert!(
        rendered.contains("convert_or[I, O](fallback: O, value: Convert[O, I]): O."),
        "{rendered}"
    );
    assert!(!rendered.contains(")[Decode["), "{rendered}");
    let reparsed = parse_interface_module_as_syntax_output(&rendered)
        .expect("parse generated direct trait interface");
    let round_trip = syntax_module_output_to_interface(&reparsed);
    assert_eq!(round_trip.to_terlan_interface_text(), rendered);
    for (key, signature) in &interface.functions {
        let actual = &round_trip.functions[key];
        assert_eq!(actual.generic_params, signature.generic_params);
        assert_eq!(actual.generic_bounds, signature.generic_bounds);
        assert_eq!(actual.return_type, signature.return_type);
        assert_eq!(
            actual
                .params
                .iter()
                .map(|param| &param.annotation)
                .collect::<Vec<_>>(),
            signature
                .params
                .iter()
                .map(|param| &param.annotation)
                .collect::<Vec<_>>()
        );
    }
    let original_method = &interface.traits["Compose"].methods["apply"];
    let actual_method = &round_trip.traits["Compose"].methods["apply"];
    assert_eq!(actual_method.generic_params, original_method.generic_params);
    assert_eq!(actual_method.generic_bounds, original_method.generic_bounds);
}

/// Same-named selected types must remain nominal in exported conformance facts.
#[test]
fn selected_default_type_retains_qualified_interface_identity() {
    let syntax = parse_module_as_syntax_output(
        r#"
module selected_default_type.
import sample.Box.{Box, Box as Alias}.
pub trait Mark[T] { mark(value: T): Bool. }.
pub impl Mark[Box] for Box { mark(value: Box): Bool -> true. }.
pub echo(value: Alias): Box -> value.
"#,
    )
    .expect("parse selected default type");
    let interface = syntax_module_output_to_interface(&syntax);
    assert_trait_conformance(
        &interface,
        "Mark[sample.Box]",
        "sample.Box",
        TraitConformanceSource::ExplicitImpl,
        false,
    );
    let signature = &interface.functions[&("echo".to_string(), 1)];
    assert_eq!(signature.return_type, "sample.Box");
    assert_eq!(signature.params[0].annotation, "sample.Box");
    let rendered = interface.to_terlan_interface_text();
    let reparsed = parse_interface_module_as_syntax_output(&rendered).expect("parse summary");
    assert_eq!(
        syntax_module_output_to_interface(&reparsed).trait_conformances,
        interface.trait_conformances
    );
}

/// Imported identities in trait contracts must be serialized by the provider,
/// while lexically declared trait and method binders retain precedence.
#[test]
fn trait_contracts_retain_imported_and_generic_identities() {
    let syntax = parse_module_as_syntax_output(
        r#"
module contract.Consumer.
import dependency.Types.{Payload, State, Value}.
import dependency.Capability.{Capability}.
pub const DEFAULT: Value = 0.
pub type Status: Value = ACTIVE = 1.
pub identity[State: Capability[State]](value: Value): Value -> value.
pub trait Transform[State] extends Capability[State] {
    transform[Payload: Capability[Payload]](state: State, payload: Payload, value: Value): Value.
}.
"#,
    )
    .expect("parse trait identity contract");
    let interface = syntax_module_output_to_interface(&syntax);
    assert_eq!(
        interface.constants["DEFAULT"].annotation,
        "dependency.Types.Value"
    );
    assert_eq!(
        interface.valued_unions["Status"].representation,
        "dependency.Types.Value"
    );
    let identity = &interface.functions[&("identity".to_string(), 1)];
    assert_eq!(identity.generic_params, ["State"]);
    assert_eq!(identity.params[0].annotation, "dependency.Types.Value");
    assert_eq!(
        identity.generic_bounds,
        ["State: dependency.Capability[State]"]
    );
    assert_eq!(identity.return_type, "dependency.Types.Value");
    let contract = &interface.traits["Transform"];
    assert_eq!(contract.type_params, ["State"]);
    assert_eq!(contract.super_traits, ["dependency.Capability[State]"]);

    let method = &contract.methods["transform"];
    assert_eq!(method.generic_params, ["Payload"]);
    assert_eq!(method.params[0].annotation, "State");
    assert_eq!(method.params[1].annotation, "Payload");
    assert_eq!(method.params[2].annotation, "dependency.Types.Value");
    assert_eq!(
        method.generic_bounds,
        ["Payload: dependency.Capability[Payload]"]
    );
    assert_eq!(method.return_type, "dependency.Types.Value");

    let rendered = interface.to_terlan_interface_type_text();
    let reparsed = parse_interface_module_as_syntax_output(&rendered)
        .expect("parse qualified trait identity contract");
    let reparsed = syntax_module_output_to_interface(&reparsed);
    let reparsed_identity = &reparsed.functions[&("identity".to_string(), 1)];
    assert_eq!(reparsed_identity.generic_params, identity.generic_params);
    assert_eq!(
        canonical_callable_bounds(
            &reparsed_identity.generic_bounds,
            &reparsed_identity.generic_params
        ),
        canonical_callable_bounds(&identity.generic_bounds, &identity.generic_params)
    );
    assert_eq!(
        reparsed_identity.params[0].annotation,
        identity.params[0].annotation
    );
    assert_eq!(reparsed_identity.return_type, identity.return_type);
    let reparsed_contract = &reparsed.traits["Transform"];
    assert_eq!(reparsed_contract.type_params, contract.type_params);
    assert_eq!(reparsed_contract.super_traits, contract.super_traits);
    let reparsed_method = &reparsed_contract.methods["transform"];
    assert_eq!(reparsed_method.generic_params, method.generic_params);
    assert_eq!(
        reparsed_method
            .params
            .iter()
            .map(|param| (&param.name, &param.annotation))
            .collect::<Vec<_>>(),
        method
            .params
            .iter()
            .map(|param| (&param.name, &param.annotation))
            .collect::<Vec<_>>()
    );
    assert_eq!(reparsed_method.return_type, method.return_type);
    assert_eq!(
        canonical_callable_bounds(
            &reparsed_method.generic_bounds,
            &reparsed_method.generic_params
        ),
        canonical_callable_bounds(&method.generic_bounds, &method.generic_params)
    );
}

/// Verifies interface rendering preserves same-name same-arity overloads.
///
/// Inputs:
/// - A provider interface with two public `pick/1` signatures distinguished by
///   parameter and return type.
///
/// Output:
/// - Test passes when rendered `.typi` text contains both overloads and the
///   reparsed interface stores both candidates in `function_overloads`.
///
/// Transformation:
/// - Converts interface syntax to `ModuleInterface`, renders it to summary
///   text, reparses the summary, and inspects overload metadata without relying
///   on the compatibility single-signature map.
#[test]
pub(super) fn interface_rendering_preserves_function_overloads() {
    let source = "\
module overload.Provider.\n\
\n\
pub pick(value: Int): Int.\n\
pub pick(value: String): String.\n\
";
    let parsed = parse_interface_module_as_syntax_output(source).expect("parse overload interface");
    let interface = syntax_module_output_to_interface(&parsed);
    let rendered = interface.to_terlan_interface_text();

    assert!(
        rendered.contains("pub pick(value: Int): Int."),
        "rendered interface should contain Int overload:\n{}",
        rendered
    );
    assert!(
        rendered.contains("pub pick(value: String): String."),
        "rendered interface should contain String overload:\n{}",
        rendered
    );

    let reparsed = parse_interface_module_as_syntax_output(&rendered)
        .expect("parse rendered overload interface");
    let reparsed_interface = syntax_module_output_to_interface(&reparsed);
    let overloads = reparsed_interface
        .function_overloads
        .get(&("pick".to_string(), 1))
        .expect("pick/1 overloads");

    assert_eq!(overloads.len(), 2);
    assert!(overloads
        .iter()
        .any(|signature| signature.return_type == "Int"));
    assert!(overloads
        .iter()
        .any(|signature| signature.return_type == "String"));
}

/// Trait receiver syntax survives interface rendering and reparsing so an
/// imported trait exposes exactly the same receiver capabilities as its
/// source declaration.
#[test]
pub(super) fn interface_rendering_preserves_explicit_trait_receivers() {
    let source = r#"
module receiver.Interface.

pub trait Functor[F[_]] {
    (value: F[A]) map[A, B](f: (A) -> B): F[B].
}.
"#;
    let parsed =
        parse_interface_module_as_syntax_output(source).expect("parse receiver trait interface");
    let interface = syntax_module_output_to_interface(&parsed);
    let rendered = interface.to_terlan_interface_text();

    assert!(
        rendered.contains("(value: F[A]) map[A, B](f: (A) -> B): F[B]."),
        "{rendered}"
    );

    let (_, reparsed) = crate::terlan_hir::parse_interface_text(&rendered)
        .expect("reparse receiver trait interface");
    let methods = &reparsed.traits["Functor"].methods;
    assert!(methods["map"].has_receiver);
}

/// Verifies resolved source modules preserve implemented overloads in summaries.
///
/// Inputs:
/// - A source module with two implemented public `pick/1` overloads
///   distinguished by parameter type.
///
/// Output:
/// - Test passes when the resolved interface summary text contains both
///   overload signatures.
///
/// Transformation:
/// - Parses ordinary source syntax, resolves it through HIR, then renders the
///   module interface exactly as std summary generation does.
#[test]
pub(super) fn resolved_interface_rendering_preserves_source_function_overloads() {
    let source = "\
module overload.SourceProvider.\n\
\n\
pub pick(value: Int): String ->\n\
    value.to_string().\n\
\n\
pub pick(value: String): String ->\n\
    value.\n\
";
    let parsed = parse_module_as_syntax_output(source).expect("parse overload source");
    let resolved = resolve_syntax_module_output(&parsed);
    let rendered = resolved.module.interface.to_terlan_interface_type_text();

    assert!(
        rendered.contains("pub pick(value: Int): String."),
        "rendered source interface should contain Int overload:\n{}",
        rendered
    );
    assert!(
        rendered.contains("pub pick(value: String): String."),
        "rendered source interface should contain String overload:\n{}",
        rendered
    );
}

/// Verifies interface rendering preserves public pure function metadata.
///
/// Inputs:
/// - A source module with a public `@pure` function and public `@pure`
///   receiver method.
///
/// Output:
/// - Test passes when direct HIR interface metadata and rendered/reparsed
///   summary metadata both mark those signatures pure.
///
/// Transformation:
/// - Converts source syntax to a resolved interface, renders summary text,
///   reparses that summary as an interface module, and compares the preserved
///   compiler-owned purity flag without relying on implementation bodies.
#[test]
pub(super) fn interface_rendering_preserves_pure_function_metadata() {
    let source = "\
module purity.InterfaceProvider.\n\
\n\
pub struct Box {\n\
    value: Int\n\
}.\n\
\n\
pub trait Read[T] {\n\
    @pure\n\
    read_trait(value: T): Int.\n\
}.\n\
\n\
@pure\n\
pub value(input: Int): Int ->\n\
    input.\n\
\n\
@pure\n\
pub (box: Box) read(): Int ->\n\
    0.\n\
";
    let parsed = parse_module_as_syntax_output(source).expect("parse pure interface source");
    let resolved = resolve_syntax_module_output(&parsed);
    let interface = &resolved.module.interface;

    let value_signature = interface
        .functions
        .get(&("value".to_string(), 1))
        .expect("direct pure value signature");
    assert!(value_signature.pure);

    let read_signature = interface
        .functions
        .get(&("read".to_string(), 1))
        .expect("direct pure receiver signature");
    assert!(read_signature.pure);
    assert!(read_signature.receiver_method);
    assert!(interface.traits["Read"].methods["read_trait"].pure);

    let rendered = interface.to_terlan_interface_type_text();
    assert!(
        rendered.contains("@pure\npub value(input: Int): Int."),
        "rendered interface should preserve pure function metadata:\n{}",
        rendered
    );
    assert!(
        rendered.contains("@pure\npub (box: Box) read(): Int."),
        "rendered interface should preserve pure method metadata:\n{}",
        rendered
    );
    assert!(
        rendered.contains("    @pure\n    read_trait(value: T): Int."),
        "rendered interface should preserve pure trait method metadata:\n{}",
        rendered
    );

    let reparsed =
        parse_interface_module_as_syntax_output(&rendered).expect("parse rendered pure interface");
    let reparsed_interface = syntax_module_output_to_interface(&reparsed);
    assert!(
        reparsed_interface
            .functions
            .get(&("value".to_string(), 1))
            .expect("reparsed pure value signature")
            .pure
    );
    assert!(
        reparsed_interface
            .functions
            .get(&("read".to_string(), 1))
            .expect("reparsed pure receiver signature")
            .pure
    );
    assert!(reparsed_interface.traits["Read"].methods["read_trait"].pure);
}

/// Verifies public struct fields survive `.typi` rendering and parsing.
///
/// Inputs:
/// - A syntax-output module containing one public struct with two fields.
///
/// Output:
/// - Test passes when direct and reparsed interfaces both expose the public
///   struct field signatures.
///
/// Transformation:
/// - Converts source to interface metadata, renders that metadata as
///   Terlan interface text, reparses it, and compares the resulting
///   span-free field signatures.
#[test]
pub(super) fn interface_rendering_preserves_public_struct_fields() {
    let module = parse_module_as_syntax_output(
        "\
module interface_struct_fields.\n\
\n\
pub struct Error {\n\
    code: Atom,\n\
    message: String,\n\
    #internal_id: String\n\
}.\n",
    )
    .expect("parse struct field source fixture");

    let interface = syntax_module_output_to_interface(&module);
    let fields = interface
        .struct_fields
        .get("Error")
        .expect("direct struct field metadata");
    assert_eq!(fields.len(), 3);
    assert_eq!(fields[0].name, "code");
    assert_eq!(fields[0].annotation, "Atom");
    assert!(!fields[0].is_private);
    assert_eq!(fields[1].name, "message");
    assert_eq!(fields[1].annotation, "String");
    assert!(!fields[1].is_private);
    assert_eq!(fields[2].name, "internal_id");
    assert_eq!(fields[2].annotation, "String");
    assert!(fields[2].is_private);

    let rendered = interface.to_terlan_interface_text();
    assert!(
        rendered.contains("pub struct Error"),
        "rendered interface should preserve struct declaration:\n{}",
        rendered
    );
    assert!(
        rendered.contains("#internal_id: String"),
        "rendered interface should preserve private field syntax:\n{}",
        rendered
    );
    let reparsed = parse_interface_module_as_syntax_output(&rendered)
        .expect("parse rendered struct interface");
    let reparsed_interface = syntax_module_output_to_interface(&reparsed);
    let reparsed_fields = reparsed_interface
        .struct_fields
        .get("Error")
        .expect("reparsed struct field metadata");
    assert_eq!(reparsed_fields, fields);
}

/// Verifies public generic struct implications survive interface round trips.
#[test]
pub(super) fn interface_rendering_preserves_generic_struct_implications() {
    let module = parse_module_as_syntax_output(
        "\
module interface_generic_struct.\n\
\n\
pub struct Page[T => {title: String}] {\n\
    model: T\n\
}.\n",
    )
    .expect("parse generic struct source fixture");

    let interface = syntax_module_output_to_interface(&module);
    assert_eq!(
        interface.type_params.get("Page"),
        Some(&vec!["T => {title: String}".to_string()])
    );

    let rendered = interface.to_terlan_interface_text();
    assert!(
        rendered.contains("pub struct Page[T => {title: String}]"),
        "rendered interface should preserve generic implication:\n{rendered}"
    );
    let reparsed = parse_interface_module_as_syntax_output(&rendered)
        .expect("parse rendered generic struct interface");
    let reparsed_interface = syntax_module_output_to_interface(&reparsed);
    assert_eq!(reparsed_interface.type_params, interface.type_params);
    assert_eq!(reparsed_interface.struct_fields, interface.struct_fields);
}

/// Verifies public generic implementation implications survive interface
/// rendering and reparsing without changing the semantic trait argument.
#[test]
pub(super) fn interface_rendering_preserves_generic_trait_impl_implications() {
    let module = parse_module_as_syntax_output(
        r#"
module interface_generic_impl.

pub trait Render[T] {
    render(value: T): String.
}.

pub impl Render[T => {title: String}] for T {
    render(value: T): String -> value.title.
}.
"#,
    )
    .expect("parse generic trait impl source fixture");

    let interface = syntax_module_output_to_interface(&module);
    let conformance = interface
        .trait_conformances
        .iter()
        .find(|conformance| conformance.trait_ref == "Render[T]")
        .expect("generic trait implementation conformance");
    assert_eq!(
        conformance.generic_params,
        vec!["T => {title: String}".to_string()]
    );

    let rendered = interface.to_terlan_interface_text();
    assert!(
        rendered.contains("pub impl Render[T => {title: String}] for T"),
        "rendered interface should preserve impl implication:\n{rendered}"
    );
    let reparsed = parse_interface_module_as_syntax_output(&rendered)
        .expect("parse rendered generic trait impl interface");
    let reparsed_interface = syntax_module_output_to_interface(&reparsed);
    assert_eq!(
        reparsed_interface.trait_conformances,
        interface.trait_conformances
    );
}

/// Verifies public raw shape declarations survive interface generation.
///
/// Inputs:
/// - A syntax-output module with one public shape and one local shape.
///
/// Output:
/// - Test passes when generated interface text preserves only the public shape
///   and reparsing the interface rebuilds the same shape metadata.
///
/// Transformation:
/// - Keeps shape declarations in generated summaries without enabling shape
///   expansion or runtime matching semantics.
#[test]
pub(super) fn interface_rendering_preserves_public_shape_declarations() {
    let module = parse_module_as_syntax_output(
        "\
module interface_shapes.\n\
\n\
/**\n\
 * Matches a user asset path.\n\
 */\n\
pub shape UserAsset(id, file) =\n\
    \"users/${id: Int}/assets/${file}\".\n\
\n\
/**\n\
 * Internal response shape.\n\
 */\n\
shape InternalResponse(body) =\n\
    {status, body} where status in 200..299.\n",
    )
    .expect("parse shape source fixture");

    let interface = syntax_module_output_to_interface(&module);
    let shape = interface
        .shapes
        .get("UserAsset")
        .expect("direct shape metadata");
    assert_eq!(shape.name, "UserAsset");
    assert!(shape.signature.contains("pub shape UserAsset"));
    assert_eq!(shape.docs, vec!["Matches a user asset path.".to_string()]);
    assert!(!interface.shapes.contains_key("InternalResponse"));

    let rendered = interface.to_terlan_interface_text();
    assert!(
        rendered.contains("pub shape UserAsset"),
        "rendered interface should preserve public shape declaration:\n{}",
        rendered
    );
    assert!(
        !rendered.contains("InternalResponse"),
        "rendered interface should omit local shape declarations:\n{}",
        rendered
    );
    let reparsed =
        parse_interface_module_as_syntax_output(&rendered).expect("parse rendered shape interface");
    let reparsed_interface = syntax_module_output_to_interface(&reparsed);
    assert_eq!(reparsed_interface.shapes.get("UserAsset"), Some(shape));
    assert!(!reparsed_interface.shapes.contains_key("InternalResponse"));
}

/// Verifies callable default parameters survive interface generation.
///
/// Inputs:
/// - A source module containing a public function, receiver method, trait
///   method, and constructor with defaulted parameters.
///
/// Output:
/// - Test passes when generated interface text renders the defaults and the
///   reparsed interface keeps the same default metadata.
///
/// Transformation:
/// - Converts source syntax output to HIR interface metadata, renders a `.typi`
///   compatible summary, reparses it as interface source, and checks that
///   default parameter text remains available to downstream phases.
#[test]
pub(super) fn interface_rendering_preserves_callable_parameter_defaults() {
    let module = parse_module_as_syntax_output(
        "\
module interface_callable_defaults.\n\
\n\
pub type User = {name: String, active: Bool}.\n\
\n\
pub constructor User {\n\
    (name: String, active: Bool = True): User ->\n\
        User(name, active)\n\
}.\n\
\n\
pub trait Label[T] {\n\
    label(value: T, separator: String = \":\"): String.\n\
}.\n\
\n\
pub greet(name: String, excited: Bool = False): String ->\n\
    name.\n\
\n\
pub (name: String) pad(width: Int = 2): String ->\n\
    name.\n",
    )
    .expect("parse callable defaults source fixture");

    let interface = syntax_module_output_to_interface(&module);
    let rendered = interface.to_terlan_interface_type_text();
    assert!(
        rendered.contains("pub greet(name: String, excited: Bool = False): String."),
        "rendered interface should preserve function defaults:\n{}",
        rendered
    );
    assert!(
        rendered.contains("pub (name: String) pad(width: Int = 2): String."),
        "rendered interface should preserve receiver-method defaults:\n{}",
        rendered
    );
    assert!(
        rendered.contains("label(value: T, separator: String = \":\"): String."),
        "rendered interface should preserve trait-method defaults:\n{}",
        rendered
    );
    assert!(
        rendered.contains("(name: String, active: Bool = True): User"),
        "rendered interface should preserve constructor defaults:\n{}",
        rendered
    );

    let reparsed = parse_interface_module_as_syntax_output(&rendered)
        .expect("parse rendered callable default interface");
    let reparsed_interface = syntax_module_output_to_interface(&reparsed);
    let greet = reparsed_interface
        .functions
        .get(&("greet".to_string(), 2))
        .expect("reparsed greet signature");
    assert_eq!(greet.params[1].default_text.as_deref(), Some("False"));

    let pad = reparsed_interface
        .functions
        .get(&("pad".to_string(), 2))
        .expect("reparsed receiver method signature");
    assert_eq!(pad.params[1].default_text.as_deref(), Some("2"));

    let label = reparsed_interface
        .traits
        .get("Label")
        .and_then(|signature| signature.methods.get("label"))
        .expect("reparsed label trait method");
    assert_eq!(label.params[1].default_text.as_deref(), Some("\":\""));
    assert_eq!(
        label.params[1]
            .default
            .as_ref()
            .and_then(|default| default.text.as_deref()),
        Some("\":\"")
    );

    let constructor = reparsed_interface
        .constructors
        .get("User")
        .and_then(|signatures| signatures.first())
        .expect("reparsed User constructor");
    assert_eq!(constructor.params[1].default_text.as_deref(), Some("True"));
}

/// Verifies generated provider summaries with constructors and empty impls parse.
///
/// Inputs:
/// - Interface text matching a cached provider `.typi` summary for a module
///   with a public struct, constructor, trait, explicit impl, and function.
///
/// Output:
/// - Test passes when interface parsing and HIR extraction preserve the
///   provider module interface.
///
/// Transformation:
/// - Parses generated interface text and converts it back into a
///   `ModuleInterface`, catching cache summary shapes that would otherwise
///   be silently skipped by interface loading.
#[test]
pub(super) fn generated_provider_interface_with_empty_impl_parses() {
    let source = "\
module people.Provider.\n\
\n\
pub type ExternalUser.\n\
\n\
pub new_user(name: String): ExternalUser.\n\
\n\
pub trait Named[T] {\n\
    name(value: T): String.\n\
}.\n\
\n\
pub impl Named[ExternalUser] for ExternalUser {\n\
}.\n\
\n\
pub constructor ExternalUser {\n\
    (name: String): ExternalUser ->\n\
        terlan_interface_constructor\n\
}.\n";

    let parsed = parse_interface_module_as_syntax_output(source)
        .expect("parse generated provider interface summary");
    let interface = syntax_module_output_to_interface(&parsed);

    assert_eq!(interface.module, "people.Provider");
    assert!(interface.public_types.contains("ExternalUser"));
    assert!(interface.traits.contains_key("Named"));
    assert_eq!(interface.trait_conformances.len(), 1);
    assert!(interface
        .functions
        .contains_key(&("new_user".to_string(), 1)));
}

/// Asserts one trait conformance fact exists in an interface snapshot.
///
/// Inputs:
/// - `interface`: module interface to inspect.
/// - `trait_ref`: expected normalized trait reference.
/// - `for_type`: expected normalized implementation type.
/// - `source`: expected conformance source category.
/// - `is_negative`: expected conformance polarity.
///
/// Output:
/// - Panics when the conformance fact is missing.
///
/// Transformation:
/// - Performs an exact metadata lookup without inspecting source text.
pub(super) fn assert_trait_conformance(
    interface: &ModuleInterface,
    trait_ref: &str,
    for_type: &str,
    source: TraitConformanceSource,
    is_negative: bool,
) {
    assert!(
        interface.trait_conformances.iter().any(|conformance| {
            conformance.trait_ref == trait_ref
                && conformance.for_type == for_type
                && conformance.is_negative == is_negative
                && conformance.source == source
                && conformance.public
        }),
        "missing conformance {trait_ref} for {for_type} via {:?}: {:?}",
        source,
        interface.trait_conformances
    );
}

/// Verifies exact duplicate function shapes remain invalid.
///
/// Inputs:
/// - A source module declaring two `pick/1` functions with the same parameter
///   and return annotations.
///
/// Output:
/// - Test passes when HIR reports a duplicate function definition diagnostic.
///
/// Transformation:
/// - Parses canonical source, resolves syntax output to HIR, and checks that
///   overload relaxation only applies to distinct type shapes.
#[test]
pub(super) fn hir_rejects_duplicate_function_shape() {
    let module = parse_module_as_syntax_output(
        "\
module duplicate_function_shape.\n\
\n\
pub pick(value: Int): Int ->\n\
    value.\n\
\n\
pub pick(other: Int): Int ->\n\
    other.\n\
",
    )
    .expect("parse duplicate function shape fixture");
    let resolved = resolve_syntax_module_output(&module).module;

    assert!(
        resolved.diagnostics.iter().any(|diag| diag
            .message
            .contains("duplicate function definition: pick / 1")),
        "expected duplicate diagnostic, got {:?}",
        resolved.diagnostics
    );
}

#[test]
pub(super) fn hir_accepts_canonical_syntax_contract() {
    let contract =
        cached_canonical_terlan_syntax_contract().expect("cached canonical syntax contract");

    let diagnostics = validate_syntax_contract(contract);
    assert!(
        diagnostics.is_empty(),
        "unexpected syntax contract diagnostics: {diagnostics:?}"
    );
}

#[test]
pub(super) fn hir_rejects_broken_syntax_contract() {
    let mut contract =
        canonical_terlan_syntax_contract().expect("compile canonical syntax contract");
    contract.entry_rule = Some(terlan_grammar::OwnedRule::Program);
    let expr_rule = contract
        .rule(terlan_grammar::Rule::Expr)
        .expect("Expr rule")
        .clone();
    let expr_rule_index = contract
        .rules
        .iter()
        .position(|rule| rule.name == expr_rule.name)
        .expect("Expr rule index");
    contract.rules[expr_rule_index].expr.kind = EbnfGrammarExprKind::Terminal {
        value: "broken".to_string(),
    };

    let diagnostics = validate_syntax_contract(&contract);
    assert!(diagnostics
        .iter()
        .any(|diagnostic| diagnostic.message.contains("entry rule")));
    assert!(diagnostics
        .iter()
        .any(|diagnostic| diagnostic.message == "syntax rule Expr must reference AssignmentExpr"));
}

#[test]
pub(super) fn resolve_syntax_output_records_function_symbols() {
    let syntax_module = parse_module_as_syntax_output(
        r#"
module syntax_resolve.

pub add(Value: Int): Int ->
    Value + 1.
"#,
    )
    .expect("parse syntax output");

    let resolved = resolve_syntax_module_output(&syntax_module);
    let symbol = resolved
        .module
        .function_symbols
        .get(&("add".to_string(), 1))
        .expect("add symbol");
    assert_eq!(symbol.return_type, "Int");
    assert!(symbol.exported);
    assert!(resolved.module.diagnostics.is_empty());
}

#[test]
pub(super) fn resolve_syntax_output_rejects_source_export_payloads() {
    let mut syntax_module = crate::terlan_syntax::parse_interface_module_as_syntax_output(
        r#"
module syntax_resolve_source_export_payload.

export add/1.
"#,
    )
    .expect("parse interface syntax output");
    syntax_module.source_kind = SyntaxSourceKind::Module;

    let resolved = resolve_syntax_module_output(&syntax_module);
    assert!(resolved.module.diagnostics.iter().any(|diagnostic| {
        diagnostic
            .message
            .contains("source export declarations are not part of canonical Terlan")
    }));
    assert!(!resolved
        .module
        .function_symbols
        .contains_key(&("add".to_string(), 1)));
}

/// Verifies source-tree resolution rejects source-mode export
/// payloads.
///
/// Inputs:
/// - An interface-parsed AST module containing an `Export` payload.
///
/// Output:
/// - Test passes when AST resolution reports the canonical source-export
///   diagnostic and does not create a function symbol from the interface
///   export summary.
///
/// Transformation:
/// - Feeds an interface export-summary AST payload through the source-oriented
///   compatibility resolver to prove it no longer treats `export` as a
///   normal source visibility mechanism.
#[test]
pub(super) fn formal_hir_syntax_output_resolves_interface_surface() {
    let syntax_module = parse_module_as_syntax_output(
        r#"
//! Public docs.
module formal_syntax_iface.

/// Item collection.
pub type Items[T] =
    List[T].

/// Builds item collections.
pub constructor Items[T] {
    (Values: List[T]): Items[T] ->
        Values
}.

/// Shows values.
	pub trait Show[A] {
	  /// Converts to text.
	  show(Value: A): Text.
	}.

	/// Adds one.
	pub add(Value: Int): Int ->
	    Value + 1.
"#,
    )
    .expect("parse syntax output");

    let interface = syntax_module_output_to_interface(&syntax_module);
    assert_eq!(interface.module, "formal_syntax_iface");
    assert_eq!(interface.docs, vec!["Public docs."]);
    assert!(interface.public_types.contains("Items"));
    assert_eq!(
        interface.type_params.get("Items"),
        Some(&vec!["T".to_string()])
    );
    assert_eq!(interface.constructors.get("Items").map(Vec::len), Some(1));
    assert_eq!(
        interface.traits["Show"].methods["show"].docs,
        vec!["Converts to text."]
    );
    assert_eq!(
        interface.functions[&("add".to_string(), 1)].return_type,
        "Int"
    );

    let resolved = resolve_syntax_module_output(&syntax_module);
    let symbol = resolved
        .module
        .function_symbols
        .get(&("add".to_string(), 1))
        .expect("add symbol");
    assert!(symbol.exported);
    assert!(resolved.module.diagnostics.is_empty());
}

/// Verifies higher-kinded type parameters survive HIR interface extraction.
///
/// Inputs:
/// - Public trait syntax with a unary higher-kinded parameter.
///
/// Output:
/// - Interface metadata and rendered interface text preserving `F[_]`.
///
/// Transformation:
/// - Parses source through syntax output, lowers to HIR interface metadata, and
///   renders the importable `.typi` text without erasing kind arity.
#[test]
pub(super) fn formal_hir_preserves_higher_kinded_trait_params() {
    let syntax_module = parse_module_as_syntax_output(
        r#"
module formal_hkt_iface.

pub trait Functor[F[_]] {
    map(value: F[T], fn: (T) -> U): F[U].
}.
"#,
    )
    .expect("parse hkt syntax output");

    let interface = syntax_module_output_to_interface(&syntax_module);
    assert_eq!(
        interface.traits["Functor"].type_params,
        vec!["F[_]".to_string()]
    );
    assert!(interface
        .to_terlan_interface_text()
        .contains("pub trait Functor[F[_]]"));
}

/// Verifies higher-kinded callable params survive HIR interface extraction.
///
/// Inputs:
/// - Public generic function syntax with a unary HKT parameter and a generic
///   bound.
///
/// Output:
/// - Interface metadata and rendered interface text preserving `F[_]`, `A`,
///   and the generic bound text.
///
/// Transformation:
/// - Parses source through syntax output, lowers to HIR interface metadata, and
///   renders the importable `.typi` text without erasing callable generic
///   parameters.
#[test]
pub(super) fn formal_hir_preserves_higher_kinded_function_params() {
    let syntax_module = parse_module_as_syntax_output(
        r#"
module formal_hkt_function_iface.

pub trait Show[T] {
    show(value: T): String.
}.

pub identity[F[_], A: Show](value: F[A]): F[A] ->
    value.

pub trait Functor[F[_]] {
    map[A, B](value: F[A], f: (A) -> B): F[B].
}.
"#,
    )
    .expect("parse hkt function syntax output");

    let interface = syntax_module_output_to_interface(&syntax_module);
    let signature = interface
        .functions
        .get(&("identity".to_string(), 1))
        .expect("identity signature");

    assert_eq!(signature.generic_params, vec!["F[_]", "A"]);
    assert_eq!(signature.generic_bounds, vec!["A: Show"]);
    assert!(interface
        .to_terlan_interface_text()
        .contains("pub identity[F[_], A: Show](value: F[A]): F[A]."));
    assert!(interface
        .to_terlan_interface_text()
        .contains("map[A, B](value: F[A], f: (A) -> B): F[B]."));
}

/// Public summaries shorten type heads while preserving literal strings.
#[test]
fn primary_type_summary_preserves_secondary_types_and_literals() {
    let syntax = parse_interface_module_as_syntax_output(
        r#"
module sample.Api.
pub echo(value: sample.Box.Box[sample.Json.Json]): sample.Json.Error.
pub literal(value: Atom["sample.Box.Box"]): Atom["sample.Box.Box"].
"#,
    )
    .expect("parse public type paths");
    let interface = syntax_module_output_to_interface(&syntax);
    let rendered = interface.to_terlan_interface_text();
    assert!(rendered.contains("sample.Box[sample.Json]"), "{rendered}");
    assert!(rendered.contains("sample.Json.Error"), "{rendered}");
    assert!(rendered.contains(r#"Atom["sample.Box.Box"]"#), "{rendered}");
    let reparsed = parse_interface_module_as_syntax_output(&rendered).expect("parse short summary");
    assert_eq!(
        syntax_module_output_to_interface(&reparsed).to_terlan_interface_text(),
        rendered
    );
}

#[test]
fn trait_receiver_binders_survive_interface_roundtrip_without_capturing_types() {
    let source = parse_module_as_syntax_output(
        r#"
module example.Keyed.
import example.Keys.{Key}.
pub struct Local { id: Int }.
pub trait Transform[C[_, _], Context] {
    (value: C[Key, Item]) convert[Out: Check[Out]](ctx: Context, f: (Item) -> Out): C[Key, Out].
    (value: C[Local, Context]) concrete(): Int.
    (value: C[Item, Error]) written[Item, Out, Error](f: (Item) -> Out): C[Out, Error].
    (value: C[(Input) -> Output, Input]) apply(): Output.
    associated(value: C[Key, Missing]): Int.
}.
"#,
    )
    .unwrap();
    let interface = syntax_module_output_to_interface(&source);
    let rendered = interface.to_terlan_interface_type_text();
    let parsed = parse_interface_module_as_syntax_output(&rendered).unwrap();
    let restored = syntax_module_output_to_interface(&parsed);
    for contract in [
        &interface.traits["Transform"],
        &restored.traits["Transform"],
    ] {
        let methods = &contract.methods;
        let convert = &methods["convert"];
        assert_eq!(convert.generic_params, ["Item", "Out"]);
        assert_eq!(convert.generic_bounds, ["Out: Check[Out]"]);
        assert!(convert.params[0].annotation.contains("example.Keys.Key"));
        assert!(methods["concrete"].generic_params.is_empty());
        assert_eq!(methods["written"].generic_params, ["Item", "Out", "Error"]);
        assert_eq!(methods["apply"].generic_params, ["Input", "Output"]);
        assert!(methods["associated"].generic_params.is_empty());
    }
}
