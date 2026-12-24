//! Materialize Type only after specialization has established semantic identities.
//! A Type is a private pair of words, never a user Atom or a physical ABI tag.
use std::{collections::HashMap, sync::Arc};

use super::generic_specialization::replace_binding_type;
use super::{
    constructors::ApplicationLayouts, expression, structured_case, NativeConstructorLayouts,
    NativeFunctionCoreTypes, VariableTypes,
};
use crate::runtime::native_image::managed::SemanticTypeId;
use crate::terlan_typeck::{
    core_type_from_text, is_implicit_type_value_name, visit_core_expr_children_mut, CoreCaseClause,
    CoreEffectSet, CoreExpr, CoreIfClause, CoreIntrinsicCall, CoreIntrinsicId, CoreLetBinding,
    CoreModule, CorePattern, CorePrimitiveIntrinsic as P, CoreRecordExprField, CoreStructTypeField,
    CoreType, CoreTypeDecl, CoreVisibility,
};

const FIELDS: [&str; 2] = ["$high", "$low"];

/// A referenced declaration contributes its checked signature directly.
/// It does not need a closure factory or an executable provider body.
pub(super) fn referenced_signature(value: &CoreExpr) -> Option<&CoreType> {
    match value {
        CoreExpr::Cast {
            expr,
            target_type: ty @ CoreType::Arrow { .. },
        } if matches!(expr.as_ref(), CoreExpr::RemoteFunRef { .. }) => Some(ty),
        _ => None,
    }
}

pub(super) fn is_reflection(id: &CoreIntrinsicId) -> bool {
    matches!(id, CoreIntrinsicId::Primitive(P::TypeOf | P::IsType))
}

pub(super) fn requires_lowering(expr: &CoreExpr) -> bool {
    match expr {
        CoreExpr::Var(name) => is_implicit_type_value_name(name),
        CoreExpr::Intrinsic(call) => is_reflection(&call.id),
        _ => false,
    }
}

const LAYOUT: &str = "$type_value";

pub(super) fn install(layouts: &mut NativeConstructorLayouts) -> Result<(), String> {
    let declaration = CoreTypeDecl {
        name: LAYOUT.into(),
        params: vec![],
        visibility: CoreVisibility::Private,
        body: vec![],
        core_body: Some(CoreType::Struct {
            name: "Type".into(),
            fields: FIELDS
                .map(|key| CoreStructTypeField {
                    name: key.into(),
                    ty: CoreType::Int,
                    is_private: true,
                })
                .into(),
        }),
    };
    super::constructors::install_struct_layouts(&[("", &[declaration])], "", layouts)
}

fn token(ty: &CoreType) -> Result<CoreExpr, String> {
    if ty.contains_deferred() {
        return Err(
            "error[native_ir.type_identity]: cannot reflect an unresolved intrinsic result".into(),
        );
    }
    let canonical = expression::managed_semantic_contract(ty);
    let id = SemanticTypeId::from_canonical(&canonical)
        .map_err(|error| format!("error[native_ir.type_identity]: {error}"))?;
    Ok(CoreExpr::RecordConstruct {
        name: "Type".into(),
        fields: FIELDS
            .into_iter()
            .zip(id.bytes().chunks_exact(8))
            .map(|(key, bytes)| CoreRecordExprField {
                key: key.into(),
                required: true,
                value: CoreExpr::Int(i64::from_be_bytes(bytes.try_into().expect("identity word"))),
            })
            .collect(),
    })
}

fn var(name: &str) -> CoreExpr {
    CoreExpr::Var(name.into())
}
fn binding(name: &str, value: CoreExpr) -> CoreLetBinding {
    CoreLetBinding {
        pattern: CorePattern::Var(name.into()),
        value,
    }
}
fn binary(op: &str, a: CoreExpr, b: CoreExpr) -> CoreExpr {
    CoreExpr::BinaryOp {
        operator: op.into(),
        left: Box::new(a),
        right: Box::new(b),
    }
}

// These names cannot be written in source. Evaluate each operand exactly once,
// even for a statically known mismatch or a Dynamic query.
const VALUE: &str = "$reflected_value";
const ACTUAL: &str = "$actual_type";
const EXPECTED: &str = "$expected_type";

fn union_token(variants: &[CoreType]) -> Result<CoreExpr, String> {
    if variants
        .iter()
        .all(|v| matches!(v, CoreType::AtomLiteral(_) | CoreType::Atom))
    {
        return token(&CoreType::Atom);
    }
    let mut clauses = vec![];
    for ty in variants {
        let (pattern, body) = if let CoreType::AtomLiteral(tag) = ty {
            (CorePattern::Atom(tag.clone()), token(&CoreType::Atom)?)
        } else if let Some((tag, fields)) = structured_case::tagged_union_variant(ty) {
            let mut items = vec![CorePattern::Atom(tag.into())];
            items.resize(fields.len() + 1, CorePattern::Wildcard);
            (CorePattern::Tuple(items), token(ty)?)
        } else {
            return Err(format!(
                "error[native_ir.type_identity]: missing runtime discriminator for {}",
                ty.contract_text()
            ));
        };
        clauses.push(CoreCaseClause {
            pattern,
            body,
            binding_success: false,
            guard: None,
        });
    }
    Ok(CoreExpr::Case {
        scrutinee: Box::new(var(VALUE)),
        clauses,
    })
}

