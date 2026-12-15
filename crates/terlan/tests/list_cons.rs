//! Two prepends must retain the tuple schema through lexical lowering.
use std::fs;
use std::process::Command;

#[test]
fn typed_prepend_supports_direct_and_fallible_consumers() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("probe")).unwrap();
    let file = dir.path().join("probe/ConsTest.terl");
    let source = r#"
module probe.ConsTest.

import std.core.Option.{Some}.

cash(n: Int): Int -> n + 2.

matches(xs: List[{Int, Int}]): Bool ->
    case xs {
        [{_, _}, {_, first}, {_, second}, {_, third}] ->
            first == 27 and second == 2 and third == 3;
        _ -> false
    }.

@test
pub inline(): Bool ->
    when {
        Some(dividends) <- Some(3);
        Some(wages) <- Some(4);
        Some(rent) <- Some(5);
        costs <- [{wages, cash(0)}, {rent, cash(1)}];
        debits <- [{dividends, cash(25)} | costs];
        Some(ok) <- Some(matches([{rent, cash(1)} | debits]))
    } else {
        _ -> false
    };
    ok.
"#;
    for body in [
        source.to_string(),
        source
            .replace(
                ";\n        Some(ok) <- Some(matches([{rent, cash(1)} | debits]))",
                "",
            )
            .replace("    ok.", "    matches([{rent, cash(1)} | debits])."),
        source.replace(
            "debits <- [{dividends, cash(25)}",
            "amount <- cash(25);\n        debits <- [{dividends, amount}",
        ),
    ] {
        fs::write(&file, body).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_terlc"))
            .current_dir(dir.path())
            .arg("test")
            .arg(&file)
            .output()
            .unwrap();
        let report = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{report}");
        assert!(report.contains("test inline ... ok"), "{report}");
    }
}
