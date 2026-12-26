//! Preserve declared nominal identities while expanding checked patterns and projections.

use super::*;

impl CallableTemplates {
    /// A selective receive predicate is specialized before it sees a
    /// producer. Share the direct receive contract for explicit and
    /// inferred Message[T] payloads, including applied record fields.
    pub(in crate::compiler::native_ir::generic_specialization) fn prepare_message_binding(
        &self,
        result: Option<&CoreType>,
        bindings: &mut HashMap<String, CoreType>,
        module: &str,
    ) {
        use crate::compiler::native_ir::{dynamic_return, standard_abi};
        let Some(result) = result else {
            return;
        };
        // A fallible receive can expose Message[T] in a value-bearing
        // alternative. Do not follow callback or phantom arguments.
        if dynamic_return::carries_values(result) {
            let mut visit = |ty| self.prepare_message_binding(Some(ty), bindings, module);
            match result {
                CoreType::Apply { args, .. } | CoreType::Union(args) => args.iter().for_each(visit),
                CoreType::List(item) => visit(item),
                CoreType::Tuple(items) => {
                    for item in items {
                        match item {
                            CoreTupleTypeElem::Type(ty) | CoreTupleTypeElem::Field { ty, .. } => {
                                visit(ty)
                            }
                        }
                    }
                }
                CoreType::Map(fields) => fields.iter().for_each(|field| visit(&field.value)),
                _ => {}
            }
            return;
        }
        let CoreType::Apply { constructor, args } = result else {
            return;
        };
        let [CoreType::Named(parameter)] = args.as_slice() else {
            return;
        };
        if !standard_abi::message(constructor) {
            return;
        }
        let Some(payload) = bindings.get_mut(parameter) else {
            return;
        };
        if !payload.any_type(|ty| matches!(ty, CoreType::Term | CoreType::Dynamic)) {
            return;
        }
        dynamic_return::prepare_shared_payload(payload, |owner, args| {
            let name = (!owner.contains('.')).then(|| format!("{module}.{owner}"));
            if let Some(template) = self.nominal_types.get(name.as_deref().unwrap_or(owner)) {
                if let CoreType::Struct { fields, .. } = &template.body {
                    dynamic_return::prepare_record_storage(fields, &template.params, args);
                }
            }
        });
    }

    /// A record literal is constructed directly into the caller's checked
    /// layout. Only its direct open slots can box a narrower field here.
    /// Pre-existing records, phantom parameters and other owners cannot
    /// acquire that representation by unification.
    pub(in crate::compiler::native_ir::generic_specialization) fn contextual_record_storage(
        &self,
        expected: &CoreType,
        inferred: &CoreType,
        module: &str,
    ) -> Option<CoreType> {
        use crate::compiler::native_ir::dynamic_return;
        let CoreType::Apply { constructor, args } = expected else {
            return None;
        };
        let CoreType::Apply {
            constructor: owner,
            args: actual,
        } = inferred
        else {
            return None;
        };
        if constructor != owner
            || args.len() != actual.len()
            || !args
                .iter()
                .any(|arg| matches!(arg, CoreType::Term | CoreType::Dynamic))
        {
            return None;
        }
        let name = (!owner.contains('.')).then(|| format!("{module}.{owner}"));
        let decl = self.nominal_types.get(name.as_deref().unwrap_or(owner))?;
        let CoreType::Struct { fields, .. } = &decl.body else {
            return None;
        };
        if decl.params.len() != args.len() {
            return None;
        }
        for ((target, value), param) in args.iter().zip(actual).zip(&decl.params) {
            if target == value {
                continue;
            }
            if !matches!(target, CoreType::Term | CoreType::Dynamic)
                || !fields
                    .iter()
                    .any(|field| matches!(&field.ty, CoreType::Named(n) if n == param))
            {
                return None;
            }
        }
        let mut args = args.clone();
        dynamic_return::prepare_record_storage(fields, &decl.params, &mut args);
        Some(CoreType::Apply {
            constructor: owner.clone(),
            args,
        })
    }

