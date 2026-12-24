use std::collections::HashSet;

use crate::terlan_hir::resolve_syntax_module_output;
use crate::terlan_syntax::parse_module_as_syntax_output;
use crate::terlan_typeck::{
    lower_syntax_module_output_to_core, type_check_syntax_module_output, CoreExportKind,
};

use super::{
    prune_application_to_function_roots, prune_module_to_function_roots,
    prune_unreachable_open_std_functions, resolve_call, resolve_scoped_call, FunctionKey,
    ProviderIndex,
};

#[test]
fn unqualified_call_resolves_only_through_the_callers_imports() {
    let providers = provider_index([
        function("std.alpha.Codec", "encode_exact", 2),
        function("std.binary.Binary", "encode_exact", 2),
    ]);
    let imported = HashSet::from(["std.binary.Binary"]);

    assert_eq!(
        resolve_scoped_call("app.Main", &imported, "encode_exact", 2, &providers),
        Some(function("std.binary.Binary", "encode_exact", 2))
    );
}

#[test]
fn exact_trait_dispatch_precedes_canonical_default_type_path() {
    let providers = provider_index([
        function("std.core.Ordering", "compare", 2),
        function("std.core.Ordering.Ordering", "compare", 2),
    ]);
    let syntax = parse_module_as_syntax_output("module app.Main. pub main(): Int -> 0.")
        .expect("parse exact dispatch caller");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let caller = lower_syntax_module_output_to_core(&syntax, &resolved);

    assert_eq!(
        resolve_call(
            &caller,
            &HashSet::new(),
            "std.core.Ordering.Ordering.compare",
            2,
            &providers,
        ),
        Some(function("std.core.Ordering.Ordering", "compare", 2)),
    );
}

#[test]
fn overload_dependencies_survive_every_pruning_path_in_either_declaration_order() {
    let syntax = parse_module_as_syntax_output(
        r#"
module std.sample.Overloads.

integer_helper(): Int -> 1.
string_helper(): Int -> 2.
pub convert(value: Int): Int -> value + integer_helper().
pub convert(value: String): Int -> string_helper().
pub selected(): Int -> convert(1).
pub unused(): Int -> 0.
"#,
    )
    .expect("parse overloaded provider graph");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    assert_eq!(
        core.functions
            .iter()
            .filter(|f| f.name == "convert")
            .count(),
        2
    );
    for reverse in [false, true] {
        for mode in 0..3 {
            let mut core = core.clone();
            if reverse {
                core.functions.reverse();
            }
            match mode {
                0 => prune_module_to_function_roots(&mut core, &["selected"]),
                1 => prune_application_to_function_roots(
                    std::slice::from_mut(&mut core),
                    &[function("std.sample.Overloads", "selected", 0)],
                )
                .expect("prune overloaded application"),
                _ => {
                    let syntax = parse_module_as_syntax_output(
                        "module app.Main. import std.sample.Overloads. \
                         pub main(): Int -> Overloads.selected().",
                    )
                    .expect("parse application root");
                    let resolved = resolve_syntax_module_output(&syntax).module;
                    let mut cores = [lower_syntax_module_output_to_core(&syntax, &resolved), core];
                    prune_unreachable_open_std_functions(&mut cores);
                    [_, core] = cores;
                }
            }
            // Before overload specialization, both bodies contribute to the same graph key.
            for name in ["integer_helper", "string_helper", "convert", "selected"] {
                assert!(
                    core.functions.iter().any(|function| function.name == name),
                    "lost {name}: mode={mode}, reverse={reverse}"
                );
            }
            assert!(!core.functions.iter().any(|f| f.name == "unused"));
        }
    }
}

