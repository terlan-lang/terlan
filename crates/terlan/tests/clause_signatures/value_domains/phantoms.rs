//! Phantom parameters must drive dispatch even with identical payload layouts.
use super::{caller_type, fs, run, run_with_modules, write_provider, DOMAINS};

const TAGS: &str = r#"import provider.Domains.
import std.core.Unit.
import std.vm.{Bytes, BitString}.
import std.core.Option.Option.
import std.core.Result.Result.
import std.collections.List.
module provider.Tags.
pub struct First { label: Int }.
pub struct Second { label: Int }.
pub opaque type Tagged[A, B, T] = T.
pub tagged[T](item: T): Tagged[First, Second, T] -> Tagged(item).
pub (value: Tagged[A, B, T]) payload(): T -> value.
pub (value: Tagged[A, B, T]) swapped(): Tagged[B, A, T] -> Tagged(value.payload()).
pub repeat[T](item: Tagged[Second, Second, T]): T -> item.payload().
"#;

const IMPORTS: &str = "import provider.Tags.{tagged, swapped, payload}.\n";

#[test]
fn swapped_phantom_overloads_preserve_value_domains() {
    let mut provider = TAGS.to_owned();
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        provider.push_str(&format!(
            r#"pub flipped{i}(v: Tagged[First, Second, {ty}]): Bool -> false.
pub flipped{i}(v: Tagged[Second, First, {ty}]): Bool -> true.
"#
        ));
    }
    run_with_modules(&[("Tags", &provider)], "import provider.Tags.\n", |i| {
        format!(
            r#"let selected = if {{flag -> a; _ -> b}};
    let original = Tags.tagged(selected);
    let reversed = original.swapped();
    let answer = reversed.payload();
    Tags.flipped{i}(original) == false and Tags.flipped{i}(reversed)
        and Domains.scalar{i}(answer) and answer == selected"#
        )
    });
}

#[test]
fn swapped_phantom_traits_preserve_value_domains() {
    let mut provider = format!(
        "{TAGS}pub trait Orientation[X] {{ (item: X) flipped(): Int. }}.\npub reversed[X: Orientation](item: X): Int -> item.flipped().\n"
    );
    for i in 0..DOMAINS.len() {
        let ty = caller_type(i);
        for (first, second, answer) in [("First", "Second", 2 * i), ("Second", "First", 2 * i + 1)]
        {
            let owner = format!("Tagged[{first}, {second}, {ty}]");
            provider.push_str(&format!(
                "pub impl Orientation for {owner} {{ (item: {owner}) flipped(): Int -> {answer}. }}.\n"
            ));
        }
    }
    run_with_modules(&[("Tags", &provider)], "import provider.Tags.\n", |i| {
        let original_id = 2 * i;
        let swapped_id = original_id + 1;
        format!(
            r#"let original = Tags.tagged(if {{flag -> a; _ -> b}});
    let swapped = original.swapped();
    Tags.reversed(original) == {original_id} and Tags.reversed(swapped) == {swapped_id}
        and Domains.scalar{i}(swapped.payload())"#
        )
    });
}

#[test]
fn nested_phantom_payloads_preserve_value_domains() {
    run_with_modules(&[("Tags", TAGS)], IMPORTS, |i| {
        format!(
            r#"let selected = if {{flag -> a; _ -> b}};
    let values = [tagged(tagged(selected))];
    let answer = values[0].payload().payload();
    Domains.scalar{i}(answer) and answer == selected"#
        )
    });
}

#[test]
fn swapped_phantoms_cannot_satisfy_repeated_parameters() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_provider(root);
    fs::write(root.join("src/provider/Tags.terl"), TAGS).unwrap();
    let mut source =
        String::from("import provider.Tags.\nimport provider.Domains.\nimport std.core.Unit.\n");
    for i in 0..DOMAINS.len() {
        source.push_str(&format!(
            "bad{i}(): Bool -> let v = Tags.repeat(Tags.tagged(Domains.left{i}()).swapped()); true.\n"
        ));
    }
    fs::write(root.join("Reject.terls"), source + "Unit.\n").unwrap();
    let error = run(root, &["check", "Reject.terls"], false);
    assert_eq!(
        error.matches("expected: provider.Tags.Second").count(),
        DOMAINS.len(),
        "{error}"
    );
}
