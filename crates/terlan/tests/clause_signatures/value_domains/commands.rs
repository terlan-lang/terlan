//! A command returns Unit to the caller and a replacement record internally.
use super::{fs, run, write_provider, DOMAINS};

fn check_command(call: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    fs::write(
        root.join("src/provider/Cell.terl"),
        r#"module provider.Cell.
import std.core.Unit.
pub struct Cell[Item] { item: Item }.
pub constructor Cell[Item] { (item: Item): Cell[Item] -> Cell { item: item } }.
pub (mut cell: Cell[T]) replace(item: T): Unit -> Cell(item).
pub (mut cell: Cell[T]) update(convert: (T) -> T): Unit -> Cell(convert(cell.item)).
"#,
    )
    .unwrap();
    let mut source = String::from(
        r#"import provider.Domains.
import std.core.Unit.
import provider.Cell.
"#,
    );
    let mut checks = String::new();
    for i in 0..DOMAINS.len() {
        source.push_str(&format!(
            r#"verify{i}(flag: Bool): Bool ->
    let a = Domains.left{i}();
    let b = Domains.right{i}();
    let selected = if {{flag -> a; _ -> b}};
    let cell = Cell(b);
    let prior = cell;
    let done = {call};
    Domains.scalar{i}(cell.item) and cell.item == selected and prior.item == b and done == Unit.
"#
        ));
        checks.push_str(&format!(
            "assert(verify{i}(true)); assert(verify{i}(false));\n"
        ));
    }
    fs::write(root.join("Commands.terls"), source + &checks + "Unit.\n").unwrap();
    for mode in ["check", "run"] {
        run(root, &[mode, "Commands.terls"], true);
    }
}

#[test]
fn mutable_receiver_replacements_preserve_value_domains() {
    check_command("cell.replace(selected)");
}

#[test]
fn mutable_receiver_callbacks_preserve_value_domains() {
    check_command("cell.update((_x) -> selected)");
}

#[test]
fn conditional_command_returns_unit_and_updates_only_the_selected_owner() {
    check_command("if { flag -> cell.replace(a); _ -> Unit }");
}

#[test]
fn case_command_callbacks_write_back_across_value_domains() {
    check_command("case flag { true -> cell.update((_old) -> a); false -> Unit }");
}

#[test]
fn nested_conditional_commands_preserve_snapshots_across_value_domains() {
    check_command("if { flag -> let _first = cell.replace(b); case flag { true -> cell.replace(a); _ -> Unit }; _ -> Unit }");
}

#[test]
fn branch_commands_preserve_the_other_result_and_previous_lists() {
    super::run_domains("import std.vm.Process.\n", |i| {
        format!(
            r#"let values = [b];
    let prior = values;
    let result = if {{
        flag -> let _pause = Process.yield_now(); let _added = values.push(a); a;
        _ -> b
    }};
    Domains.items{i}(values) and Domains.scalar{i}(result)
        and values == (if {{flag -> [b,a]; _ -> [b]}}) and prior == [b]
        and result == (if {{flag -> a; _ -> b}})"#
        )
    });
}

#[test]
fn nested_case_commands_preserve_separate_owners_and_the_checked_result() {
    super::run_domains("", |i| {
        format!(
            r#"let left = [a];
    let right = [b];
    let prior_left = left;
    let prior_right = right;
    let result = case flag {{
        true -> if {{ flag -> let _added = right.push(a); a; _ -> b }};
        false -> let _added = left.push(b); b
    }};
    Domains.items{i}(left) and Domains.items{i}(right) and Domains.scalar{i}(result)
        and left == (if {{flag -> [a]; _ -> [a,b]}})
        and right == (if {{flag -> [b,a]; _ -> [b]}})
        and prior_left == [a] and prior_right == [b] and result == (if {{flag -> a; _ -> b}})"#
        )
    });
}

const INDEX: &str = r#"import std.collections.Index.{IndexGet, IndexSet}.
pub struct Slot[V] { item: V }.
pub impl IndexGet[Int, V] for Slot[V] {
    (slot: Slot[V]) get_at(_key: Int): V -> slot.item.
}.
pub impl IndexSet[Int, V] for Slot[V] {
    (mut _slot: Slot[V]) set_at(_key: Int, item: V): Unit -> Slot {item: item}.
}.
"#;

#[test]
fn indexed_bound_reads_keep_the_selected_payload() {
    super::run_domains(
        &format!("{INDEX}read[P: IndexGet[Int, V], V](slot: P, key: Int): V -> slot[key].\n"),
        |i| {
            format!(
                r#"let chosen = if {{flag -> a; _ -> b}};
    let slot = Slot {{item: chosen}};
    let value = read(slot, 0);
    Domains.scalar{i}(value) and value == chosen"#
            )
        },
    );
}

#[test]
fn indexed_bound_writes_preserve_the_old_snapshot() {
    super::run_domains(
        &format!("{INDEX}replace[P: IndexSet[Int, V], V](slot: P, value: V): P -> slot[0] = value; slot.\n"),
        |i| format!(r#"let chosen = if {{flag -> a; _ -> b}};
    let slot = Slot {{item: b}};
    let updated = replace(slot, chosen);
    Domains.scalar{i}(updated.item) and updated.item == chosen and slot.item == b"#),
    );
}

#[test]
fn indexed_bound_commands_rebind_across_suspensions() {
    super::run_domains(&format!("import std.vm.Process.\n{INDEX}"), |i| {
        format!(
            r#"let slot = Slot {{item: b}};
    let original = slot;
    let _before = Process.yield_now();
    slot[0] = a;
    let first = slot;
    let _between = Process.yield_now();
    slot[0] = if {{flag -> b; _ -> a}};
    let _after = Process.yield_now();
    Domains.scalar{i}(slot.item) and slot.item == (if {{flag -> b; _ -> a}})
        and first.item == a and original.item == b"#
        )
    });
}

#[test]
fn indexed_bound_receiver_and_bracket_commands_share_the_same_contract() {
    super::run_domains(
        &format!("{INDEX}replace[P: IndexSet[Int, V], V](slot: P, value: V): P -> slot.set_at(0, value); slot.\n"),
        |i| format!(r#"let chosen = if {{flag -> a; _ -> b}};
    let slot = Slot {{item: b}};
    let updated = replace(slot, chosen);
    Domains.scalar{i}(updated.item) and updated.item == chosen and slot.item == b"#),
    );
}

#[test]
fn indexed_bound_writes_require_independent_key_and_value_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    super::write_provider(root);
    let mut invalid = format!(
        "import provider.Domains.\nimport std.core.Unit.\nimport std.core.Option.{{Option}}.\nimport std.core.Result.{{Result}}.\nimport std.vm.{{Bytes, BitString}}.\n{INDEX}"
    );
    for i in 0..super::DOMAINS.len() {
        let ty = super::caller_type(i);
        invalid.push_str(&format!(
            "wrongKey{i}(slot: Slot[{ty}], k: Dynamic, item: {ty}): Unit -> slot[k] = item.\n\
             wrongValue{i}(slot: Slot[List[{ty}]], item: Dynamic): Unit -> slot[0] = item.\n"
        ));
    }
    super::fs::write(root.join("Invalid.terls"), invalid + "Unit.\n").unwrap();
    let errors = super::run(root, &["check", "Invalid.terls"], false);
    assert_eq!(
        errors
            .matches("cannot find IndexSet.set_at implementation")
            .count(),
        2 * super::DOMAINS.len(),
        "{errors}"
    );
}
