//! Check independent trait arguments and explicit conversions through imported implementations.
use super::{caller_type, run_with_modules};

const MODEL: &str = r#"import std.core.String.{Convertable}.
module provider.Model.
pub struct Input[T] { item: T, visited: Bool }.
pub struct Output[T] { item: T, visited: Bool }.
pub pack[T](item: T): Input[T] -> Input {item: item, visited: false}.
pub impl Convertable[Output[T]] for Input[T] {
    (value: Input[T]) convert(): Output[T] ->
        Output {item: value.item, visited: true}.
}.
"#;

fn check(model: &str, imports: &str, declarations: &str, expression: &str) {
    run_with_modules(
        &[("Model", model)],
        &format!(
            r#"import provider.Model.{{Input, Output, pack}}.
import std.core.Option.{{Option}}.
import std.core.Result.{{Result}}.
import std.vm.{{Bytes, BitString}}.
{imports}
{declarations}
"#
        ),
        |i| {
            let expression = expression.replace('$', caller_type(i));
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let original = pack(chosen);
    let result = {expression};
    not original.visited and result.visited and Domains.scalar{i}(result.item) and result.item == chosen"#
            )
        },
    );
}

const IMPORT: &str = "import std.core.String.{Convertable}.";

#[test]
fn explicit_receiver_invokes_the_implementation() {
    check(MODEL, IMPORT, "", "original.convert()");
}

#[test]
fn imported_cast_invokes_the_implementation() {
    check(MODEL, IMPORT, "", "original as Output[$]");
}

#[test]
fn forwarded_conversion_preserves_the_independent_destination() {
    check(
        MODEL,
        IMPORT,
        "forward[S: Convertable[D], D](v: S): D -> v.convert().",
        "forward[Input[$], Output[$]](original)",
    );
}

const SECOND: &str = r#"module provider.Model.
pub struct Input[T] { item: T, visited: Bool }.
pub struct Output[T] { item: T, visited: Bool }.
pub pack[T](item: T): Input[T] -> Input {item: item, visited: false}.
pub trait Project[Destination, Source] {
    (value: Source) project(): Destination.
}.
pub impl Project[Output[T]] for Input[T] {
    (value: Input[T]) project(): Output[T] ->
        Output {item: value.item, visited: true}.
}.
"#;

#[test]
fn second_parameter_owner_supports_direct_aliases() {
    check(
        SECOND,
        "import provider.Model.{Project as Lift}.",
        "",
        "original.project()",
    );
}

#[test]
fn second_parameter_owner_keeps_the_first_argument_across_forwarding() {
    check(
        SECOND,
        "import provider.Model.{Project as Lift}.",
        "forward[S: Lift[D], D](v: S): D -> v.project().",
        "forward[Input[$], Output[$]](original)",
    );
}

#[test]
fn second_parameter_owner_infers_the_destination() {
    check(
        SECOND,
        "import provider.Model.{Project}.",
        "forward[S: Project[D], D](v: S): D -> v.project().",
        "forward(original)",
    );
}

#[test]
fn qualified_cast_invokes_the_implementation() {
    check(
        MODEL,
        "import provider.Model.\nimport std.core.String.{Convertable}.",
        "",
        "original as Model.Output[$]",
    );
}

#[test]
fn provider_cast_invokes_the_implementation() {
    let provider =
        format!("{MODEL}pub converted[T](value: Input[T]): Output[T] -> value as Output[T].\n");
    check(
        &provider,
        "import provider.Model.{converted}.",
        "",
        "converted(original)",
    );
}

#[test]
fn bounded_cast_invokes_the_implementation() {
    check(
        MODEL,
        IMPORT,
        "forward[S: Convertable[D], D](v: S): D -> v as D.",
        "forward[Input[$], Output[$]](original)",
    );
}

#[test]
fn aliased_conversion_trait_supplies_cast_evidence() {
    check(
        MODEL,
        "import std.core.String.{Convertable as Transform}.",
        "",
        "original as Output[$]",
    );
}