/// Free-function receiver syntax retains only an explicitly visible provider.
#[test]
fn receiver_builder_reachability_preserves_import_scope() {
    let mut cores = [
        "module app.Main. import std.builder.Visible. \
         pub main(): Int -> let value = 41; value.bump().",
        "module std.builder.Visible. pub bump(value: Int): Int -> value + 1.",
        "module std.builder.Unrelated. pub bump(value: Int): Int -> value + 100.",
    ]
    .map(|source| {
        let syntax = parse_module_as_syntax_output(source).expect("parse receiver graph");
        let resolved = resolve_syntax_module_output(&syntax).module;
        lower_syntax_module_output_to_core(&syntax, &resolved)
    });
    for imported in [true, false] {
        if !imported {
            cores[0].imports.clear();
        }
        let mut rooted = cores.clone();
        prune_application_to_function_roots(&mut rooted, &[function("app.Main", "main", 0)])
            .expect("prune imported builder closure");
        assert_eq!(rooted[1].functions.len(), usize::from(imported));
        assert!(rooted[2].functions.is_empty());
        let mut open = cores.clone();
        prune_unreachable_open_std_functions(&mut open);
        assert_eq!(open[1].functions.len(), usize::from(imported));
        assert!(open[2].functions.is_empty());
    }
}

#[test]
fn unqualified_call_resolves_through_a_symbol_import() {
    let providers = provider_index([
        function("std.alpha.Codec", "encode_exact", 2),
        function("std.binary.Binary", "encode_exact", 2),
    ]);
    let imported = HashSet::from(["std.binary.Binary.encode_exact"]);

    assert_eq!(
        resolve_scoped_call("app.Main", &imported, "encode_exact", 2, &providers),
        Some(function("std.binary.Binary", "encode_exact", 2))
    );
}

#[test]
fn qualified_call_resolves_without_an_import() {
    let providers = provider_index([function("std.binary.Binary", "encode_exact", 2)]);

    assert_eq!(
        resolve_scoped_call(
            "app.Main",
            &HashSet::new(),
            "std.binary.Binary.encode_exact",
            2,
            &providers,
        ),
        Some(function("std.binary.Binary", "encode_exact", 2))
    );
}

#[test]
fn mutable_receiver_call_resolves_with_receiver_arity() {
    let syntax = parse_module_as_syntax_output(
        r#"
module app.Mutable.

pub struct Buffer { value: Int }.
pub (mut buffer: Buffer) replace(value: Int): Buffer -> Buffer {value: value}.
pub main(): Buffer ->
    let buffer = Buffer {value: 1};
    let _buffer = buffer.replace(2);
    buffer.
"#,
    )
    .expect("parse mutable receiver reachability fixture");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    let mut core = lower_syntax_module_output_to_core(&syntax, &resolved);

    prune_module_to_function_roots(&mut core, &["main"]);

    let retained = core
        .functions
        .iter()
        .map(|function| function.name.as_str())
        .collect::<HashSet<_>>();
    assert_eq!(retained, HashSet::from(["main", "replace"]));
}

#[test]
fn selected_test_roots_retain_only_their_local_function_closure() {
    let syntax = parse_module_as_syntax_output(
        r#"
module app.SampleTest.

pub helper(): Bool -> true.
selected(): Bool -> helper().
pub unrelated(): Bool -> false.
"#,
    )
    .expect("parse test-root pruning fixture");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let mut cores = [core];

    prune_application_to_function_roots(&mut cores, &[function("app.SampleTest", "selected", 0)])
        .expect("prune selected test root");
    let [core] = cores;

    let retained = core
        .functions
        .iter()
        .map(|function| function.name.as_str())
        .collect::<HashSet<_>>();
    assert_eq!(retained, HashSet::from(["helper", "selected"]));
    assert!(core
        .functions
        .iter()
        .any(|function| function.name == "selected" && function.public));
    assert!(core.exports.iter().any(|export| {
        export.name == "selected" && matches!(export.kind, CoreExportKind::Function { arity: 0 })
    }));
    assert!(core.exports.iter().all(|export| export.name != "unrelated"));
}

