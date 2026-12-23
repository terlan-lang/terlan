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
    let done = cell.{call};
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
    check_command("replace(selected)");
}

#[test]
fn mutable_receiver_callbacks_preserve_value_domains() {
    check_command("update((_x) -> selected)");
}