const ANOTHER: &str = r#"
pub struct Mirror[T] { item: T, visited: Bool }.
pub impl Convertable[Mirror[T]] for Input[T] {
    (value: Input[T]) convert(): Mirror[T] ->
        Mirror {item: value.item, visited: false}.
}.
"#;

#[test]
fn explicit_destinations_distinguish_same_layout_conversions() {
    check(&format!("{MODEL}{ANOTHER}"), "import std.core.String.{Convertable}.\nimport provider.Model.{Mirror}.", "",
    "original as Output[$]; let mirror = original as Mirror[$]; let _checked = assert(not mirror.visited and mirror.item == chosen)");
}

#[test]
fn bounded_destinations_select_the_same_implementations_as_direct_casts() {
    check(&format!("{MODEL}{ANOTHER}"), "import std.core.String.{Convertable}.\nimport provider.Model.{Mirror}.",
    "forward[S: Convertable[D], D](v: S): D -> v as D.",
    "forward[Input[$], Output[$]](original); let mirror = forward[Input[$], Mirror[$]](original); let _checked = assert(not mirror.visited and mirror.item == chosen)");
}

fn check_diagnostic(target: &str, annotation: &str, diagnostic: &str) {
    check_rejected_expression(target, annotation, diagnostic, "original as {target}");
}

fn check_rejected_expression(target: &str, annotation: &str, diagnostic: &str, cast: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    super::fs::write(
        root.join("src/provider/Model.terl"),
        format!("{MODEL}pub struct Other[T] {{ item: T, visited: Bool }}.\n"),
    )
    .unwrap();
    let mut source = String::from(
        r#"import provider.Domains.
import std.core.String.{Convertable}.
import provider.Model.{Input, Output, Other}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
import std.vm.{Bytes, BitString}.
import std.core.Unit.
"#,
    );
    for i in 0..super::DOMAINS.len() {
        let ty = caller_type(i);
        let expression = cast
            .replace("{target}", &format!("{target}[{ty}]"))
            .replace("{ty}", ty);
        source.push_str(&format!(
            "{annotation}reject{i}(original: Input[{ty}]): {target}[{ty}] -> {expression}.\n"
        ));
    }
    super::fs::write(root.join("Conversion.terls"), source + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Conversion.terls"], false);
    assert_eq!(
        errors.matches(diagnostic).count(),
        super::DOMAINS.len(),
        "{errors}"
    );
}

#[test]
fn unrelated_target_cannot_reuse_same_layout_conversion() {
    check_diagnostic("Other", "", "requires trait-backed conversion");
}

#[test]
fn casting_cannot_bypass_the_conversion_purity_contract() {
    check_diagnostic("Output", "@pure\n", "without a purity contract");
}

#[test]
fn assignable_cast_never_invokes_an_effectful_conversion() {
    check(
        MODEL,
        IMPORT,
        "@pure\nidentity[T](v: Input[T]): Input[T] -> v as Input[T].",
        "identity(original).convert()",
    );
}

#[test]
fn separate_key_and_value_binders_survive_imported_list_conversions() {
    run_with_modules(
        &[(
            "Entries",
            r#"module provider.Entries.
pub struct Table[K, V] { entries: List[{K,V}] }.
pub trait ToTable[Source, K, V] {
    (values: Source) to_table(): Table[K,V].
}.
pub impl ToTable[K,V] for List[{K,V}] {
    (values: List[{K,V}]) to_table(): Table[K,V] -> Table {entries: values}.
}.
"#,
        )],
        "import provider.Entries.{Table, ToTable}.\n",
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let table = [{{flag, chosen}}].to_table();
    case table.entries {{
        [{{key, value}}] -> key == flag and Domains.scalar{i}(value) and value == chosen;
        _ -> false
    }}"#
            )
        },
    );
}

