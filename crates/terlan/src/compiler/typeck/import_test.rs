pub(super) use super::test_support::*;
pub(super) use super::*;

#[cfg(test)]
#[path = "import_test/alias_imports.rs"]
mod alias_imports;
#[cfg(test)]
#[path = "import_test/call_locations.rs"]
mod call_locations;
#[cfg(test)]
#[path = "import_test/generic_signatures.rs"]
mod generic_signatures;
#[cfg(test)]
#[path = "import_test/imported_function_trait_bounds.rs"]
mod imported_function_trait_bounds;
#[cfg(test)]
#[path = "import_test/primary_type_paths.rs"]
mod primary_type_paths;
#[cfg(test)]
#[path = "import_test/signatures_and_function_imports.rs"]
mod signatures_and_function_imports;
#[cfg(test)]
#[path = "import_test/visibility_and_function_values.rs"]
mod visibility_and_function_values;
