//! Inheritance evidence shared by TypeScript binding generation and type checking.

use oxc_ast::ast::{Expression, Statement};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

pub(crate) const LIBRARY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../std/js/fixtures/lib.dom.d.ts"
));

pub(crate) fn extends(actual: &str, bound: &str) -> bool {
    let (Some(actual), Some(bound)) = (
        actual.strip_prefix("std.js.Dom."),
        bound.strip_prefix("std.js.Dom."),
    ) else {
        return false;
    };
    static BASES: OnceLock<BTreeMap<String, BTreeSet<String>>> = OnceLock::new();
    let bases = BASES.get_or_init(parse_bases);
    let mut pending = vec![actual];
    let mut visited = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if name == bound {
            return true;
        }
        if visited.insert(name) {
            if let Some(parents) = bases.get(name) {
                pending.extend(parents.iter().map(String::as_str));
            }
        }
    }
    false
}

fn parse_bases() -> BTreeMap<String, BTreeSet<String>> {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, LIBRARY, oxc_span::SourceType::d_ts()).parse();
    assert!(
        parsed.errors.is_empty(),
        "invalid pinned browser declarations"
    );
    let mut bases: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for statement in parsed.program.body {
        let Statement::TSInterfaceDeclaration(interface) = statement else {
            continue;
        };
        if interface.type_parameters.is_some() {
            continue;
        }
        let parents = interface
            .extends
            .iter()
            .filter_map(|parent| match &parent.expression {
                Expression::Identifier(name) if parent.type_arguments.is_none() => {
                    Some(name.name.to_string())
                }
                _ => None,
            });
        bases
            .entry(interface.id.name.to_string())
            .or_default()
            .extend(parents);
    }
    bases
}