#[test]
fn constructor_patterns_retain_physical_variant_implementations() {
    let syntax = parse_module_as_syntax_output(
        r#"
module app.PatternClosure.

pub type ExecutionTag.
pub type CleanupTag.
pub type Failure = {ExecutionTag, Int} | CleanupTag.

pub constructor ExecutionFailed {
    (code: Int): Failure -> {ExecutionTag, code}
}.
pub constructor CleanupFailed {
    (): Failure -> CleanupTag
}.

matches(failure: Failure): Bool ->
    case failure {
        ExecutionFailed(_) -> true;
        CleanupFailed() -> false
    }.

pub main(): Bool -> matches(CleanupFailed()).
"#,
    )
    .expect("parse constructor-pattern closure fixture");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    let mut cores = vec![lower_syntax_module_output_to_core(&syntax, &resolved)];

    prune_application_to_function_roots(
        &mut cores,
        &[("app.PatternClosure".into(), "main".into(), 0)],
    )
    .expect("prune constructor-pattern closure");

    let retained = cores[0]
        .functions
        .iter()
        .map(|function| function.name.as_str())
        .collect::<HashSet<_>>();
    assert!(retained.contains("$constructor_ExecutionFailed_0"));
    assert!(retained.contains("$constructor_CleanupFailed_0"));
}

#[test]
fn application_roots_do_not_turn_dead_public_functions_into_executable_abi() {
    let syntax = parse_module_as_syntax_output(
        r#"
module app.Main.

helper(): Unit -> Unit.
pub main(): Unit -> helper().
pub dead_dynamic(value: Dynamic): Dynamic -> value.
"#,
    )
    .expect("parse application-root pruning fixture");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    let mut cores = vec![lower_syntax_module_output_to_core(&syntax, &resolved)];

    prune_application_to_function_roots(
        &mut cores,
        &[("app.Main".to_string(), "main".to_string(), 0)],
    )
    .expect("prune application root");

    let retained = cores[0]
        .functions
        .iter()
        .map(|function| function.name.as_str())
        .collect::<HashSet<_>>();
    assert_eq!(retained, HashSet::from(["helper", "main"]));
    assert!(cores[0]
        .exports
        .iter()
        .all(|export| export.name != "dead_dynamic"));
}

/// Late pruning must never retain a dead application body after removing one
/// of its transitive standard-library providers. Generic trait and receiver
/// selection can leave such conservative candidates after initial rooting.
#[test]
fn late_pruning_closes_application_methods_with_their_standard_dependencies() {
    let mut cores = [
        "module app.Main. import app.Model. pub main(): Bool -> Model.validate().",
        "module app.Model. pub validate(): Bool -> true.",
        "module app.State. import std.number.Int. pub validate(): Int -> Int.checked_add(1, 1).",
        "module std.number.Int. pub checked_add(left: Int, right: Int): Int -> left + right.",
    ]
    .map(|source| {
        let syntax = parse_module_as_syntax_output(source).expect("parse closed application graph");
        let resolved = resolve_syntax_module_output(&syntax).module;
        lower_syntax_module_output_to_core(&syntax, &resolved)
    });

    prune_unreachable_open_std_functions(&mut cores);

    assert_eq!(
        cores
            .iter()
            .flat_map(|core| core.functions.iter().map(move |function| {
                (core.module.as_str(), function.name.as_str(), function.arity)
            }))
            .collect::<HashSet<_>>(),
        HashSet::from([("app.Main", "main", 0), ("app.Model", "validate", 0)]),
    );
}

#[test]
fn selected_test_roots_retain_receiver_method_closure() {
    let syntax = parse_module_as_syntax_output(
        r#"
module app.ReceiverTest.

pub struct Presenter { prefix: String }.
pub struct User { name: String }.
pub (presenter: Presenter) present[T => {name: String}](value: T): String ->
    presenter.prefix + value.name.
pub selected(): Bool ->
    let presenter = Presenter {prefix: "User: "};
    presenter.present(User {name: "Ada"}) == "User: Ada".
pub unrelated(): Bool -> false.
"#,
    )
    .expect("parse receiver pruning fixture");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    let mut core = lower_syntax_module_output_to_core(&syntax, &resolved);

    prune_module_to_function_roots(&mut core, &["selected"]);

    let retained = core
        .functions
        .iter()
        .map(|function| function.name.as_str())
        .collect::<HashSet<_>>();
    assert_eq!(retained, HashSet::from(["present", "selected"]));
}

