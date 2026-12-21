//! Preserve nominal evidence until valued arms are replaced by their scalars.
use super::*;
use crate::terlan_typeck::{
    core_expr_lowering::{constant_index, core_expr_from_syntax},
    type_system::{
        array_literal_type, parser::parse_type_expr, projected_call_result, sequence_element,
        LocalOpaqueAliases,
    },
    MapFieldType, Type,
};

type Scope = HashMap<String, Type>;

#[derive(Default)]
struct Declarations<'a> {
    unions: HashSet<String>,
    imports: HashMap<String, String>,
    opaque: LocalOpaqueAliases<'a>,
    fields: HashMap<String, Scope>,
    constructor_results: HashMap<String, Vec<ConstructorResult>>,
    functions: HashMap<(String, usize), (Vec<Type>, Type)>,
}

struct ConstructorResult {
    required: usize,
    maximum: Option<usize>,
    result: Type,
}

pub(super) fn validate_nominal_valued_union_uses(
    module: &SyntaxModuleOutput,
) -> Vec<ValueLifecycleDiagnostic> {
    let mut declarations = Declarations::default();
    let mut names = HashSet::new();
    let mut has_opaque = false;
    for declaration in &module.declarations {
        match &declaration.payload {
            SyntaxDeclarationPayload::Type {
                name,
                representation,
                is_opaque,
                ..
            } => {
                names.insert(name.clone());
                has_opaque |= *is_opaque;
                if representation.is_some() {
                    declarations.unions.insert(name.clone());
                }
            }
            SyntaxDeclarationPayload::Struct { name, .. } => {
                names.insert(name.clone());
            }
            _ => {}
        }
    }
    if declarations.unions.is_empty() {
        return Vec::new();
    }
    if has_opaque {
        declarations.opaque = LocalOpaqueAliases::new(module);
    }
    // A placeholder here records a missing component of a partial shape.
    // It cannot establish a nominal identity, even through generic calls.
    // The full checker owns malformed and unresolved signature diagnostics.
    let parse = |text: &str| {
        parse_type_expr(text, &names, &mut HashMap::new(), &mut 0).unwrap_or(Type::Placeholder)
    };
    declarations.imports = crate::terlan_hir::collect_syntax_callable_type_refs(module);
    let mut constants = Scope::new();
    for declaration in &module.declarations {
        match &declaration.payload {
            SyntaxDeclarationPayload::Constant {
                name, annotation, ..
            } => {
                constants.insert(name.clone(), parse(&annotation.text));
            }
            SyntaxDeclarationPayload::Struct { name, fields, .. } => {
                declarations.fields.insert(
                    name.clone(),
                    fields
                        .iter()
                        .map(|f| (f.name.clone(), parse(&f.annotation.text)))
                        .collect(),
                );
            }
            SyntaxDeclarationPayload::Constructor { name, clauses, .. } => {
                let results = declarations
                    .constructor_results
                    .entry(name.clone())
                    .or_default();
                for clause in clauses {
                    let variadic = clause.params.iter().any(|param| param.is_varargs);
                    results.push(ConstructorResult {
                        required: clause
                            .params
                            .iter()
                            .filter(|p| !p.is_varargs && !p.has_default)
                            .count(),
                        maximum: (!variadic).then_some(clause.params.len()),
                        result: parse(&clause.return_type.text),
                    });
                }
            }
            SyntaxDeclarationPayload::Function {
                name,
                params,
                return_type,
                ..
            } => {
                // One signature has one type-variable namespace. Parsing each
                // parameter separately would alias unrelated generic arguments.
                let mut vars = HashMap::new();
                let mut next = 0;
                let mut part = |text: &str| {
                    parse_type_expr(text, &names, &mut vars, &mut next).unwrap_or(Type::Placeholder)
                };
                let params: Vec<_> = params.iter().map(|p| part(&p.annotation.text)).collect();
                let result = part(&return_type.text);
                declarations
                    .functions
                    .insert((name.clone(), params.len()), (params, result));
            }
            _ => {}
        }
    }

    let mut diagnostics = Vec::new();
    for declaration in &module.declarations {
        match &declaration.payload {
            SyntaxDeclarationPayload::Constructor { clauses, .. } => {
                for clause in clauses {
                    let mut scope = constants.clone();
                    scope.extend(
                        clause
                            .params
                            .iter()
                            .map(|p| (p.name.clone(), parse(&p.annotation.text))),
                    );
                    let result = parse(&clause.return_type.text);
                    declarations.visit(&clause.body, Some(&result), &scope, &mut diagnostics);
                }
            }
            SyntaxDeclarationPayload::Function {
                params,
                return_type,
                clauses,
                ..
            } => {
                let mut scope = constants.clone();
                scope.extend(
                    params
                        .iter()
                        .map(|p| (p.name.clone(), parse(&p.annotation.text))),
                );
                let result = parse(&return_type.text);
                for clause in clauses {
                    if let Some(guard) = &clause.guard {
                        declarations.visit(guard, None, &scope, &mut diagnostics);
                    }
                    declarations.visit(&clause.body, Some(&result), &scope, &mut diagnostics);
                }
            }
            SyntaxDeclarationPayload::Struct { fields, .. } => {
                for field in fields {
                    if let Some(default) = &field.default {
                        declarations.visit(
                            default,
                            Some(&parse(&field.annotation.text)),
                            &constants,
                            &mut diagnostics,
                        );
                    }
                }
            }
            _ => {}
        }
    }
    diagnostics
}

