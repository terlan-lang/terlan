//! Compile-time expressions share signature, branch and argument checking
//! with runtime expressions. Folding a value must not erase a type error.
use super::*;

#[derive(Default)]
pub(crate) struct ConstContracts {
    providers: HashMap<String, Self>,
    names: HashSet<String>,
    aliases: HashMap<String, TypeAlias>,
    fields: HashMap<String, HashMap<String, Type>>,
    structs: HashMap<String, StructScheme>,
}

impl ConstContracts {
    pub(crate) fn new(
        module: &SyntaxModuleOutput,
        interfaces: &HashMap<String, ModuleInterface>,
    ) -> Self {
        let names = collect_syntax_type_names(module);
        let aliases = collect_syntax_type_aliases(module);
        let environment = TypeResolutionEnvironment {
            alias_names: &names,
            imported_type_names: &HashMap::new(),
            imported_type_aliases: &HashMap::new(),
            local_aliases: &aliases,
        };
        let fields = collect_syntax_struct_fields(module, environment);
        let structs = collect_syntax_struct_schemes(module, environment);
        // Resolve an imported signature where it was declared, even if the
        // caller imports only the function or shadows a provider alias.
        let providers = interfaces
            .iter()
            .filter(|(_, interface)| !interface.const_functions.is_empty())
            .map(|(owner, interface)| {
                (
                    owner.clone(),
                    Self {
                        names: interface_type_names(interface),
                        aliases: interface_type_aliases(interface),
                        ..Self::default()
                    },
                )
            })
            .collect();
        Self {
            providers,
            names,
            aliases,
            fields,
            structs,
        }
    }

    fn scope(&self, owner: Option<&str>) -> Option<&Self> {
        match owner {
            None => Some(self),
            Some(name) => self.providers.get(name),
        }
    }

    fn parse(&self, text: &str) -> Option<Type> {
        let mut vars = HashMap::new();
        let ty = parse_type_expr(text, &self.names, &mut vars, &mut 0)?;
        // Const declarations have no implicit generic binders.
        vars.is_empty()
            .then(|| expand_type_aliases(&ty, &self.aliases))
    }

    pub(super) fn parameter_type(&self, function: &ConstFunction, text: &str) -> Option<CoreType> {
        if self.scope(function.owner())?.parse(text) == Some(Type::Int) {
            Some(CoreType::Int)
        } else {
            core_type_from_text(text)
        }
    }

    /// Check a declaration or skipped operand without evaluating any call.
    pub(crate) fn check(
        &self,
        expr: &SyntaxExprOutput,
        expected: &str,
        values: impl Iterator<Item = (String, String)>,
        functions: &HashMap<(String, usize), ConstFunction>,
        owner: Option<&str>,
    ) -> Result<(), Diagnostic> {
        let mut signatures = HashMap::new();
        for ((key, arity), function) in functions {
            let name = match owner {
                Some(module) if function.owner() == Some(module) => {
                    function.identity.rsplit('.').next().unwrap_or(key)
                }
                Some(_) => continue,
                None => key,
            };
            let Some(scope) = self.scope(function.owner()) else {
                continue;
            };
            let Some(params) = function
                .params
                .iter()
                .map(|(_, ty)| scope.parse(ty))
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            if let Some(ret) = scope.parse(&function.return_type) {
                signatures.insert(
                    (name.to_owned(), *arity),
                    vec![FunctionScheme {
                        skip_inference: vec![false; *arity],
                        params,
                        ret,
                        generic_params: Vec::new(),
                        bounds: Vec::new(),
                    }],
                );
            }
        }
        let scope = self.checked_scope(owner, expr)?;
        let locals = values
            .filter_map(|(name, ty)| scope.parse(&ty).map(|ty| (name, ty)))
            .collect();
        scope.check_in_scope(expr, expected, &locals, &signatures)
    }

    fn checked_scope(
        &self,
        owner: Option<&str>,
        expr: &SyntaxExprOutput,
    ) -> Result<&Self, Diagnostic> {
        self.scope(owner).ok_or_else(|| {
            expression::expression_error_to_diagnostic(
                "missing declaring module for const function".to_string(),
                expr.span.into(),
            )
        })
    }

    pub(crate) fn check_value(
        &self,
        owner: Option<&str>,
        expr: &SyntaxExprOutput,
        expected: &str,
    ) -> Result<(), Diagnostic> {
        self.checked_scope(owner, expr)?.check_in_scope(
            expr,
            expected,
            &HashMap::new(),
            &HashMap::new(),
        )
    }

    fn check_in_scope(
        &self,
        expr: &SyntaxExprOutput,
        expected: &str,
        locals: &HashMap<String, Type>,
        signatures: &HashMap<(String, usize), Vec<FunctionScheme>>,
    ) -> Result<(), Diagnostic> {
        let diagnostic =
            |message| expression::expression_error_to_diagnostic(message, expr.span.into());
        let Some(expected) = self.parse(expected) else {
            return Err(diagnostic(format!("unknown constant type `{expected}`")));
        };
        expression_context::with_const_context(signatures, |base| {
            let ctx = expression::ExprInferContext {
                alias_names: &self.names,
                aliases: &self.aliases,
                struct_fields: &self.fields,
                struct_schemes: &self.structs,
                ..*base
            };
            let mut errors = Vec::new();
            let mut subst = HashMap::new();
            let actual = expression::infer_syntax_expr_in_context(
                expr,
                Some(&expected),
                locals,
                &ctx,
                &mut subst,
                &mut errors,
            );
            if let Some(error) = errors.into_iter().next() {
                return Err(diagnostic(error));
            }
            let actual = expand_type_aliases(&apply_subst(&actual, &subst), &self.aliases);
            // Constant dictionary keys are written as field names. Check each
            // value against its declared element type, including nested data.
            if let (
                Type::Named {
                    module: None,
                    name,
                    args,
                },
                Type::Map(fields),
            ) = (&expected, &actual)
            {
                if let ("Map", [key, element]) = (name.as_str(), args.as_slice()) {
                    unify(key, &Type::Binary, &mut subst).map_err(diagnostic)?;
                    for field in fields {
                        unify(element, &field.value, &mut subst).map_err(diagnostic)?;
                    }
                    return Ok(());
                }
            }
            unify(&expected, &actual, &mut subst).map_err(diagnostic)
        })
    }
}