#[test]
fn declared_implementation_keeps_second_parameter_owner_across_imports() {
    let model = SECOND
        .replace(
            "Input[T] { item:",
            "Input[T] implements Project[Output[T]] { item:",
        )
        .replace(
            "pub impl Project[Output[T]] for Input[T] {\n    (value:",
            "pub (value:",
        )
        .replace("visited: true}.\n}.", "visited: true}.");
    check(
        &model,
        "import provider.Model.{Project as Lift}.",
        "forward[S: Lift[D], D](v: S): D -> v.project().",
        "forward(original)",
    );
}

#[test]
fn explicit_open_casts_preserve_values_across_suspension() {
    super::run_domains(
        r#"import std.vm.Process.
retain(v: Term): Term -> v.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let left = retain(chosen as Term);
    let right = chosen as Dynamic;
    let _yield = Process.yield_now();
    Domains.scalar{i}(chosen) and left == chosen and chosen == right and left == right"#
            )
        },
    );
}

#[test]
fn projected_cast_retains_the_operand_through_a_suspending_conversion() {
    let model = format!(r#"import std.vm.Process.
{}"#, MODEL.replace(
        "Output {item: value.item, visited: true}.",
        "let _yield = Process.yield_now(); Output {item: value.item, visited: not value.visited}."
    ));
    check(
        &model,
        IMPORT,
        "struct Boxed[T] { inner: Input[T] }.",
        "Boxed {inner: original}.inner as Output[$]",
    );
}

#[test]
fn typed_none_and_present_values_keep_their_declared_owner_across_yield() {
    super::run_domains(
        r#"import std.core.Option.{Some, None, Option}.
import std.vm.Process.
choose[T](item: T, present: Bool): Option[T] -> if {present -> Some(item); _ -> None}.
"#,
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let before = choose(chosen, flag) as Term;
    let remaining = choose(chosen, not flag);
    let _yield = Process.yield_now();
    let expected = choose(chosen, flag);
    before == expected and case remaining {{ Some(item) -> not flag and Domains.scalar{i}(item) and item == chosen; None -> flag }}"#
            )
        },
    );
}

#[test]
fn conversion_target_does_not_make_an_ordinary_call_unambiguous() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    super::fs::write(
        root.join("src/provider/Model.terl"),
        format!("{MODEL}{ANOTHER}"),
    )
    .unwrap();
    let mut source = String::from(
        r#"import provider.Domains.
import std.core.String.{Convertable}.
import provider.Model.{pack}.
import std.core.Unit.
"#,
    );
    for i in 0..super::DOMAINS.len() {
        source.push_str(&format!(
            "bad{i}(): Bool -> let _bad = pack(Domains.left{i}()).convert(); true.\n"
        ));
    }
    super::fs::write(root.join("Ambiguous.terls"), source + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Ambiguous.terls"], false);
    assert_eq!(
        errors
            .matches("ambiguous trait receiver method `convert`")
            .count(),
        super::DOMAINS.len(),
        "{errors}"
    );
}

#[test]
fn explicit_cast_does_not_call_an_unrelated_receiver() {
    check(
        &format!("{MODEL}pub (value: Input[T]) convert(): Output[T] -> Output {{item: value.item, visited: false}}.\n"),
        IMPORT,
        "",
        "original as Output[$]",
    );
}

#[test]
fn cast_accepts_a_selected_destination_alias() {
    check(
        MODEL,
        "import std.core.String.{Convertable}.\nimport provider.Model.{Output as Destination}.",
        "",
        "original as Destination[$]",
    );
}

#[test]
fn local_conversion_proof_executes_its_declared_function() {
    super::run_domains(
        r#"import std.core.Option.{Option}.
import std.core.Result.{Result}.
import std.vm.{Bytes, BitString}.
struct Original[T] { item: T, visited: Bool }.
struct Converted[T] { item: T, visited: Bool }.
trait Convertable[From, To] { convert(value: From): To. }.
impl Convertable[Original[T], Converted[T]] for Converted[T] {
    convert(value: Original[T]): Converted[T] ->
        Converted {item: value.item, visited: true}.
}.
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let source = Original {{item: chosen, visited: false}};
    let output = source as Converted[{ty}];
    output.visited and Domains.scalar{i}(output.item) and output.item == chosen"#
            )
        },
    );
}