    /// Reject unknown, partial and instantiated generic layouts even when
    /// they have the same field names as a concrete declaration.
    pub(in crate::compiler::native_ir::generic_specialization) fn is_declared_struct(
        &self,
        name: &str,
        fields: &[crate::terlan_typeck::CoreStructTypeField],
    ) -> bool {
        self.nominal_types.get(name).is_some_and(|template| {
            template.params.is_empty()
                && matches!(&template.body, CoreType::Struct { name: owner, fields: declared }
                    if owner == name && declared.as_ref() == fields)
        })
    }

    /// Expands transparent nominal applications for checked pattern binding.
    pub(in crate::compiler::native_ir::generic_specialization) fn pattern_type(
        &self,
        ty: &CoreType,
        module: &str,
    ) -> CoreType {
        self.pattern_type_inner(ty, module, &mut HashSet::new(), false)
    }

    /// Expose alias and constructor shapes without replacing applied records
    /// inside bound values. Layout fields cannot recover phantom arguments.
    pub(in crate::compiler::native_ir::generic_specialization) fn binding_type(
        &self,
        ty: &CoreType,
        module: &str,
    ) -> CoreType {
        self.pattern_type_inner(ty, module, &mut HashSet::new(), true)
    }

    /// Restores a generic struct constructor's nominal result after checked
    /// transparent-layout expansion. Native specialization needs the applied
    /// type arguments for later receiver and trait dispatch; the expanded
    /// fields remain available through `nominal_types` when layout is needed.
    pub(in crate::compiler::native_ir::generic_specialization) fn nominal_constructor_result(
        &self,
        constructor: &str,
        inferred: CoreType,
        module: &str,
    ) -> CoreType {
        if let CoreType::Apply { constructor, args } = inferred {
            return self.inferred_application(constructor, args, module);
        }
        let qualified = (!constructor.contains('.')).then(|| format!("{module}.{constructor}"));
        let identity = qualified.as_deref().unwrap_or(constructor);
        let Some(template) = self
            .nominal_types
            .get(identity)
            .or_else(|| self.nominal_types.get(constructor))
            .filter(|template| {
                !template.params.is_empty() && matches!(template.body, CoreType::Struct { .. })
            })
        else {
            return inferred;
        };
        let (
            CoreType::Struct {
                fields: declared, ..
            },
            CoreType::Struct { fields: actual, .. },
        ) = (&template.body, &inferred)
        else {
            return inferred;
        };
        if declared.len() != actual.len() {
            return inferred;
        }
        let mut values = HashMap::new();
        for field in declared.iter() {
            let Some(actual) = actual.iter().find(|candidate| candidate.name == field.name) else {
                return inferred;
            };
            if super::super::generic_unification::unify(
                &field.ty,
                &actual.ty,
                &template.params,
                &mut values,
            )
            .is_err()
            {
                return inferred;
            }
        }
        let Some(args) = template
            .params
            .iter()
            .map(|parameter| values.get(parameter).cloned())
            .collect::<Option<Vec<_>>>()
        else {
            return inferred;
        };
        // A field may bind a parameter to another expanded record. Preserve
        // its arguments before the managed ABI erases its field layout.
        self.inferred_application(identity.to_owned(), args, module)
    }

    /// Constructor calls and record literals write the same slots. Only
    /// the declaration can identify which parameters are actually stored.
    fn inferred_application(
        &self,
        constructor: String,
        args: Vec<CoreType>,
        module: &str,
    ) -> CoreType {
        use crate::compiler::native_ir::dynamic_return;
        let mut args = args
            .into_iter()
            .map(|arg| self.nominal_inferred_type(arg, module))
            .collect::<Vec<_>>();
        if args.iter().any(dynamic_return::is_scalar_storage) {
            let qualified = (!constructor.contains('.')).then(|| format!("{module}.{constructor}"));
            if let Some(decl) = self
                .nominal_types
                .get(qualified.as_deref().unwrap_or(&constructor))
            {
                if let CoreType::Struct { fields, .. } = &decl.body {
                    dynamic_return::prepare_stored_arguments(
                        fields.iter().map(|field| &field.ty),
                        &decl.params,
                        &mut args,
                    );
                }
            }
        }
        CoreType::Apply { constructor, args }
    }