fn reflect(
    call: &mut CoreIntrinsicCall,
    ty: CoreType,
    named_function: bool,
) -> Result<CoreExpr, String> {
    let actual = if let Some(alternatives) = super::dynamic_return::scalar_tags(&ty) {
        let mut clauses = vec![];
        for (i, alternative) in alternatives.iter().enumerate() {
            let condition = if i + 1 == alternatives.len() {
                CoreExpr::Atom("true".into())
            } else {
                CoreExpr::Intrinsic(CoreIntrinsicCall {
                    id: CoreIntrinsicId::ErasedValueIs(alternative.clone()),
                    args: vec![var(VALUE)],
                    return_type: CoreType::Bool,
                    effects: CoreEffectSet {
                        effects: vec!["pure".into()],
                    },
                    span: call.span,
                })
            };
            clauses.push(CoreIfClause {
                condition,
                body: token(alternative)?,
            });
        }
        CoreExpr::If { clauses }
    } else {
        match ty {
            CoreType::Union(ref variants) => union_token(variants)?,
            CoreType::AtomLiteral(_) => token(&CoreType::Atom)?,
            CoreType::Deferred | CoreType::Dynamic | CoreType::Term => return Err(
                "error[native_ir.type_identity]: reflection requires a concrete operand or runtime tag"
                    .into(),
            ),
            _ => token(&ty)?,
        }
    };
    let mut args = std::mem::take(&mut call.args).into_iter();
    let mut value = args.next().expect("checked argument");
    let mut bindings = vec![];
    // A named function reference has no executable operand. Keep the signature
    // without synthesizing a closure solely to discard it.
    if !named_function {
        if matches!(
            value,
            CoreExpr::Tuple(_) | CoreExpr::List(_) | CoreExpr::Map(_)
        ) {
            value = CoreExpr::Cast {
                expr: Box::new(value),
                target_type: ty,
            };
        }
        bindings.push(binding(VALUE, value));
    }
    let body = if let Some(expected) = args.next() {
        bindings.push(binding(ACTUAL, actual));
        bindings.push(binding(EXPECTED, expected));
        let numeric = binary(
            "or",
            binary("==", var(ACTUAL), token(&CoreType::Int)?),
            binary("==", var(ACTUAL), token(&CoreType::Float)?),
        );
        binary(
            "or",
            binary("==", var(ACTUAL), var(EXPECTED)),
            binary(
                "or",
                binary("==", var(EXPECTED), token(&CoreType::Dynamic)?),
                binary(
                    "and",
                    binary("==", var(EXPECTED), token(&CoreType::Number)?),
                    numeric,
                ),
            ),
        )
    } else {
        actual
    };
    Ok(CoreExpr::Let {
        bindings,
        body: Box::new(body),
    })
}

struct Scope<'a> {
    generated_case: bool,
    results: &'a NativeFunctionCoreTypes,
    named: HashMap<String, Option<CoreType>>,
    remote: &'a HashMap<(String, usize), Option<CoreType>>,
    layouts: &'a NativeConstructorLayouts,
}

