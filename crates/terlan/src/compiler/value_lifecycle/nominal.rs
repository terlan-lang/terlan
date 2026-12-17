//! Preserve nominal evidence until valued arms are replaced by their scalars.
use super::*;
use crate::terlan_typeck::{
    type_system::{parser::parse_type_expr, LocalOpaqueAliases},
    Type,
};

type Scope = HashMap<String, Type>;

#[derive(Default)]
struct Declarations<'a> {
    unions: HashSet<String>,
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
    let parse = |text: &str| {
        parse_type_expr(text, &names, &mut HashMap::new(), &mut 0).unwrap_or(Type::Dynamic)
    };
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
                declarations.functions.insert(
                    (name.clone(), params.len()),
                    (
                        params.iter().map(|p| parse(&p.annotation.text)).collect(),
                        parse(&return_type.text),
                    ),
                );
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

// Never denotes a payload absent from this arm. Dynamic means that an
// existing payload lacks proof and cannot inherit evidence from a sibling.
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
        _ => Type::Dynamic,
    }
}

fn payload<'a>(constructor: &str, ty: Option<&'a Type>) -> Option<&'a Type> {
    let Type::Named { name, args, .. } = ty? else {
        return None;
    };
    match (name.as_str(), constructor, args.as_slice()) {
        ("Option", "Some", [value])
        | ("Result", "Ok", [value, _])
        | ("Result", "Err", [_, value]) => Some(value),
        _ => None,
    }
}

// Bind only what is proven by the scrutinee. An unknown or shadowed name
// must never inherit evidence from an outer binding.
fn bind(pattern: &SyntaxPatternOutput, ty: Option<&Type>, scope: &mut Scope) {
    if pattern.kind == SyntaxPatternKind::Var {
        if let Some(name) = &pattern.text {
            scope.insert(name.clone(), ty.cloned().unwrap_or(Type::Dynamic));
        }
    }
    for (i, child) in pattern.children.iter().enumerate() {
        let projected = match (&pattern.kind, ty) {
            (SyntaxPatternKind::Tuple, Some(Type::Tuple(items))) => items.get(i),
            (SyntaxPatternKind::ListCons, _) if i == 1 => ty,
            (SyntaxPatternKind::List | SyntaxPatternKind::ListCons, Some(Type::List(elem))) => {
                Some(elem.as_ref())
            }
            (SyntaxPatternKind::Constructor, _) if i == 0 => {
                payload(pattern.text.as_deref().unwrap_or_default(), ty)
            }
            _ => None,
        };
        bind(child, projected, scope);
    }
    for field in &pattern.fields {
        bind(&field.value, None, scope);
    }
}

impl Declarations<'_> {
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

    fn field(&self, owner: &Type, name: &str) -> Option<&Type> {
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
    fn union_arm(&self, expr: &SyntaxExprOutput) -> Option<&str> {
        if let Some(qualified) = expr
            .raw
            .as_deref()
            .and_then(|raw| raw.strip_prefix("const_union:"))
        {
            return self
                .unions
                .get(qualified.rsplit_once('.')?.0)
                .map(String::as_str);
        }
        if !matches!(expr.kind, SyntaxExprKind::Var | SyntaxExprKind::FieldAccess) {
            return None;
        }
        let qualified = qualified_expr_name(expr)?;
        self.unions
            .get(qualified.rsplit_once('.')?.0)
            .map(String::as_str)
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
        let mut inferred = Type::Dynamic;
        let mut branch_result = false;
        let mut branch_input = Type::Dynamic;
        let mut signature = None;
        let mut constructor = None;
        let mut callee = None;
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
                    bind(pattern, Some(&value), &mut local);
                    if let Some(Some(guard)) = expr.let_guards.get(index) {
                        self.visit(guard, None, &local, errors);
                    }
                }
                inferred = self.visit(&args[expr.patterns.len()], expected, &local, errors);
                args = &[];
                branch_result = true;
            }
            SyntaxExprKind::Call | SyntaxExprKind::FunctionCall if !args.is_empty() => {
                callee = args[0].text.as_deref();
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
                if let Some((_, result)) = signature {
                    inferred = result.clone();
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
        let mut tuple = Vec::new();
        for (i, child) in args.iter().enumerate() {
            let required = match (expr.kind, expected) {
                (SyntaxExprKind::Tuple, Some(Type::Tuple(items))) => items.get(i),
                (SyntaxExprKind::List, Some(Type::List(item))) => Some(item.as_ref()),
                _ => signature
                    .and_then(|(params, _)| params.get(i))
                    .or_else(|| payload(callee?, expected)),
            };
            let value = self.visit(child, required, scope, errors);
            match expr.kind {
                SyntaxExprKind::Call | SyntaxExprKind::FunctionCall
                    if signature.is_none() && args.len() == 1 =>
                {
                    inferred = match callee {
                        Some("Some") => named("Option", vec![value]),
                        Some("Ok") => named("Result", vec![value, Type::Never]),
                        Some("Err") => named("Result", vec![Type::Never, value]),
                        _ => Type::Dynamic,
                    };
                }
                SyntaxExprKind::Tuple => tuple.push(value),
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
        if expr.kind == SyntaxExprKind::Tuple {
            inferred = Type::Tuple(tuple);
        }
        for field in &expr.fields {
            self.visit(
                &field.value,
                self.field(&inferred, &field.key),
                scope,
                errors,
            );
        }

        let checked = expr
            .raw
            .as_deref()
            .and_then(|raw| raw.strip_prefix("checked_valued_union_parse:"));
        if let Some(union) = checked.or_else(|| self.union_arm(expr)) {
            inferred = named(union, vec![]);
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
                bind(pattern, Some(&branch_input), &mut local);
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
