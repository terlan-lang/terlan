//! Type compatibility preserves portable representations and return constraints.

use super::*;

#[test]
fn structural_record_is_assignable_to_the_javascript_object_type() {
    let record = Type::Map(vec![MapFieldType {
        key: "title".into(),
        value: Type::Binary,
        required: true,
        readonly: false,
    }]);
    let object = |module: &str| Type::Named {
        module: Some(module.into()),
        name: "Object".into(),
        args: vec![],
    };
    let js_object = object("std.js.Object");
    assert!(is_subtype(&record, &js_object));
    assert!(!is_subtype(&js_object, &record));
    assert!(!is_subtype(&Type::Binary, &js_object));
    assert!(!is_subtype(&record, &object("fixture.Object")));
}

#[test]
fn browser_handles_follow_the_declared_dom_inheritance() {
    let named = |module: &str, name: &str| Type::Named {
        module: Some(module.into()),
        name: name.into(),
        args: vec![],
    };
    let span = named("std.js.Dom.HTMLSpanElement", "HTMLSpanElement");
    let html = named("std.js.Dom", "HTMLElement");
    let node = named("std.js.Dom.Node", "Node");
    let svg = named("std.js.Dom", "SVGCircleElement");
    assert!(is_subtype(&span, &html));
    assert!(is_subtype(&span, &node));
    assert!(is_subtype(&svg, &node));
    assert!(!is_subtype(&svg, &html));
    assert!(!is_subtype(&node, &span));
    assert!(!is_subtype(
        &named("fixture.HTMLSpanElement", "HTMLSpanElement"),
        &node
    ));
}

#[test]
fn javascript_variadic_function_compatibility_preserves_the_result_type() {
    let named = |name: &str, args| Type::Named {
        module: Some("std.js.Callable".into()),
        name: name.into(),
        args,
    };
    let factory = Type::Function {
        params: vec![Type::Binary],
        ret: Box::new(Type::Int),
    };
    let aliases = HashMap::new();
    for domain in ["AnyArguments", "NeverArguments"] {
        let signature = |result| named("VariadicFunction", vec![named(domain, vec![]), result]);
        assert!(is_subtype_with_aliases(
            &factory,
            &signature(Type::Int),
            &aliases
        ));
        assert!(!is_subtype_with_aliases(
            &factory,
            &signature(Type::Bool),
            &aliases
        ));
        assert!(!is_subtype_with_aliases(
            &signature(Type::Int),
            &factory,
            &aliases
        ));
        let mut subst = HashMap::new();
        unify(&signature(Type::Var(0)), &factory, &mut subst).unwrap();
        assert_eq!(subst.get(&0), Some(&Type::Int));
    }
}

#[test]
fn open_javascript_callable_accepts_a_restricted_rest_domain() {
    let named = |name: &str, args| Type::Named {
        module: Some("std.js.Callable".into()),
        name: name.into(),
        args,
    };
    let function =
        |domain: &str, result| named("VariadicFunction", vec![named(domain, vec![]), result]);
    let aliases = HashMap::new();
    for domain in ["AnyArguments", "UnknownArguments"] {
        let open = function(domain, Type::Int);
        let restricted = function("NeverArguments", Type::Int);
        assert!(is_subtype_with_aliases(&open, &restricted, &aliases));
        assert!(!is_subtype_with_aliases(&restricted, &open, &aliases));
        assert!(!is_subtype_with_aliases(
            &open,
            &function("NeverArguments", Type::Bool),
            &aliases
        ));
        let mut subst = HashMap::new();
        unify(&function("NeverArguments", Type::Var(0)), &open, &mut subst).unwrap();
        assert_eq!(subst.get(&0), Some(&Type::Int));
    }
}

#[test]
fn javascript_intersection_requires_both_declared_types() {
    let intersection = |left, right| Type::Named {
        module: Some("std.js.Intersection".into()),
        name: "Intersection".into(),
        args: vec![left, right],
    };
    let unknown = Type::Named {
        module: Some("std.js.Unknown".into()),
        name: "Unknown".into(),
        args: Vec::new(),
    };
    let aliases = HashMap::new();
    assert!(is_subtype_with_aliases(
        &Type::Int,
        &intersection(Type::Int, Type::Number),
        &aliases
    ));
    assert!(!is_subtype_with_aliases(
        &Type::Number,
        &intersection(Type::Int, Type::Number),
        &aliases
    ));
    assert!(is_subtype_with_aliases(
        &Type::Bool,
        &intersection(unknown.clone(), Type::Bool),
        &aliases
    ));
    assert!(!is_subtype_with_aliases(
        &Type::Int,
        &intersection(unknown, Type::Bool),
        &aliases
    ));
    let both = intersection(Type::Binary, Type::Bool);
    assert!(is_subtype_with_aliases(&both, &Type::Binary, &aliases));
    assert!(is_subtype_with_aliases(&both, &Type::Bool, &aliases));
    assert!(!is_subtype_with_aliases(&both, &Type::Int, &aliases));
}

#[test]
fn collapsed_default_type_path_expands_through_canonical_alias_key() {
    let payload = Type::Union(vec![
        Type::LiteralAtom("none".to_string()),
        Type::Tuple(vec![Type::LiteralAtom("some".to_string()), Type::Int]),
    ]);
    let option = TypeAlias {
        params: vec![0],
        param_variance: vec![Variance::Invariant],
        bounds: vec![],
        body: Type::Union(vec![
            Type::LiteralAtom("none".to_string()),
            Type::Tuple(vec![Type::LiteralAtom("some".to_string()), Type::Var(0)]),
        ]),
        constructor_param_names: vec![],
        is_opaque: false,
    };
    let aliases = HashMap::from([("std.core.Option.Option".to_string(), option)]);
    let collapsed = Type::Named {
        module: Some("std.core".to_string()),
        name: "Option".to_string(),
        args: vec![payload.clone()],
    };

    assert_eq!(
        expand_type_aliases(&collapsed, &aliases),
        Type::Union(vec![
            Type::LiteralAtom("none".to_string()),
            Type::Tuple(vec![Type::LiteralAtom("some".to_string()), payload]),
        ])
    );
}