    fn owner_template(
        &self,
        name: &str,
        arity: usize,
        module: &str,
    ) -> Option<&NominalTypeTemplate> {
        let local = (!name.contains('.')).then(|| format!("{module}.{name}"));
        let decl = self.nominal_types.get(local.as_deref().unwrap_or(name))?;
        (decl.module == module && !decl.transparent && decl.params.len() == arity).then_some(decl)
    }

    pub(in crate::compiler::native_ir::generic_specialization) fn has_open_owner(
        &self,
        target: &CoreType,
        module: &str,
    ) -> bool {
        matches!(target, CoreType::Apply { constructor, args }
            if target.any_type(|ty| matches!(ty, CoreType::Term | CoreType::Dynamic))
                && self.owner_template(constructor, args.len(), module).is_some())
    }

    /// Only the declaring module can destructure an opaque application.
    /// Expand a single layer so a nested variable keeps its nominal type.
    pub(in crate::compiler::native_ir::generic_specialization) fn pattern_layout(
        &self,
        ty: &CoreType,
        module: &str,
    ) -> Option<CoreType> {
        let (name, args) = match ty {
            CoreType::Named(name) => (name, &[][..]),
            CoreType::Apply { constructor, args } => (constructor, args.as_slice()),
            _ => return None,
        };
        let local = (!name.contains('.')).then(|| format!("{module}.{name}"));
        let decl = self.nominal_types.get(local.as_deref().unwrap_or(name))?;
        if decl.params.len() != args.len() || (!decl.transparent && decl.module != module) {
            return None;
        }
        let values = decl
            .params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        Some(substitute(&decl.body, &decl.params, &values))
    }

    /// Retain the checked owner when open arguments acquire storage.
    /// Phantom arguments still come from the declaration, never the payload.
    pub(in crate::compiler::native_ir::generic_specialization) fn open_application(
        &self,
        target: &CoreType,
        payload: &CoreType,
        module: &str,
    ) -> Option<CoreType> {
        let CoreType::Apply { constructor, args } = target else {
            return None;
        };
        let decl = self.owner_template(constructor, args.len(), module)?;
        let mut values = HashMap::new();
        super::super::unify(&decl.body, payload, &decl.params, &mut values).ok()?;
        let inferred = CoreType::Apply {
            constructor: constructor.clone(),
            args: decl
                .params
                .iter()
                .zip(args)
                .map(|(name, arg)| values.remove(name).unwrap_or_else(|| arg.clone()))
                .collect(),
        };
        crate::compiler::native_ir::dynamic_return::matches_open_storage(target, &inferred)
            .then_some(inferred)
    }

    /// Confirm a producer's declared type against a literal's layout.
    /// Never reconstruct an owner from storage. Two opaque types can
    /// share a representation without being interchangeable.
    pub(in crate::compiler::native_ir::generic_specialization) fn matches_opaque_storage(
        &self,
        source: &CoreType,
        layout: &CoreType,
        module: &str,
    ) -> bool {
        if source == layout {
            return true;
        }
        match (source, layout) {
            (CoreType::List(a), CoreType::List(b)) => self.matches_opaque_storage(a, b, module),
            (CoreType::Tuple(a), CoreType::Tuple(b)) if a.len() == b.len() => {
                a.iter().zip(b).all(|(left, right)| match (left, right) {
                    (CoreTupleTypeElem::Type(x), CoreTupleTypeElem::Type(y)) => {
                        self.matches_opaque_storage(x, y, module)
                    }
                    (
                        CoreTupleTypeElem::Field { name: x, ty: a },
                        CoreTupleTypeElem::Field { name: y, ty: b },
                    ) => x == y && self.matches_opaque_storage(a, b, module),
                    _ => false,
                })
            }
            (CoreType::Apply { constructor, args }, _) => {
                let identity = if constructor.contains('.') {
                    constructor.clone()
                } else {
                    format!("{module}.{constructor}")
                };
                let Some(decl) = self.nominal_types.get(&identity) else {
                    return false;
                };
                if decl.transparent || decl.params.len() != args.len() || args.is_empty() {
                    return false;
                }
                let values = decl
                    .params
                    .iter()
                    .cloned()
                    .zip(args.iter().cloned())
                    .collect();
                substitute(&decl.body, &decl.params, &values) == *layout
            }
            _ => false,
        }
    }