fn named(name: &str, args: Vec<Type>) -> Type {
    Type::Named {
        module: None,
        name: name.to_owned(),
        args,
    }
}

// Never denotes an absent payload. Conflicting or missing owners cannot
// acquire evidence from a sibling, including in an Option or Result.
fn join_branches(left: Type, right: Type) -> Type {
    if left == right || right == Type::Never {
        return left;
    }
    if left == Type::Never {
        return right;
    }
    match (left, right) {
        (
            Type::Named {
                module: None,
                name,
                args,
            },
            Type::Named {
                module: None,
                name: other,
                args: more,
            },
        ) if name == other
            && matches!(name.as_str(), "Option" | "Result")
            && args.len() == more.len() =>
        {
            named(
                &name,
                args.into_iter()
                    .zip(more)
                    .map(|(a, b)| join_branches(a, b))
                    .collect(),
            )
        }
        _ => Type::Placeholder,
    }
}

// Use the same imported identity for construction, expected argument
// types and pattern projection. Only a genuinely absent payload is Never.
#[derive(Clone, Copy)]
enum PayloadArm {
    Present,
    Absent,
    Success,
    Failure,
}

impl PayloadArm {
    fn payload(self, ty: Option<&Type>) -> Option<&Type> {
        let Type::Named { name, args, .. } = ty? else {
            return None;
        };
        match (name.as_str(), self, args.as_slice()) {
            ("Option", Self::Present, [value])
            | ("Result", Self::Success, [value, _])
            | ("Result", Self::Failure, [_, value]) => Some(value),
            _ => None,
        }
    }

    fn result(self, value: Option<Type>) -> Type {
        match (self, value) {
            (Self::Present, Some(value)) => named("Option", vec![value]),
            (Self::Absent, None) => named("Option", vec![Type::Never]),
            (Self::Success, Some(value)) => named("Result", vec![value, Type::Never]),
            (Self::Failure, Some(value)) => named("Result", vec![Type::Never, value]),
            _ => Type::Placeholder,
        }
    }
}

