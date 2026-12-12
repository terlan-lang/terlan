use super::*;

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