    /// Restores an expanded generic nominal value before callable unification.
    pub(in crate::compiler::native_ir::generic_specialization) fn nominal_inferred_type(
        &self,
        inferred: CoreType,
        module: &str,
    ) -> CoreType {
        match inferred {
            CoreType::Struct { ref name, .. } => {
                let constructor = name.clone();
                self.nominal_constructor_result(&constructor, inferred, module)
            }
            CoreType::Apply { constructor, args } => {
                self.inferred_application(constructor, args, module)
            }
            CoreType::List(element) => {
                CoreType::List(Box::new(self.nominal_inferred_type(*element, module)))
            }
            CoreType::Tuple(elements) => CoreType::Tuple(
                elements
                    .into_iter()
                    .map(|element| match element {
                        CoreTupleTypeElem::Type(ty) => {
                            CoreTupleTypeElem::Type(self.nominal_inferred_type(ty, module))
                        }
                        CoreTupleTypeElem::Field { name, ty } => CoreTupleTypeElem::Field {
                            name,
                            ty: self.nominal_inferred_type(ty, module),
                        },
                    })
                    .collect(),
            ),
            CoreType::Union(arms) => CoreType::Union(
                arms.into_iter()
                    .map(|arm| self.nominal_inferred_type(arm, module))
                    .collect(),
            ),
            other => other,
        }
    }

    fn transparent_pattern_template(
        &self,
        identity: &str,
        constructor: &str,
        arity: usize,
    ) -> Option<&NominalTypeTemplate> {
        self.nominal_types
            .get(identity)
            .or_else(|| self.nominal_types.get(constructor))
            .filter(|template| template.transparent && template.params.len() == arity)
    }

