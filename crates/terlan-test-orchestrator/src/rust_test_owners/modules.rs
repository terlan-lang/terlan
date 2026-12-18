use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use syn::ext::IdentExt;
use syn::{Expr, Item, Lit, Meta};

/// A test file can share its namespace with a stub from another profile.
/// Keep the module's feature requirement until the compiled inventory is checked.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Owner {
    pub prefix: String,
    pub requires_libpq: bool,
}

fn requires_libpq(predicate: &Meta) -> bool {
    match predicate {
        Meta::NameValue(value) if value.path.is_ident("feature") => {
            matches!(&value.value, Expr::Lit(literal) if matches!(&literal.lit,
                Lit::Str(feature) if feature.value() == "postgres-libpq"))
        }
        Meta::List(list) if list.path.is_ident("all") || list.path.is_ident("any") => {
            let Ok(items) = list.parse_args_with(
                syn::punctuated::Punctuated::<Meta, syn::Token![,]>::parse_terminated,
            ) else {
                return false;
            };
            if list.path.is_ident("all") {
                items.iter().any(requires_libpq)
            } else {
                !items.is_empty() && items.iter().all(requires_libpq)
            }
        }
        _ => false,
    }
}

pub(super) fn visit(
    path: &Path,
    owner: &Owner,
    stack: &mut Vec<PathBuf>,
    owners: &mut BTreeMap<PathBuf, BTreeSet<Owner>>,
) -> Result<(), String> {
    visit_file(path, owner, stack, owners, false)
}

fn visit_file(
    path: &Path,
    owner: &Owner,
    stack: &mut Vec<PathBuf>,
    owners: &mut BTreeMap<PathBuf, BTreeSet<Owner>>,
    explicit_path: bool,
) -> Result<(), String> {
    let path = path
        .canonicalize()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if stack.contains(&path) || stack.len() >= 128 {
        return Err(format!(
            "cyclic or excessive Rust module nesting at {}",
            path.display()
        ));
    }
    owners
        .entry(path.clone())
        .or_default()
        .insert(owner.clone());
    let source = fs::read_to_string(&path).map_err(|error| error.to_string())?;
    let file = syn::parse_file(&source).map_err(|error| format!("{}: {error}", path.display()))?;
    let parent = path.parent().ok_or("Rust module has no parent")?;
    // A module loaded via #[path] resolves its own child modules beside
    // the selected file, even when that file is not named mod.rs.
    let directory = if explicit_path
        || matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some("lib.rs" | "main.rs" | "mod.rs")
        ) {
        parent.to_owned()
    } else {
        path.with_extension("")
    };
    stack.push(path.clone());
    let result = items(&file.items, owner, &directory, parent, stack, owners);
    stack.pop();
    result
}

fn items(
    declarations: &[Item],
    owner: &Owner,
    directory: &Path,
    attribute_directory: &Path,
    stack: &mut Vec<PathBuf>,
    owners: &mut BTreeMap<PathBuf, BTreeSet<Owner>>,
) -> Result<(), String> {
    for item in declarations {
        match item {
            Item::Mod(module) => {
                let name = module.ident.unraw().to_string();
                let nested = Owner {
                    prefix: format!("{}{name}::", owner.prefix),
                    requires_libpq: owner.requires_libpq
                        || module.attrs.iter().any(|attr| {
                            attr.path().is_ident("cfg")
                                && attr
                                    .parse_args::<Meta>()
                                    .is_ok_and(|predicate| requires_libpq(&predicate))
                        }),
                };
                if let Some((_, declarations)) = &module.content {
                    let child = directory.join(&name);
                    items(declarations, &nested, &child, &child, stack, owners)?;
                    continue;
                }
                let explicit = module
                    .attrs
                    .iter()
                    .find_map(|attribute| match &attribute.meta {
                        Meta::NameValue(value) if value.path.is_ident("path") => match &value.value
                        {
                            Expr::Lit(value) => match &value.lit {
                                Lit::Str(value) => Some(attribute_directory.join(value.value())),
                                _ => None,
                            },
                            _ => None,
                        },
                        _ => None,
                    });
                let explicit_path = explicit.is_some();
                let path = explicit.unwrap_or_else(|| {
                    let flat = directory.join(format!("{name}.rs"));
                    if flat.exists() {
                        flat
                    } else {
                        directory.join(name).join("mod.rs")
                    }
                });
                // Inactive platform/generated modules need not exist. A changed
                // file still fails closed if no compiled owner can be resolved.
                if path.exists() {
                    visit_file(&path, &nested, stack, owners, explicit_path)?;
                }
            }
            Item::Macro(item) if item.mac.path.is_ident("include") => {
                if let Ok(path) = syn::parse2::<syn::LitStr>(item.mac.tokens.clone()) {
                    visit(
                        &attribute_directory.join(path.value()),
                        owner,
                        stack,
                        owners,
                    )?;
                }
            }
            Item::Macro(item) => {
                // Item-preserving wrappers such as vm_capability_component!
                // retain module declarations inside their token payload.
                if let Ok(file) = syn::parse2::<syn::File>(item.mac.tokens.clone()) {
                    items(
                        &file.items,
                        owner,
                        directory,
                        attribute_directory,
                        stack,
                        owners,
                    )?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}
