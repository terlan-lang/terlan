//! Resolves declaration shapes used by TypeScript value queries.

use super::*;
use crate::commands::bind::ts_parser_adapter::{members, types};
use crate::commands::bind::ts_type_mapping::TsRecordField;

pub(super) fn function_signature(
    declaration: Option<&Declaration<'_>>,
) -> Option<(String, Option<TsMethodDeclaration>)> {
    let Declaration::FunctionDeclaration(function) = declaration? else {
        return None;
    };
    let name = function.id.as_ref()?.name.to_string();
    let signature = (|| {
        if function.this_param.is_some() || function.body.is_some() {
            return None;
        }
        let parameters = function.type_parameters.as_deref();
        Some(TsMethodDeclaration {
            name: name.clone(),
            call_kind: TsCallKind::Method,
            explicit_this: false,
            const_type_params: parse_const_type_parameter_names(parameters),
            fixed_key: None,
            fixed_key_prefix: Vec::new(),
            partial: false,
            doc: None,
            optional: false,
            type_params: parse_type_parameter_names(parameters),
            type_defaults: parse_type_parameter_defaults(parameters),
            type_constraints: members::callable_type_constraints(parameters).ok()?,
            params: members::callable_parameters(&function.params).ok()?,
            return_type: types::parse_optional_type_annotation(function.return_type.as_deref())
                .ok()?,
        })
    })();
    Some((name, signature))
}

/// Collects the finite string key domain of an explicitly typed object constant.
pub(super) fn constant_object_keys(ty: &TSType<'_>) -> Option<TsTypeRef> {
    let literal = match ty {
        TSType::TSTypeLiteral(literal) => literal,
        TSType::TSParenthesizedType(ty) => return constant_object_keys(&ty.type_annotation),
        _ => return None,
    };
    let mut keys = Vec::new();
    for member in &literal.members {
        let key = match member {
            TSSignature::TSPropertySignature(property) => &property.key,
            TSSignature::TSMethodSignature(method) => &method.key,
            TSSignature::TSCallSignatureDeclaration(_)
            | TSSignature::TSConstructSignatureDeclaration(_) => continue,
            TSSignature::TSIndexSignature(_) => return None,
        };
        if matches!(key, PropertyKey::StringLiteral(value) if value.lone_surrogates) {
            return None;
        }
        keys.push(TsTypeRef::StringLiteral(
            types::property_key_name(key).ok()?,
        ));
    }
    Some(combine_union_types(keys))
}

pub(super) fn is_readonly_object(ty: &TSType<'_>) -> bool {
    match ty {
        TSType::TSTypeLiteral(literal) => {
            !literal.members.is_empty()
                && literal.members.iter().all(|member| {
                    matches!(member, TSSignature::TSPropertySignature(property)
                    if property.readonly && !property.computed)
                })
        }
        TSType::TSParenthesizedType(ty) => is_readonly_object(&ty.type_annotation),
        _ => false,
    }
}

