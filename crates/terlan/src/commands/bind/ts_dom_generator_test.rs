use super::*;

/// Compiler cache identities cannot change the reviewed binding manifest.
#[test]
fn reviewed_hashes_ignore_disposable_sidecars_but_track_api_changes() {
    let mut files = vec![
        GeneratedBindingFile {
            path: "std/summaries/std.js.Example.typi".into(),
            contents: "module std.js.Example. pub value(): Int.".into(),
        },
        GeneratedBindingFile {
            path: "std/summaries/std.js.Example.typi.deps".into(),
            contents: "old compiler fingerprint".into(),
        },
    ];
    let original = generated_file_hashes(&files).unwrap();
    assert_eq!(original.len(), 1);
    files[1].contents = "new compiler fingerprint".into();
    assert_eq!(generated_file_hashes(&files).unwrap(), original);
    files.pop();
    assert_eq!(generated_file_hashes(&files).unwrap(), original);
    files[0].contents = "module std.js.Example. pub value(): String.".into();
    assert_ne!(generated_file_hashes(&files).unwrap(), original);
}

#[test]
fn unavailable_aliases_are_removed_transitively_after_qualification() {
    let declarations = parse_ts_declaration_file(
        "type Broken = Missing; type Forwarded = Broken; interface Holder { value: Forwarded; }",
    )
    .expect("parse alias chain");
    let mut mapping = map_ts_declarations_to_dom_modules(&declarations);
    type_resolution::qualify(&mut mapping);
    assert!(mapping
        .modules
        .iter()
        .all(|module| !matches!(module.type_name.as_str(), "Broken" | "Forwarded")));
    let holder = mapping
        .modules
        .iter()
        .find(|module| module.type_name == "Holder")
        .expect("holder remains available");
    assert!(holder.members.is_empty());
    assert!(mapping
        .skipped
        .iter()
        .any(|skipped| skipped.source.ends_with("Forwarded")
            && skipped.reason == "ts_bindgen.unresolved_type_reference"));
}

#[test]
fn handwritten_javascript_value_types_remain_available() {
    let declarations = parse_ts_declaration_file(
        "interface Values { absent: null; missing: undefined; large: bigint; }",
    )
    .expect("parse platform value types");
    let mut mapping = map_ts_declarations_to_dom_modules(&declarations);
    type_resolution::qualify(&mut mapping);
    let values = mapping
        .modules
        .iter()
        .find(|module| module.type_name == "Values")
        .expect("values module");
    assert_eq!(values.members.len(), 3, "{:?}", mapping.skipped);
}