#[test]
fn widening_before_and_after_a_yield_preserves_static_and_runtime_types() {
    super::run_domains("import std.vm.Process.\n", |i| {
        format!(
            r#"let chosen = if {{flag -> a; _ -> b}};
    let left = chosen as Term;
    let _yield = Process.yield_now();
    let right = chosen as Dynamic;
    Domains.scalar{i}(chosen) and left == chosen and chosen == right and left == right"#
        )
    });
}

#[test]
fn direct_projection_from_a_generic_literal_keeps_the_operand() {
    check(
        MODEL,
        IMPORT,
        "struct Boxed[T] { inner: Input[T] }.",
        "Boxed {inner: original}.inner.convert()",
    );
}

#[test]
fn erased_source_cannot_borrow_the_original_conversion() {
    check_rejected_expression(
        "Output",
        "",
        "requires trait-backed conversion",
        "(original as Dynamic) as {target}",
    );
}

#[test]
fn term_source_cannot_borrow_the_original_conversion() {
    check_rejected_expression(
        "Output",
        "",
        "requires trait-backed conversion",
        "(original as Term) as {target}",
    );
}

#[test]
fn same_layout_source_cannot_borrow_another_implementation() {
    check_rejected_expression(
        "Output",
        "",
        "requires trait-backed conversion",
        "Other {item: original.item, visited: false} as {target}",
    );
}

/// Casts in a collection must run before the field is stored. Read the
/// result after a suspension so both the writer and reader use its ABI.
fn stored_cast(ty: &str, expression: &str, pattern: &str, domain: &str) {
    super::run_domains(
        &format!(
            r#"import std.vm.Process.
import std.core.Option.{{Some, None, Option}}.
publish(input: {domain}): {ty} -> {expression}.
read(saved: {ty}, original: {domain}): Bool ->
    let _yielded = Process.yield_now();
    case saved {{ {pattern} -> value == original; _ -> false }}.
"#
        ),
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let stored = publish(chosen);
    Domains.scalar{i}(chosen) and read(stored, chosen)"#
            )
        },
    );
}

#[test]
fn dynamic_cast_in_term_list_survives_suspension() {
    stored_cast("List[Term]", "[input as Dynamic]", "[value]", "Term");
}

#[test]
fn term_cast_in_dynamic_list_survives_suspension() {
    stored_cast("List[Dynamic]", "[input as Term]", "[value]", "Dynamic");
}

#[test]
fn nested_cast_in_tagged_list_survives_suspension() {
    stored_cast(
        "List[Option[Term]]",
        "[Some(input as Dynamic)]",
        "[Some(value)]",
        "Term",
    );
}

#[test]
fn nested_cast_in_record_list_survives_suspension() {
    stored_cast(
        "List[{entry: Dynamic}]",
        "[{entry: input as Term}]",
        "[{entry: value}]",
        "Dynamic",
    );
}

/// Check a recursive collection through its declared record variant, not
/// just the presence of a list-construction operation in native IR.
#[test]
fn recursive_list_cast_preserves_nested_record_payloads() {
    super::run_domains(
        r#"import std.vm.{Bytes, BitString, Process}.
import std.core.Option.{Option}.
import std.core.Result.{Result}.
"#,
        |i| {
            let ty = caller_type(i);
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let leaf = Leaf{i} {{value: chosen}};
    Domains.scalar{i}(chosen) and read{i}(wrap{i}(leaf), leaf).
struct Leaf{i} {{ value: {ty} }}.
type Node{i} = Leaf{i} | List[Node{i}].
wrap{i}(leaf: Leaf{i}): Node{i} -> [[leaf] as List[Leaf{i}]].
read{i}(input: Node{i}, expected: Leaf{i}): Bool ->
    let _yielded = Process.yield_now();
    case input {{ [[Leaf{i} {{value: payload}}]] -> payload == expected.value; _ -> false }}"#
            )
        },
    );
}