#[test]
fn standalone_standard_package_exports_are_application_roots() {
    let syntax = parse_module_as_syntax_output(
        r#"
module std.sample.polars.DataFrame.

pub version(): Int -> 4.
"#,
    )
    .expect("parse standalone standard-package fixture");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let diagnostics = type_check_syntax_module_output(&syntax, &resolved);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let mut cores = vec![core];

    prune_unreachable_open_std_functions(&mut cores);

    assert_eq!(cores[0].functions.len(), 1);
    assert_eq!(cores[0].functions[0].name, "version");
}

#[test]
fn source_router_builders_and_callbacks_follow_ordinary_reachability() {
    let syntax = parse_module_as_syntax_output(
        r#"
module app.Web.

import std.http.Router.
import std.http.Response.
import std.http.Request.Request.
import std.http.Response.Response.
import std.http.Router.Router.

pub home(_request: Request): Response -> Response.text("home").
pub users(router: Router): Router -> Router.get(router, "/users", home).
pub router(): Router -> users(Router()).
"#,
    )
    .expect("parse source-router fixture");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let core = lower_syntax_module_output_to_core(&syntax, &resolved);
    let mut cores = vec![core];

    prune_application_to_function_roots(&mut cores, &[("app.Web".into(), "router".into(), 0)])
        .expect("retain executable router closure");

    let retained = cores[0]
        .functions
        .iter()
        .map(|function| function.name.as_str())
        .collect::<HashSet<_>>();
    assert_eq!(retained, HashSet::from(["home", "users", "router"]));
}

fn function(module: &str, name: &str, arity: usize) -> FunctionKey {
    (module.to_string(), name.to_string(), arity)
}

fn provider_index(providers: impl IntoIterator<Item = FunctionKey>) -> ProviderIndex {
    let mut index = ProviderIndex::default();
    index.extend(providers.into_iter().collect());
    index
}

/// Parameter reads must not pull an identically named native placeholder into
/// any of the three independently used reachability passes.
#[test]
fn reachability_does_not_treat_parameters_as_function_values() {
    let syntax = parse_module_as_syntax_output(
        "module app.Main. import std.shadow.Ops.\n\
         pub main(): Int -> hold(3).\n\
         hold(timer: Int): Int -> timer.\n",
    )
    .expect("parse caller");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let caller = lower_syntax_module_output_to_core(&syntax, &resolved);
    let syntax = parse_module_as_syntax_output(
        "module std.shadow.Ops. pub timer(value: Int): Int -> value.\n",
    )
    .expect("parse provider");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let provider = lower_syntax_module_output_to_core(&syntax, &resolved);
    let mut rooted = vec![caller.clone(), provider.clone()];
    prune_application_to_function_roots(&mut rooted, &[function("app.Main", "main", 0)])
        .expect("prune application");
    assert!(rooted[1].functions.is_empty());
    let mut open = vec![caller.clone(), provider];
    prune_unreachable_open_std_functions(&mut open);
    assert!(open[1].functions.is_empty());

    let mut local = caller;
    let mut shadow = open[0].functions[0].clone();
    shadow.name = "timer".into();
    local.functions.push(shadow);
    prune_module_to_function_roots(&mut local, &["main"]);
    assert_eq!(
        local
            .functions
            .iter()
            .map(|function| function.name.as_str())
            .collect::<HashSet<_>>(),
        HashSet::from(["main", "hold"]),
    );
}