#[test]
fn collapsed_opaque_default_type_path_normalizes_to_canonical_identity() {
    let iterator = TypeAlias {
        params: vec![0],
        param_variance: vec![Variance::Invariant],
        bounds: vec![],
        body: Type::Dynamic,
        constructor_param_names: vec![],
        is_opaque: true,
    };
    let aliases = HashMap::from([("std.collections.Iterator.Iterator".to_string(), iterator)]);
    let collapsed = Type::Named {
        module: Some("std.collections".to_string()),
        name: "Iterator".to_string(),
        args: vec![Type::Int],
    };
    let canonical = Type::Named {
        module: Some("std.collections.Iterator".to_string()),
        name: "Iterator".to_string(),
        args: vec![Type::Int],
    };

    assert_eq!(
        expand_type_aliases(&collapsed, &aliases),
        expand_type_aliases(&canonical, &aliases)
    );
    assert_eq!(expand_type_aliases(&collapsed, &aliases), canonical);
}

/// Every inferred alternative must fit, irrespective of branch order.
#[test]
fn return_union_checks_every_variant_instead_of_any_overlap() {
    for variants in [vec![Type::Int, Type::Bool], vec![Type::Bool, Type::Int]] {
        let actual = Type::Union(variants);
        assert!(unify_return_type(&Type::Int, &actual, &mut HashMap::new()).is_err());
        let expected = Type::Union(vec![Type::Binary, Type::Bool, Type::Int]);
        assert!(unify_return_type(&expected, &actual, &mut HashMap::new()).is_ok());
        assert!(unify_return_type(&Type::Term, &actual, &mut HashMap::new()).is_ok());
    }
}

/// An inferred return variable captures the complete union, including through substitution.
#[test]
fn return_union_preserves_generic_inference_and_checks_bound_variables() {
    let actual = Type::Union(vec![Type::Int, Type::Bool]);
    let mut subst = HashMap::new();
    assert!(unify_return_type(&Type::Var(0), &actual, &mut subst).is_ok());
    assert_eq!(subst.get(&0), Some(&actual));
    assert!(unify_return_type(&Type::Int, &Type::Var(0), &mut subst).is_err());
    assert_eq!(subst.get(&0), Some(&actual));
}

/// A rejected alternative cannot leak earlier successful generic constraints.
#[test]
fn return_union_failure_does_not_commit_partial_substitutions() {
    let expected = Type::Tuple(vec![Type::Var(0), Type::Int]);
    let actual = Type::Union(vec![
        Type::Tuple(vec![Type::Bool, Type::Int]),
        Type::Tuple(vec![Type::Bool, Type::Bool]),
    ]);
    let mut subst = HashMap::new();
    assert!(unify_return_type(&expected, &actual, &mut subst).is_err());
    assert!(subst.is_empty());
}

fn portable(module: Option<&str>, args: Vec<Type>) -> Type {
    Type::Named {
        module: module.map(str::to_owned),
        name: "List".to_owned(),
        args,
    }
}

/// Standard-list elements still participate in ordinary generic inference.
#[test]
fn standard_list_boundary_unifies_elements_in_both_directions() {
    let literal = Type::List(Box::new(Type::Var(0)));
    let native = portable(Some("std.collections.List"), vec![Type::Binary]);
    for (left, right) in [(&literal, &native), (&native, &literal)] {
        let mut substitution = HashMap::new();
        assert!(unify(left, right, &mut substitution).is_ok());
        assert_eq!(substitution.get(&0), Some(&Type::Binary));
    }
}

/// Bridging representation does not weaken element-type or constructor identity checks.
#[test]
fn standard_list_boundary_rejects_wrong_elements_namespaces_and_arity() {
    let literal = Type::List(Box::new(Type::Int));
    for native in [
        portable(Some("std.collections.List"), vec![Type::Bool]),
        portable(Some("user.collections.List"), vec![Type::Int]),
        portable(None, vec![Type::Int]),
        portable(Some("std.collections.List"), vec![]),
        portable(Some("std.collections.List"), vec![Type::Int, Type::Int]),
    ] {
        assert!(unify(&literal, &native, &mut HashMap::new()).is_err());
        assert!(unify(&native, &literal, &mut HashMap::new()).is_err());
    }
}

/// Literal and interface list representations share the same subtype relation.
#[test]
fn standard_list_subtyping_preserves_bottom_and_element_constraints() {
    let aliases = HashMap::new();
    let empty = Type::List(Box::new(Type::Never));
    let integers = portable(Some("std.collections.List"), vec![Type::Int]);
    assert!(is_subtype_with_aliases(&empty, &integers, &aliases));
    assert!(!is_subtype_with_aliases(&integers, &empty, &aliases));
    let literal = Type::List(Box::new(Type::Int));
    assert!(is_subtype_with_aliases(&literal, &integers, &aliases));
    assert!(is_subtype_with_aliases(&integers, &literal, &aliases));
    for invalid in [
        portable(Some("std.collections.List"), vec![Type::Bool]),
        portable(Some("user.collections.List"), vec![Type::Int]),
        portable(None, vec![Type::Int]),
        portable(Some("std.collections.List"), vec![]),
    ] {
        assert!(!is_subtype_with_aliases(&literal, &invalid, &aliases));
        assert!(!is_subtype_with_aliases(&invalid, &literal, &aliases));
    }
}
