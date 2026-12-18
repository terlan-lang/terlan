pub(super) use super::test_support::*;
pub(super) use super::*;

#[cfg(test)]
#[path = "expression_test/assignment_templates_and_html.rs"]
mod assignment_templates_and_html;
#[cfg(test)]
#[path = "expression_test/comprehensions_calls_and_collections.rs"]
mod comprehensions_calls_and_collections;
#[cfg(test)]
#[path = "expression_test/constructor_alias_coverage_test.rs"]
mod constructor_alias_coverage_test;
#[cfg(test)]
#[path = "expression_test/constructor_tags_test.rs"]
mod constructor_tags_test;
#[cfg(test)]
#[path = "expression_test/finite_coverage.rs"]
mod finite_coverage;
#[cfg(test)]
#[path = "expression_test/json_encodable.rs"]
mod json_encodable;
#[cfg(test)]
#[path = "expression_test/operators_fields_and_control.rs"]
mod operators_fields_and_control;
#[cfg(test)]
#[path = "expression_test/record_union_patterns.rs"]
mod record_union_patterns;
#[cfg(test)]
#[path = "expression_test/signature_names.rs"]
mod signature_names;

#[path = "expression_test/keyed_patterns.rs"]
mod keyed_patterns;
