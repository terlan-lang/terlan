//! Source interfaces reachable from explicitly selected check inputs.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use terlan_native_planning::{SourceModule, SourceModuleIndex};

use crate::commands::source_layout::{
    expected_module_name_for_source_path, validate_module_layout,
};
use crate::formal_pipeline::{
    parse_source_as_syntax_output, source_dependency_modules, terlan_check_sources_in_dir,
};
use crate::terlan_syntax::SyntaxModuleOutput;
use crate::CliState;

pub(super) type SourceInput = (PathBuf, String, SyntaxModuleOutput);

/// Indexes paths first, then parses only selected files and their import closure.
pub(super) fn collect(
    roots: &[PathBuf],
    selected: &HashSet<PathBuf>,
    state: &CliState,
) -> Result<Vec<SourceInput>, String> {
    let roots = roots
        .iter()
        .map(|root| {
            root.canonicalize().map_err(|error| {
                format!(
                    "cannot resolve check source root {}: {error}",
                    root.display()
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut modules = Vec::new();
    let mut seen = BTreeSet::new();
    for root in &roots {
        for path in terlan_check_sources_in_dir(root).map_err(|error| error.to_string())? {
            let identity = expected_module_name_for_source_path(root, &path)?;
            let path = path.canonicalize().map_err(|error| error.to_string())?;
            if seen.insert((identity.clone(), path.clone())) {
                modules.push(SourceModule {
                    identity,
                    root: root.clone(),
                    path,
                });
            }
        }
    }
    let index = SourceModuleIndex::new(modules).map_err(|error| error.to_string())?;
    let mut inputs = BTreeMap::new();
    let mut initial = Vec::new();
    let mut selected = selected.iter().collect::<Vec<_>>();
    selected.sort();
    for path in selected {
        let input = read(path, state)?;
        if let Some(root) = roots.iter().find(|root| path.starts_with(root)) {
            validate_module_layout(root, path, &input.2.module_name)?;
        }
        initial.extend(source_dependency_modules(&input.2));
        inputs.insert(path.clone(), input);
    }
    index.transitive_closure(initial, &mut |module| {
        if !inputs.contains_key(&module.path) {
            let input = read(&module.path, state)?;
            validate_module_layout(&module.root, &module.path, &input.2.module_name)?;
            inputs.insert(module.path.clone(), input);
        }
        Ok::<_, String>(
            source_dependency_modules(&inputs[&module.path].2)
                .into_iter()
                .collect(),
        )
    })?;
    Ok(inputs.into_values().collect())
}

fn read(path: &Path, state: &CliState) -> Result<SourceInput, String> {
    let display = path.to_string_lossy();
    let source = crate::support::read_file(&display)?;
    let syntax = parse_source_as_syntax_output(&display, &source).map_err(|error| {
        crate::formal_pipeline::render_source_parse_error(&display, &error, state.diagnostic_format)
    })?;
    Ok((path.to_path_buf(), source, syntax))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_transitive_dependencies_without_parsing_unreachable_sources() {
        let fixture = tempfile::tempdir().expect("fixture");
        let own = fixture.path().join("src");
        let dependency = fixture.path().join("dependency");
        std::fs::create_dir_all(own.join("app")).unwrap();
        std::fs::create_dir_all(dependency.join("dep")).unwrap();
        let selected = own.join("app/Selected.terl");
        let provider = dependency.join("dep/Provider.terl");
        let transitive = dependency.join("dep/Transitive.terl");
        std::fs::write(
            &selected,
            "module app.Selected.\nimport dep.Provider.\npub value(): Int -> Provider.value().\n",
        )
        .unwrap();
        std::fs::write(&provider, "module dep.Provider.\nimport dep.Transitive.\npub value(): Int -> Transitive.value().\n").unwrap();
        std::fs::write(
            &transitive,
            "module dep.Transitive.\npub value(): Int -> 7.\n",
        )
        .unwrap();
        for path in [
            own.join("app/Unused.terl"),
            dependency.join("dep/Unused.terl"),
        ] {
            std::fs::write(path, "not valid Terlan").unwrap();
        }
        let roots = vec![own, dependency];
        let selected_paths = HashSet::from([selected.canonicalize().unwrap()]);
        let inputs = collect(&roots, &selected_paths, &CliState::default()).unwrap();
        let modules = inputs
            .iter()
            .map(|(_, _, syntax)| syntax.module_name.as_str())
            .collect::<BTreeSet<_>>();
        assert_eq!(
            modules,
            BTreeSet::from(["app.Selected", "dep.Provider", "dep.Transitive"])
        );

        std::fs::write(&transitive, "not valid Terlan").unwrap();
        let error = collect(&roots, &selected_paths, &CliState::default()).unwrap_err();
        assert!(error.contains("Transitive.terl"), "{error}");
    }
}