impl Graph {
    pub(super) fn exported_operations<'a>(
        &'a self,
        path: &'a Path,
    ) -> impl Iterator<Item = (Reference, PathBuf, Vec<TsMethodDeclaration>)> + 'a {
        self.value_names(path, &mut BTreeSet::new())
            .into_iter()
            .filter_map(move |name| {
                let reference = self.value_reference(path, &name, true, &mut BTreeSet::new())?;
                let source = self.value_type_reference(reference.clone())?;
                let file = &self.files[&source.file];
                let alias_doc = join_jsdoc(
                    self.files[path].export_docs.get(&name).cloned(),
                    (reference != source)
                        .then(|| {
                            self.files[&reference.file]
                                .declared_value_docs
                                .get(&reference.name)
                                .cloned()
                        })
                        .flatten(),
                );
                let operations =
                    if let Some(signatures) = file.function_signatures.get(&source.name) {
                        signatures
                            .iter()
                            .cloned()
                            .map(|signature| {
                                let mut signature = signature?;
                                signature.name.clone_from(&name);
                                signature.call_kind = TsCallKind::ModuleFunction;
                                signature.doc = join_jsdoc(alias_doc.clone(), signature.doc);
                                Some(signature)
                            })
                            .collect::<Option<Vec<_>>>()?
                    } else {
                        vec![TsMethodDeclaration {
                            name,
                            call_kind: TsCallKind::ModuleValue,
                            explicit_this: false,
                            const_type_params: Vec::new(),
                            fixed_key: None,
                            fixed_key_prefix: Vec::new(),
                            partial: false,
                            doc: join_jsdoc(
                                alias_doc,
                                file.declared_value_docs.get(&source.name).cloned(),
                            ),
                            optional: false,
                            type_params: Vec::new(),
                            type_defaults: Vec::new(),
                            type_constraints: Vec::new(),
                            params: Vec::new(),
                            return_type: file.declared_values.get(&source.name)?.clone(),
                        }]
                    };
                Some((reference, source.file, operations))
            })
    }

    pub(super) fn value_type_reference(&self, mut reference: Reference) -> Option<Reference> {
        let mut seen = BTreeSet::new();
        loop {
            let Some(TsTypeRef::ValueQuery(target)) = self.files[&reference.file]
                .declared_values
                .get(&reference.name)
            else {
                return Some(reference);
            };
            if !seen.insert(reference.clone()) {
                return None;
            }
            reference =
                self.value_reference(&reference.file, target, false, &mut BTreeSet::new())?;
        }
    }

    fn value_names(&self, path: &Path, seen: &mut BTreeSet<PathBuf>) -> BTreeSet<String> {
        if !seen.insert(path.into()) {
            return BTreeSet::new();
        }
        let file = &self.files[path];
        let mut names = file.value_exports.keys().cloned().collect::<BTreeSet<_>>();
        for star in &file.value_stars {
            names.extend(
                self.value_names(star, seen)
                    .into_iter()
                    .filter(|name| name != "default"),
            );
        }
        names
    }

    pub(super) fn queried_function(
        &self,
        path: &Path,
        name: &str,
    ) -> Option<(PathBuf, Vec<TsMethodDeclaration>)> {
        let reference = self.value_type_reference(self.value_reference(
            path,
            name,
            false,
            &mut BTreeSet::new(),
        )?)?;
        let signatures = self.files[&reference.file]
            .function_signatures
            .get(&reference.name)?;
        Some((
            reference.file,
            signatures.iter().cloned().collect::<Option<_>>()?,
        ))
    }

    pub(super) fn queried_constant_keys(&self, path: &Path, name: &str) -> Option<TsTypeRef> {
        let reference = self.value_reference(path, name, false, &mut BTreeSet::new())?;
        self.files[&reference.file]
            .constant_object_keys
            .get(&reference.name)
            .cloned()
    }

    pub(super) fn queried_readonly_object(
        &self,
        path: &Path,
        name: &str,
    ) -> Option<(&Path, &str, &[TsRecordField])> {
        let reference = self.value_reference(path, name, false, &mut BTreeSet::new())?;
        let (path, file) = self.files.get_key_value(&reference.file)?;
        let (name, record) = file
            .readonly_object_constants
            .get_key_value(&reference.name)?;
        Some((path.as_path(), name, record.record_fields()?))
    }

    pub(super) fn value_reference(
        &self,
        path: &Path,
        name: &str,
        exported: bool,
        seen: &mut BTreeSet<(PathBuf, String, bool)>,
    ) -> Option<Reference> {
        if !seen.insert((path.into(), name.into(), exported)) {
            return None;
        }
        let file = self.files.get(path)?;
        let (head, tail) = name.split_once('.').unwrap_or((name, ""));
        if !exported {
            if file.function_signatures.contains_key(name)
                || file.class_values.contains_key(name)
                || file.constant_object_keys.contains_key(name)
                || file.string_constants.contains_key(name)
                || file.declared_values.contains_key(name)
            {
                return Some(Reference {
                    file: path.into(),
                    name: name.into(),
                });
            }
            let reference = file.imports.get(head)?.as_ref()?;
            let name = if reference.name == "*" {
                tail
            } else if tail.is_empty() {
                &reference.name
            } else {
                return None;
            };
            return self.value_reference(&reference.file, name, true, seen);
        }
        if let Some(reference) = file.value_exports.get(head) {
            let name = if reference.name == "*" {
                tail
            } else if tail.is_empty() {
                &reference.name
            } else {
                return None;
            };
            return self.value_reference(&reference.file, name, reference.file != path, seen);
        }
        if head == "default" {
            return None;
        }
        let candidates = file
            .value_stars
            .iter()
            .filter_map(|file| self.value_reference(file, name, true, &mut seen.clone()))
            .collect::<BTreeSet<_>>();
        (candidates.len() == 1).then(|| candidates.into_iter().next().unwrap())
    }
}