impl Scope<'_> {
    fn ty(&self, expr: &CoreExpr, vars: &VariableTypes) -> Option<CoreType> {
        structured_case::core_expr_type_with_constructors(expr, vars, self.results, self.layouts)
    }

    fn rewrite(&mut self, expr: &mut CoreExpr, vars: &VariableTypes) -> Result<(), String> {
        match expr {
            CoreExpr::Let { bindings, body } => {
                let mut scope = vars.clone();
                for b in bindings {
                    self.rewrite(&mut b.value, &scope)?;
                    let ty = self.ty(&b.value, &scope);
                    replace_binding_type(&b.pattern, ty.as_ref(), &mut scope);
                }
                return self.rewrite(body, &scope);
            }
            CoreExpr::Case { scrutinee, clauses } => {
                self.rewrite(scrutinee, vars)?;
                let ty = self.ty(scrutinee, vars);
                for clause in clauses {
                    let mut scope = vars.clone();
                    replace_binding_type(&clause.pattern, ty.as_ref(), &mut scope);
                    if let Some(guard) = &mut clause.guard {
                        self.rewrite(guard, &scope)?;
                    }
                    self.rewrite(&mut clause.body, &scope)?;
                }
                return Ok(());
            }
            CoreExpr::Lam {
                params,
                parameter_types,
                body,
            } => {
                let mut scope = vars.clone();
                for (i, pattern) in params.iter().enumerate() {
                    replace_binding_type(
                        pattern,
                        parameter_types.get(i).and_then(Option::as_ref),
                        &mut scope,
                    );
                }
                return self.rewrite(body, &scope);
            }
            CoreExpr::Var(name)
                if is_implicit_type_value_name(name) && !vars.contains_key(name) =>
            {
                let ty = core_type_from_text(name).ok_or_else(|| {
                    format!("error[native_ir.type_identity]: unknown type {name}")
                })?;
                *expr = token(&ty)?;
                return Ok(());
            }
            _ => {}
        }
        let mut result = Ok(());
        visit_core_expr_children_mut(expr, &mut |child| {
            if result.is_ok() {
                result = self.rewrite(child, vars);
            }
        });
        result?;
        if let CoreExpr::Intrinsic(call) = expr {
            let arity = match call.id {
                CoreIntrinsicId::Primitive(P::TypeOf) => 1,
                CoreIntrinsicId::Primitive(P::IsType) => 2,
                _ => return Ok(()),
            };
            if call.args.len() != arity {
                return Err("error[native_ir.type_identity]: wrong intrinsic arity".into());
            }
            let name = match &call.args[0] {
                CoreExpr::Var(name) if !vars.contains_key(name) => {
                    self.named.get(name).and_then(Option::as_ref)
                }
                CoreExpr::RemoteFunRef {
                    module,
                    function,
                    arity,
                } => self
                    .remote
                    .get(&(format!("{module}.{function}"), *arity))
                    .and_then(Option::as_ref),
                other => referenced_signature(other),
            };
            let ty = name
                .cloned()
                .or_else(|| self.ty(&call.args[0], vars))
                .ok_or_else(|| {
                    format!(
                        "error[native_ir.type_identity]: no checked type for {}",
                        call.args[0].contract_text()
                    )
                })?;
            self.generated_case |= matches!(ty, CoreType::Union(_));
            *expr = reflect(call, ty, name.is_some())?;
        }
        Ok(())
    }
}

pub(in crate::compiler::native_ir) fn lower(
    cores: &mut [CoreModule],
    layouts: &ApplicationLayouts,
) -> Result<(), String> {
    let key = (LAYOUT.to_string(), FIELDS.len());
    if !layouts
        .values()
        .any(|table| table.local().contains_key(&key))
    {
        return Ok(());
    }
    let mut results = NativeFunctionCoreTypes::new();
    let mut remote = HashMap::new();
    for core in cores.iter() {
        for f in &core.functions {
            let key = (format!("{}.{}", core.module, f.name), f.arity);
            let arrow = super::generic_specialization::concrete_callable_signature(f);
            remote
                .entry(key)
                .and_modify(|prior| {
                    if *prior != arrow {
                        *prior = None
                    }
                })
                .or_insert(arrow);
            if let Some(ty) = &f.core_return_type {
                results.insert(
                    (format!("{}.{}", core.module, f.name), f.arity),
                    Arc::new(ty.clone()),
                );
            }
        }
    }
    for core in cores {
        if !layouts[&core.module].local().contains_key(&key) {
            continue;
        }
        let mut named = HashMap::new();
        for f in &core.functions {
            let arrow = super::generic_specialization::concrete_callable_signature(f);
            named
                .entry(f.name.clone())
                .and_modify(|previous| *previous = None)
                .or_insert(arrow);
            if let Some(ty) = results
                .get(&(format!("{}.{}", core.module, f.name), f.arity))
                .cloned()
            {
                results.insert((f.name.clone(), f.arity), ty);
            }
        }
        let mut pass = Scope {
            generated_case: false,
            named,
            remote: &remote,
            results: &results,
            layouts: &layouts[&core.module],
        };
        for f in &mut core.functions {
            for clause in &mut f.clauses {
                let mut vars = VariableTypes::new();
                for (i, param) in f.params.iter().enumerate() {
                    if let Some(ty) = &param.core_ty {
                        vars.insert(param.name.clone(), ty.clone());
                        if let Some(Some(pattern)) = clause.core_patterns.get(i) {
                            replace_binding_type(pattern, Some(ty), &mut vars);
                        }
                    }
                }
                for expr in clause
                    .guard
                    .iter_mut()
                    .filter_map(|g| g.core_expr.as_mut())
                    .chain(clause.body.core_expr.as_mut())
                {
                    pass.generated_case = false;
                    pass.rewrite(expr, &vars)
                        .map_err(|e| format!("{e} in {}.{}/{}", core.module, f.name, f.arity))?;
                    if pass.generated_case {
                        super::case_lowering::lower_generated_cases(expr)?;
                    }
                }
            }
        }
        for f in &core.functions {
            results.remove(&(f.name.clone(), f.arity));
        }
    }
    Ok(())
}