#[test]
fn reachability_keeps_free_callbacks_but_not_lexically_shadowed_values() {
    use crate::terlan_typeck::{CoreExpr, CoreLetBinding, CorePattern};
    let syntax = parse_module_as_syntax_output(
        "module app.Callbacks. pub main(): Int -> 0. pub callback(): Int -> 7.\n",
    )
    .expect("parse callback inventory");
    let resolved = resolve_syntax_module_output(&syntax).module;
    let original = lower_syntax_module_output_to_core(&syntax, &resolved);
    for (expression, keep) in [
        (CoreExpr::Var("callback".into()), true),
        (
            CoreExpr::Let {
                bindings: vec![CoreLetBinding {
                    pattern: CorePattern::Var("callback".into()),
                    value: CoreExpr::Int(3),
                }],
                body: Box::new(CoreExpr::Var("callback".into())),
            },
            false,
        ),
        // A binding's initializer is outside its own scope: a real callback
        // referenced there remains reachable even though its name is reused.
        (
            CoreExpr::Let {
                bindings: vec![CoreLetBinding {
                    pattern: CorePattern::Var("callback".into()),
                    value: CoreExpr::Var("callback".into()),
                }],
                body: Box::new(CoreExpr::Var("callback".into())),
            },
            true,
        ),
        (
            CoreExpr::Lam {
                params: vec![CorePattern::Var("callback".into())],
                parameter_types: Vec::new(),
                body: Box::new(CoreExpr::Var("callback".into())),
            },
            false,
        ),
    ] {
        let mut core = original.clone();
        core.functions
            .iter_mut()
            .find(|function| function.name == "main")
            .expect("main")
            .clauses[0]
            .body
            .core_expr = Some(expression);
        prune_module_to_function_roots(&mut core, &["main"]);
        assert_eq!(
            core.functions
                .iter()
                .any(|function| function.name == "callback"),
            keep
        );
    }
}

#[test]
fn inherited_defaults_keep_only_called_methods_of_the_selected_implementation() {
    let sources = [
        r#"module choices.Contract.
pub trait Pick[P] {
    (value: P) select(other: P): P.
    (value: P) choose(other: P): P -> value.select(other).
    (value: P) unrelated(): P.
}."#,
        r#"import choices.Contract.{Pick}.
module choices.Derived.
pub trait Last[Item] extends Pick[Item] {}."#,
        r#"import choices.Derived.{Last}.
module choices.Models.
pub struct Parcel[T] { item: T }.
pub impl Last for Parcel[T] {
    (_value: Parcel[T]) select(other: Parcel[T]): Parcel[T] -> other.
    (value: Parcel[T]) unrelated(): Parcel[T] -> value.
}.
pub struct Spare { flag: Bool }.
pub impl Last for Spare {
    (value: Spare) select(_other: Spare): Spare -> value.
    (value: Spare) unrelated(): Spare -> value.
}."#,
    ];
    let mut cores = super::super::source_constructor_test::checked_source_cores(&sources);
    let models = &cores[2];
    let method = |name: &str| {
        models
            .functions
            .iter()
            .find(|f| {
                f.trait_method
                    .as_ref()
                    .is_some_and(|id| id.method == name && id.dispatch_owner().contains("Parcel"))
            })
            .expect("applied receiver method")
            .name
            .clone()
    };
    let choose = method("choose");
    let select = method("select");
    let roots = [function("choices.Models", &choose, 2)];
    for _ in 0..2 {
        let mut graph = super::ApplicationReachabilityGraph::default();
        for module in &cores {
            graph.add_module_surface(module);
        }
        for module in &cores {
            graph.add_module_calls(module);
        }
        graph.resolve_roots(&roots).unwrap();
        let mut rooted = cores
            .iter()
            .find(|core| core.module == "choices.Models")
            .unwrap()
            .clone();
        graph.prune_module(&mut rooted);
        let retained = rooted
            .functions
            .iter()
            .filter(|f| f.trait_method.is_some())
            .map(|f| f.name.as_str())
            .collect::<HashSet<_>>();
        assert_eq!(retained, HashSet::from([choose.as_str(), select.as_str()]));
        cores.reverse();
    }
}