    /// A synthesized tagged constructor requires an outer tuple. Rule out
    /// other shapes before expanding any fields. Cache only this decision
    /// for the current catalog, never a recursively expanded payload.
    pub(in crate::compiler::native_ir::generic_specialization) fn may_form_tagged_tuple<'a>(
        &'a self,
        mut body: &'a CoreType,
        mut module: &'a str,
        known: &mut HashMap<String, bool>,
    ) -> bool {
        let mut path = Vec::new();
        let possible = loop {
            let CoreType::Named(name) = body else {
                // Applied aliases still need substitution in the full resolver.
                break matches!(body, CoreType::Tuple(_) | CoreType::Apply { .. });
            };
            let identity = if name.contains('.') {
                name.clone()
            } else {
                format!("{module}.{name}")
            };
            if let Some(&possible) = known.get(&identity) {
                break possible;
            }
            // A cycle of bare names cannot introduce a tuple.
            known.insert(identity.clone(), false);
            let Some(template) = self.transparent_pattern_template(&identity, name, 0) else {
                break false;
            };
            path.push(identity);
            body = &template.body;
            module = &template.module;
        };
        if possible {
            for identity in path {
                known.insert(identity, true);
            }
        }
        possible
    }

    fn pattern_type_inner(
        &self,
        ty: &CoreType,
        module: &str,
        active: &mut HashSet<String>,
        preserve_records: bool,
    ) -> CoreType {
        let nominal = match ty {
            // A resolved layout owns the nominal applications stored in its
            // fields. Expanding those again discards their type arguments
            // when a projected field is passed to another constructor.
            CoreType::Struct { .. } | CoreType::ValuedUnion { .. } => return ty.clone(),
            CoreType::Named(name) => Some((name.as_str(), &[][..])),
            CoreType::Apply { constructor, args } => Some((constructor.as_str(), args.as_slice())),
            _ => None,
        };
        if let Some((constructor, args)) = nominal {
            let qualified = (!constructor.contains('.')).then(|| format!("{module}.{constructor}"));
            let identity = qualified.as_deref().unwrap_or(constructor);
            if let Some(template) =
                self.transparent_pattern_template(identity, constructor, args.len())
            {
                if preserve_records
                    && !args.is_empty()
                    && matches!(template.body, CoreType::Struct { .. })
                {
                    return ty.clone();
                }
                if active.insert(identity.to_string()) {
                    let values = template
                        .params
                        .iter()
                        .cloned()
                        .zip(args.iter().map(|arg| {
                            self.pattern_type_inner(arg, module, active, preserve_records)
                        }))
                        .collect();
                    let body = substitute(&template.body, &template.params, &values);
                    let expanded =
                        self.pattern_type_inner(&body, &template.module, active, preserve_records);
                    active.remove(identity);
                    return expanded;
                }
            }
        }
        // A substituted type constructor must expand at the same nesting
        // depth as its application, including callback inputs and results.
        ty.map_children(|child| self.pattern_type_inner(child, module, active, preserve_records))
    }

    /// Projects one checked field through a nominal generic application.
    pub(in crate::compiler::native_ir) fn field_type(
        &self,
        ty: &CoreType,
        field: &str,
        module: &str,
    ) -> Option<CoreType> {
        self.field_type_inner(ty, field, module, &mut HashSet::new())
    }

    fn field_type_inner(
        &self,
        ty: &CoreType,
        field: &str,
        module: &str,
        active: &mut HashSet<String>,
    ) -> Option<CoreType> {
        if let Some(field_type) = structural_field_type(ty, field) {
            return Some(field_type.clone());
        }
        let (constructor, args) = match ty {
            CoreType::Named(name) => (name.as_str(), &[][..]),
            CoreType::Apply { constructor, args } => (constructor.as_str(), args.as_slice()),
            _ => return None,
        };
        let qualified = (!constructor.contains('.')).then(|| format!("{module}.{constructor}"));
        let identity = qualified.as_deref().unwrap_or(constructor);
        let declaration = self
            .nominal_types
            .get(identity)
            .or_else(|| self.nominal_types.get(constructor))?;
        if declaration.params.len() != args.len() || !active.insert(identity.to_string()) {
            return None;
        }
        // A forwarded generic result can still spell a stored slot as
        // Term or Dynamic. Use the same declaration as record construction
        // before passing a projected field to another specialization.
        let mut arguments = args.to_vec();
        if let CoreType::Struct { fields, .. } = &declaration.body {
            if args
                .iter()
                .any(|arg| matches!(arg, CoreType::Term | CoreType::Dynamic))
            {
                crate::compiler::native_ir::dynamic_return::prepare_record_storage(
                    fields,
                    &declaration.params,
                    &mut arguments,
                );
            }
        }
        let values = declaration.params.iter().cloned().zip(arguments).collect();
        let body = substitute(&declaration.body, &declaration.params, &values);
        let projected = self.field_type_inner(&body, field, module, active);
        active.remove(identity);
        projected
    }
}

pub(super) fn nominal_type_templates(cores: &[CoreModule]) -> HashMap<String, NominalTypeTemplate> {
    let mut templates = HashMap::new();
    for core in cores {
        for declaration in &core.types {
            let Some(body) = &declaration.core_body else {
                continue;
            };
            let template = NominalTypeTemplate {
                module: core.module.clone(),
                params: declaration.parameter_names(),
                body: body.clone(),
                transparent: !declaration.visibility.is_opaque(),
            };
            templates.insert(
                format!("{}.{}", core.module, declaration.name),
                template.clone(),
            );
            templates.insert(
                crate::terlan_hir::public_type_path(&core.module, &declaration.name),
                template,
            );
        }
    }
    templates
}

fn structural_field_type<'a>(ty: &'a CoreType, name: &str) -> Option<&'a CoreType> {
    match ty {
        CoreType::Tuple(elements) => elements.iter().find_map(|element| match element {
            crate::terlan_typeck::CoreTupleTypeElem::Field { name: field, ty } if field == name => {
                Some(ty)
            }
            _ => None,
        }),
        CoreType::Struct { fields, .. } => fields
            .iter()
            .find(|candidate| candidate.name == name)
            .map(|candidate| &candidate.ty),
        CoreType::Map(fields) => fields
            .iter()
            .find(|candidate| candidate.key == name)
            .map(|candidate| &candidate.value),
        _ => None,
    }
}
