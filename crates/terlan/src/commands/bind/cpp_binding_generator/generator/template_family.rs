//! Generate a closed set of concrete C++ types and matching Terlan calls.
//! Template arguments are structured names, never pasted C++ expressions.
use super::*;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Family {
    dispatch: String,
    provider: String,
    module: String,
    functions: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    types: BTreeMap<String, Type>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    accessors: BTreeMap<String, Accessor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owned_base: Option<Type>,
    /// Runtime arguments forwarded by the adapter to each selected method.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    arguments: Option<u8>,
}

/// A reviewed C++ accessor, optionally restricted to specific receiver types.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Accessor {
    method: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    receivers: Vec<Type>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    index: Option<u32>,
}

impl Family {
    fn selectors(&self) -> impl Iterator<Item = &String> {
        self.types.keys().chain(self.accessors.keys())
    }
}

impl Accessor {
    fn render(
        &self,
        key: &str,
        arguments: Option<u8>,
        header: &mut String,
    ) -> Result<String, CppBindingError> {
        validate_cpp_identifier("accessor method", &self.method)?;
        let (args, description) = match (arguments, self.index) {
            (Some(_), Some(_)) => {
                return Err(format!("accessor `{key}` cannot combine arguments and index").into());
            }
            (Some(_), None) => ("std::forward<Args>(args)...".to_owned(), "...".to_owned()),
            (None, index) => {
                let literal = index.map(|n| n.to_string()).unwrap_or_default();
                (literal.clone(), literal)
            }
        };
        let call = format!("{}({args})", self.method);
        if !self.receivers.is_empty() {
            let guards = self
                .receivers
                .iter()
                .map(|ty| {
                    ty.render(false)
                        .map(|name| format!("std::is_same_v<std::decay_t<Object>, {name}>"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            header.push_str(&format!("  if constexpr ({}) {{\n  ", guards.join(" || ")));
        }
        header.push_str(&format!(
            "  if (key == \"{key}\") return std::forward<Visitor>(visit)(object.{call});\n"
        ));
        if !self.receivers.is_empty() {
            header.push_str("  }\n");
        }
        Ok(format!("{}({description})", self.method))
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Type {
    Named(String),
    Specialization { name: String, args: Vec<Type> },
    Size(u32),
}

impl Type {
    fn render(&self, argument: bool) -> Result<String, CppBindingError> {
        let (name, args) = match self {
            Self::Size(n) if argument => return Ok(n.to_string()),
            Self::Size(_) => return Err("expected a concrete C++ type".into()),
            Self::Named(name) => (name, None),
            Self::Specialization { name, args } => (name, Some(args)),
        };
        validate_cpp_identifier_path("template type", name)?;
        match args {
            Some(args) => {
                let list = args
                    .iter()
                    .map(|a| a.render(true))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(format!("{name}<{}>", list.join(", ")))
            }
            None => Ok(name.clone()),
        }
    }
}

const HEADER: &str = "#pragma once
#include <memory>
#include <stdexcept>
#include <string_view>
#include <type_traits>
#include <utility>

namespace terlan_templates {
template<class T> struct tag { using type = T; };
";

pub(super) fn expand(
    manifest: &mut NativeBindingManifest,
) -> Result<Option<String>, CppBindingError> {
    if manifest.template_families.is_empty() {
        return Ok(None);
    }
    let mut header = HEADER.to_owned();
    let mut dispatches = BTreeSet::new();
    let mut modules = BTreeMap::<String, NativeBindingModule>::new();
    for family in &manifest.template_families {
        let Family {
            dispatch,
            provider,
            module,
            functions,
            types,
            accessors,
            owned_base,
            arguments,
        } = family;
        if arguments.is_some() && (accessors.is_empty() || *arguments == Some(0)) {
            return Err(format!(
                "family `{dispatch}` requires accessors and a positive argument count"
            )
            .into());
        }
        validate_lower_identifier("template dispatch", dispatch)?;
        validate_identifier_path("template module", module)?;
        if !accessors.is_empty() && (!types.is_empty() || owned_base.is_some()) {
            return Err(
                format!("accessor family `{dispatch}` cannot declare types or owned_base").into(),
            );
        }
        if !dispatches.insert(dispatch)
            || (types.is_empty() && accessors.is_empty())
            || functions.is_empty()
        {
            return Err(format!("empty or duplicate template family `{dispatch}`").into());
        }
        if manifest.modules.iter().any(|m| m.module == *module) {
            return Err(format!("duplicate template module `{module}`").into());
        }
        let leaf = manifest
            .modules
            .iter()
            .find(|m| m.module == *provider)
            .ok_or_else(|| format!("unknown template provider `{provider}`"))?;
        let single = functions.keys().next().expect("validated nonempty family");
        // Select a single provider member directly unless its name would
        // collide with a generated wrapper or one of its parameters.
        let selected = manifest
            .template_families
            .iter()
            .filter(|other| other.module == *module)
            .all(|other| {
                other.functions.iter().all(|(function, prefix)| {
                    function == single
                        && other
                            .selectors()
                            .all(|key| format!("{prefix}{key}") != *single)
                })
            })
            && !leaf
                .functions
                .iter()
                .any(|f| f.name == *single && f.args.iter().any(|arg| arg.name == *single));
        let import = if selected {
            format!("{provider}.{single}")
        } else {
            provider.clone()
        };
        let target = modules
            .entry(module.clone())
            .or_insert_with(|| NativeBindingModule {
                module: module.clone(),
                documentation: format!("Concrete specializations of {provider}."),
                types: vec![],
                functions: vec![],
                function_families: vec![],
                module_imports: vec![import.clone()],
                type_imports: vec![],
            });
        if target.module_imports[0] != import {
            return Err(format!("inconsistent provider for `{module}`").into());
        }
        if accessors.is_empty() {
            header.push_str(&format!("template<class Visitor> decltype(auto) visit_{dispatch}(std::string_view key, Visitor&& visit) {{\n"));
        } else {
            let (params, args) = if arguments.is_some() {
                (", class... Args", ", Args&&... args")
            } else {
                ("", "")
            };
            header.push_str(&format!("template<class Result, class Object, class Visitor{params}>\nResult visit_{dispatch}(std::string_view key, Object& object, Visitor&& visit{args}) {{\n  static_assert(!std::is_reference_v<Result> && !std::is_pointer_v<Result>, \"accessor results must be values\");\n"));
            if let Some(count) = arguments {
                header.push_str(&format!("  static_assert(sizeof...(Args) == {count}, \"wrong accessor argument count\");\n"));
            }
        }
        for selector in family.selectors() {
            validate_lower_identifier("template selector", selector)?;
            let ty = if let Some(ty) = types.get(selector) {
                let ty = ty.render(false)?;
                header.push_str(&format!("  if (key == \"{selector}\") return std::forward<Visitor>(visit)(tag<{ty}>{{}});\n"));
                ty
            } else {
                accessors[selector].render(selector, *arguments, &mut header)?
            };
            for (function, prefix) in functions {
                let wrapper = selector_catalog::specialize(
                    leaf,
                    module,
                    function,
                    format!("{prefix}{selector}"),
                    selector,
                    format!("Call {function} with {ty}."),
                    !selected,
                )?;
                for ty in &leaf.types {
                    if wrapper.returns == ty.name || wrapper.args.iter().any(|a| a.ty == ty.name) {
                        let import = format!("{provider}.{}", ty.name);
                        if !target.type_imports.contains(&import) {
                            target.type_imports.push(import);
                        }
                    }
                }
                target.functions.push(wrapper);
            }
        }
        header.push_str("  throw std::invalid_argument(\"unknown template selector\");\n}\n");
        if let Some(base) = owned_base {
            let base = base.render(false)?;
            header.push_str(&format!("template<class... Args>
std::unique_ptr<{base}> make_{dispatch}(std::string_view key, Args&&... args) {{
  static_assert(std::has_virtual_destructor_v<{base}>, \"owned base requires a virtual destructor\");
  return visit_{dispatch}(key, [&](auto t) -> std::unique_ptr<{base}> {{
    return std::make_unique<typename decltype(t)::type>(std::forward<Args>(args)...);
  }});
}}
"));
        }
    }
    manifest.modules.extend(modules.into_values());
    header.push_str("}  // namespace terlan_templates\n");
    Ok(Some(header))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn type_arguments_are_structured_and_recursive() {
        let ty: Type = serde_json::from_value(json!({"name":"lib::Model","args":[
            {"name":"lib::Layer","args":[]}, "double", 3]}))
        .unwrap();
        assert_eq!(
            ty.render(false).unwrap(),
            "lib::Model<lib::Layer<>, double, 3>"
        );
        assert!(Type::Named("X>; inject(); //".into())
            .render(false)
            .is_err());
        assert!(Type::Size(3).render(false).is_err());
    }
}
