//! Specialize a string-dispatched native API into ordinary typed Terlan modules.
//! Catalogs supply names and documentation only. Signatures come from the
//! reviewed provider functions and never from catalog text.
use super::*;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SelectorCatalog {
    path: String,
    provider: String,
    module_prefix: String,
    factory: String,
    members: BTreeMap<String, MemberPolicy>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MemberPolicy {
    function: String,
    prefix: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    members: Vec<Member>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    name: String,
    kind: String,
    documentation: String,
}

pub(super) fn expand(
    manifest: &mut NativeBindingManifest,
    root: &Path,
) -> Result<(), CppBindingError> {
    let mut names = manifest
        .modules
        .iter()
        .map(|m| m.module.clone())
        .collect::<BTreeSet<_>>();
    for catalog in std::mem::take(&mut manifest.selector_catalogs) {
        validate_input_path(root, &catalog.path)?;
        validate_identifier_path("catalog module prefix", &catalog.module_prefix)?;
        let provider = manifest
            .modules
            .iter()
            .find(|m| m.module == catalog.provider)
            .ok_or_else(|| format!("unknown catalog provider `{}`", catalog.provider))?;
        let bytes = fs::read(root.join(&catalog.path)).map_err(|e| e.to_string())?;
        let entries: Vec<Entry> = serde_json::from_slice(&bytes)
            .map_err(|e| format!("invalid selector catalog `{}`: {e}", catalog.path))?;
        if entries.is_empty() {
            return Err("empty selector catalog".into());
        }
        let mut expanded = Vec::new();
        for entry in entries {
            validate_lower_identifier("catalog entry", &entry.name)?;
            let suffix = entry
                .name
                .split('_')
                .filter(|s| !s.is_empty())
                .map(|s| s[..1].to_ascii_uppercase() + &s[1..])
                .collect::<String>();
            let module = format!("{}.{suffix}", catalog.module_prefix);
            if !names.insert(module.clone()) {
                return Err(format!("duplicate catalog module `{module}`").into());
            }
            let documentation = format!("Typed access to the {} operation.", entry.name);
            let factory = specialize(
                provider,
                &module,
                &catalog.factory,
                "new".into(),
                &entry.name,
                documentation.clone(),
                true,
            )?;
            let mut functions = vec![factory];
            for member in entry.members {
                let policy = catalog
                    .members
                    .get(&member.kind)
                    .ok_or_else(|| format!("unmapped selector kind `{}`", member.kind))?;
                functions.push(specialize(
                    provider,
                    &module,
                    &policy.function,
                    format!("{}{}", policy.prefix, member.name),
                    &member.name,
                    member.documentation,
                    true,
                )?);
            }
            let type_imports = provider
                .types
                .iter()
                .filter(|t| {
                    functions
                        .iter()
                        .any(|f| f.returns == t.name || f.args.iter().any(|a| a.ty == t.name))
                })
                .map(|t| format!("{}.{}", provider.module, t.name))
                .collect();
            expanded.push(NativeBindingModule {
                module,
                documentation,
                functions,
                type_imports,
                module_imports: vec![provider.module.clone()],
                types: vec![],
                function_families: vec![],
            });
        }
        manifest.modules.extend(expanded);
    }
    Ok(())
}

pub(super) fn specialize(
    provider: &NativeBindingModule,
    module: &str,
    function: &str,
    name: String,
    selector: &str,
    documentation: String,
    qualified: bool,
) -> Result<NativeBindingFunction, CppBindingError> {
    validate_lower_identifier("selector", selector)?;
    if documentation.contains("*/") || documentation.contains("/*") || documentation.contains('\0')
    {
        return Err("invalid selector documentation".into());
    }
    let leaf = provider
        .functions
        .iter()
        .find(|f| {
            f.name == function
                && f.visibility.is_public()
                && f.cpp_symbol.is_some()
                && f.fallible.is_none()
        })
        .ok_or_else(|| format!("missing public native selector function `{function}`"))?;
    let mut args = Vec::new();
    let mut call = Vec::new();
    let mut bound = false;
    for arg in &leaf.args {
        if arg.name == "selector" && arg.ty == "String" && !bound {
            call.push(format!("{selector:?}"));
            bound = true;
        } else {
            let mut copy = arg.clone();
            copy.sample = None;
            args.push(copy);
            call.push(arg.name.clone());
        }
    }
    if !bound {
        return Err(format!("function `{function}` requires a String selector argument").into());
    }
    let owner = if qualified {
        format!(
            "{}.",
            provider.module.rsplit('.').next().unwrap_or_default()
        )
    } else {
        String::new()
    };
    Ok(NativeBindingFunction {
        operation: format!("{module}.{name}"),
        name,
        args,
        documentation,
        terlan_body: Some(format!("{owner}{function}({})", call.join(", "))),
        cpp_symbol: None,
        projections: vec![],
        fallible: None,
        role: NativeFunctionRole::FreeFunction,
        visibility: NativeVisibility::Public,
        returns: leaf.returns.clone(),
        resource: leaf.resource,
        blocking: leaf.blocking,
    })
}