// Bind only what is proven by the scrutinee. An unknown or shadowed name
// must never inherit evidence from an outer binding.
impl Declarations<'_> {
    fn payload_arm(&self, name: &str) -> Option<PayloadArm> {
        let (module, member) = if let Some(target) = self.imports.get(name) {
            target.rsplit_once('.')?
        } else {
            let (prefix, member) = name.rsplit_once('.')?;
            // The HIR map stores module aliases with a trailing dot.
            let module = self
                .imports
                .get(&name[..=prefix.len()])
                .map_or(prefix, String::as_str);
            (module, member)
        };
        match (module, member) {
            ("std.core.Option", "Some") => Some(PayloadArm::Present),
            ("std.core.Option", "None") => Some(PayloadArm::Absent),
            ("std.core.Result", "Ok") => Some(PayloadArm::Success),
            ("std.core.Result", "Err") => Some(PayloadArm::Failure),
            _ => None,
        }
    }

    fn bind(&self, pattern: &SyntaxPatternOutput, ty: Option<&Type>, scope: &mut Scope) {
        if matches!(
            pattern.kind,
            SyntaxPatternKind::Var | SyntaxPatternKind::Alias
        ) {
            if let Some(name) = &pattern.text {
                scope.remove(name);
                if let Some(ty) = ty {
                    scope.insert(name.clone(), ty.clone());
                }
            }
        }
        for (i, child) in pattern.children.iter().enumerate() {
            let projected = match (&pattern.kind, ty) {
                (SyntaxPatternKind::Alias, _) => ty,
                (SyntaxPatternKind::Tuple, Some(Type::Tuple(items))) => items.get(i),
                (SyntaxPatternKind::ListCons, _) if i == 1 => ty,
                (SyntaxPatternKind::List | SyntaxPatternKind::ListCons, Some(collection)) => {
                    sequence_element(collection)
                }
                (SyntaxPatternKind::Constructor, _) if i == 0 => pattern
                    .text
                    .as_deref()
                    .and_then(|name| self.payload_arm(name))
                    .and_then(|arm| arm.payload(ty)),
                _ => None,
            };
            self.bind(child, projected, scope);
        }
        for field in &pattern.fields {
            self.bind(
                &field.value,
                ty.and_then(|owner| self.field(owner, &field.key)),
                scope,
            );
        }
    }

    // Overload selection happens later. Retain only payloads shared by
    // every applicable clause, including defaulted and variadic calls.
    fn constructor_result(&self, name: &str, arity: usize) -> Option<Type> {
        if arity == 1 && !self.constructor_results.contains_key(name) {
            return self.opaque.representation(&named(name, vec![]));
        }
        self.constructor_results
            .get(name)?
            .iter()
            .filter(|clause| {
                clause.required <= arity && clause.maximum.is_none_or(|max| arity <= max)
            })
            .map(|clause| clause.result.clone())
            .reduce(join_branches)
    }

    fn local_union<'a>(&self, ty: Option<&'a Type>) -> Option<&'a str> {
        match ty {
            Some(Type::Named {
                module: None,
                name,
                args,
            }) if args.is_empty() && self.unions.contains(name) => Some(name),
            _ => None,
        }
    }

    fn field<'b>(&'b self, owner: &'b Type, name: &str) -> Option<&'b Type> {
        if let Type::Map(fields) = owner {
            return fields
                .iter()
                .find(|f| f.key == name)
                .map(|field| &field.value);
        }
        let Type::Named {
            module: None,
            name: record,
            ..
        } = owner
        else {
            return None;
        };
        self.fields.get(record)?.get(name)
    }

    // A second pass sees an already folded scalar. Recover the same owner
    // that the expression checker reads, without dropping its module prefix.
    fn literal_type(&self, expr: &SyntaxExprOutput, scope: &Scope) -> Option<Type> {
        if let Some(owner) = folded_union_owner(expr) {
            return self.unions.get(owner).map(|name| named(name, vec![]));
        }
        if !matches!(expr.kind, SyntaxExprKind::Var | SyntaxExprKind::FieldAccess) {
            return None;
        }
        let qualified = qualified_expr_name(expr)?;
        if !scope.contains_key(&qualified) {
            if let Some(arm @ PayloadArm::Absent) = self.payload_arm(&qualified) {
                return Some(arm.result(None));
            }
        }
        let (owner, _) = qualified.rsplit_once('.')?;
        self.unions.get(owner).map(|name| named(name, vec![]))
    }

    fn require_union(
        &self,
        expected: Option<&Type>,
        actual: &Type,
        span: EbnfSourceSpan,
        errors: &mut Vec<ValueLifecycleDiagnostic>,
    ) {
        let Some(union) = self.local_union(expected) else {
            return;
        };
        if self.local_union(Some(actual)) != Some(union) {
            errors.push(diagnostic(
                "IMPLICIT_VALUED_UNION_CONVERSION",
                format!(
                    "representation values do not implicitly convert to valued union `{union}`; use a `{union}.ARM` constant or checked parsing"
                ),
                span,
            ));
        }
    }

    // Return evidence from the expression itself, never from the expected
    // type. Calls, captures and projections must work in the same lexical scope.
    fn visit(
        &self,
        expr: &SyntaxExprOutput,
        expected: Option<&Type>,
        scope: &Scope,
        errors: &mut Vec<ValueLifecycleDiagnostic>,
    ) -> Type {
        let mut inferred = Type::Placeholder;
        let mut branch_result = false;
        let mut branch_input = Type::Placeholder;
        let mut signature = None;
        let mut constructor = None;
        let mut arm = None;
        let mut args = expr.children.as_slice();
        match expr.kind {
            SyntaxExprKind::Var => {
                if let Some(ty) = expr.text.as_ref().and_then(|name| scope.get(name)) {
                    inferred = ty.clone();
                }
            }
            SyntaxExprKind::Let if args.len() == expr.patterns.len() + 1 => {
                let mut local = scope.clone();
                for (index, pattern) in expr.patterns.iter().enumerate() {
                    let value = self.visit(&args[index], None, &local, errors);
                    self.bind(pattern, Some(&value), &mut local);
                    if let Some(Some(guard)) = expr.let_guards.get(index) {
                        self.visit(guard, None, &local, errors);
                    }
                }
                inferred = self.visit(&args[expr.patterns.len()], expected, &local, errors);
                args = &[];
                branch_result = true;
            }
            SyntaxExprKind::Call | SyntaxExprKind::FunctionCall if !args.is_empty() => {
                let callee = args[0].text.as_deref();
                self.visit(&args[0], None, scope, errors);
                args = &args[1..];
                if expr.remote.is_none() {
                    signature =
                        callee.and_then(|name| self.functions.get(&(name.to_owned(), args.len())));
                }
                if expr.remote.is_none() && signature.is_none() {
                    constructor = callee
                        .filter(|name| !scope.contains_key(*name))
                        .and_then(|name| self.constructor_result(name, args.len()));
                }
                if signature.is_none() && constructor.is_none() && args.len() == 1 {
                    arm = callee.and_then(|name| match &expr.remote {
                        Some(module) => self.payload_arm(&format!("{module}.{name}")),
                        None if !scope.contains_key(name) => self.payload_arm(name),
                        None => None,
                    });
                }
            }
            SyntaxExprKind::Case | SyntaxExprKind::If if !expr.clauses.is_empty() => {
                branch_result = true;
            }
            SyntaxExprKind::RecordConstruct => {
                if let Some(name) = &expr.text {
                    inferred = named(name, vec![]);
                }
            }
            _ => {}
        }
        let mut components = Vec::new();
        for (i, child) in args.iter().enumerate() {
            let required = match (expr.kind, expected) {
                (SyntaxExprKind::Tuple, Some(Type::Tuple(items))) => items.get(i),
                (SyntaxExprKind::List | SyntaxExprKind::Array, Some(collection)) => {
                    sequence_element(collection)
                }
                _ => signature
                    .and_then(|(params, _)| params.get(i))
                    .or_else(|| arm?.payload(expected)),
            };
            let value = self.visit(child, required, scope, errors);
            match expr.kind {
                SyntaxExprKind::Call | SyntaxExprKind::FunctionCall
                    if signature.is_none() && args.len() == 1 =>
                {
                    if let Some(arm) = arm {
                        inferred = arm.result(Some(value));
                    }
                }
                SyntaxExprKind::Tuple
                | SyntaxExprKind::List
                | SyntaxExprKind::Array
                | SyntaxExprKind::ListCons
                | SyntaxExprKind::Index
                | SyntaxExprKind::Call
                | SyntaxExprKind::FunctionCall => components.push(value),
                SyntaxExprKind::Case => branch_input = value,
                SyntaxExprKind::FieldAccess => {
                    if let Some(field) = expr
                        .text
                        .as_deref()
                        .and_then(|name| self.field(&value, name))
                    {
                        inferred = field.clone();
                    }
                }
                _ => {}
            }
        }
        if let Some(result) = constructor {
            inferred = result;
        }
        if let Some((params, result)) = signature {
            inferred =
                projected_call_result(params, result, &components).unwrap_or(Type::Placeholder);
        }
        match expr.kind {
            SyntaxExprKind::Tuple => inferred = Type::Tuple(components),
            SyntaxExprKind::List | SyntaxExprKind::Array => {
                let element = components
                    .into_iter()
                    .reduce(join_branches)
                    .unwrap_or(Type::Never);
                inferred = if expr.kind == SyntaxExprKind::Array {
                    array_literal_type(args.len(), element)
                } else {
                    Type::List(Box::new(element))
                };
            }
            SyntaxExprKind::ListCons => {
                if let [head, tail] = components.as_slice() {
                    if let Some(rest) = sequence_element(tail) {
                        inferred = Type::List(Box::new(join_branches(head.clone(), rest.clone())));
                    }
                }
            }
            SyntaxExprKind::Index => {
                if let [base, _] = components.as_slice() {
                    let item = match base {
                        Type::Tuple(items) => core_expr_from_syntax(&args[1])
                            .as_ref()
                            .and_then(constant_index)
                            .and_then(|n| usize::try_from(n).ok())
                            .and_then(|slot| items.get(slot)),
                        other => sequence_element(other),
                    };
                    if let Some(item) = item {
                        inferred = item.clone();
                    }
                }
            }
            _ => {}
        }
        let mut fields = Vec::new();
        for field in &expr.fields {
            let contract = if expr.kind == SyntaxExprKind::Map {
                expected.and_then(|owner| self.field(owner, &field.key))
            } else {
                self.field(&inferred, &field.key)
            };
            let value = self.visit(&field.value, contract, scope, errors);
            if expr.kind == SyntaxExprKind::Map {
                fields.push(MapFieldType {
                    key: field.key.clone(),
                    value,
                    required: field.required,
                    readonly: false,
                });
            }
        }
        if expr.kind == SyntaxExprKind::Map {
            inferred = Type::Map(fields);
        }

        let checked = expr
            .raw
            .as_deref()
            .and_then(|raw| raw.strip_prefix("checked_valued_union_parse:"));
        if let Some(union) = checked {
            inferred = named(union, vec![]);
        } else if let Some(literal) = self.literal_type(expr, scope) {
            inferred = literal;
        }

        // Project only evidence supplied by the value. Inferring from the
        // requested union here would also admit its raw scalar representation.
        if let Some(representation) = self.opaque.representation(&inferred) {
            inferred = representation;
        }

        let mut common_result = (expr.kind == SyntaxExprKind::Let).then(|| inferred.clone());
        for clause in expr.clauses.iter().chain(&expr.catch_clauses) {
            let mut local = scope.clone();
            for pattern in &clause.patterns {
                self.bind(pattern, Some(&branch_input), &mut local);
            }
            if let Some(guard) = &clause.guard {
                self.visit(guard, None, &local, errors);
            }
            // A generated checked parse owns its failure arm. A when fallback
            // receives the outer scope, never the preceding success bindings.
            let result = if branch_result && checked.is_none() {
                expected
            } else {
                None
            };
            let arm = self.visit(&clause.body, result, &local, errors);
            if branch_result && checked.is_none() {
                common_result = Some(match common_result {
                    Some(previous) => join_branches(previous, arm),
                    None => arm,
                });
            }
        }
        if !branch_result || checked.is_some() {
            self.require_union(expected, &inferred, expr.span, errors);
        } else if let Some(result) = common_result {
            inferred = result;
        }
        inferred
    }
}
