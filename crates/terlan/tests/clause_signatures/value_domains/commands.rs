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
