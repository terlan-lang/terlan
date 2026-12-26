use super::*;

fn field(key: &str, value: CoreExpr) -> CoreRecordExprField {
    CoreRecordExprField {
        key: key.into(),
        required: true,
        value,
    }
}

#[test]
fn record_inference_matches_fields_by_name_and_rejects_inconsistent_evidence() {
    let core = crate::compiler::native_ir::source_constructor_test::checked_provider(
        "module app.Records. pub struct Pair[A, B] { first: A, second: B }. \
         pub struct Same[T] { first: T, second: T }.",
    );
    let mut templates = CallableTemplates::default();
    collect(&[core], &mut templates);
    let variables = HashMap::new();
    let infer = |name, fields: &[CoreRecordExprField]| {
        infer_record(name, fields, &variables, &templates, "app.Records")
    };
    let first = field("first", CoreExpr::Int(42));
    let second = field("second", CoreExpr::Atom("true".into()));
    assert_eq!(
        infer("app.Records.Pair", &[second.clone(), first.clone()]),
        Some(CoreType::Apply {
            constructor: "app.Records.Pair".into(),
            args: vec![CoreType::Int, CoreType::Bool],
        })
    );
    let constructor = CoreExpr::ConstructorCall {
        constructor: "Pair".into(),
        constructor_identity: Some("app.Records.Pair".into()),
        type_args: Vec::new(),
        args: vec![CoreExpr::Int(42), CoreExpr::Atom("true".into())],
    };
    assert_eq!(
        infer_type(&constructor, &variables, &templates, "app.Records"),
        Some(CoreType::Apply {
            constructor: "app.Records.Pair".into(),
            args: vec![CoreType::Int, CoreType::Bool],
        })
    );
    assert_eq!(
        infer("app.Records.Same", &[first.clone(), second.clone()]),
        None
    );
    assert_eq!(
        infer("app.Records.Pair", &[first.clone(), first.clone()]),
        None
    );
    assert_eq!(
        infer(
            "app.Records.Pair",
            &[field("unknown", CoreExpr::Int(1)), second.clone()]
        ),
        None
    );
    assert_eq!(
        infer(
            "app.Records.Pair",
            &[
                field("first", CoreExpr::Var("missing".into())),
                second.clone()
            ]
        ),
        None
    );
    assert_eq!(
        infer("elsewhere.Pair", &[first, second]),
        Some(CoreType::Named("elsewhere.Pair".into()))
    );
}

#[test]
fn tagged_alias_constructor_inference_retains_the_declared_union() {
    let core = crate::compiler::native_ir::source_constructor_test::checked_provider(
        r#"
module app.Commands.
pub type CommandTag = Atom["command"].
pub type Await = Atom["await"].
pub type Cancel = Atom["cancel"].
pub type CommandKind = Await | Cancel.
pub type Command[T] =
    {CommandTag, kind: CommandKind, value: T}.
"#,
    );
    let mut cores = [core];
    super::super::super::nominal_identity::qualify_application_nominal_types(&mut cores);
    super::super::super::application::transparent_aliases::expand_transparent_aliases(&mut cores)
        .expect("expand aliases");
    let mut templates = CallableTemplates::new(&cores);
    collect(&cores, &mut templates);
    let expression = CoreExpr::ConstructorCall {
        constructor: "Command".into(),
        constructor_identity: Some("app.Commands.Command".into()),
        type_args: Vec::new(),
        args: vec![CoreExpr::Atom("await".into()), CoreExpr::Int(42)],
    };
    assert_eq!(
        infer_type(&expression, &HashMap::new(), &templates, "app.Commands"),
        Some(CoreType::Tuple(vec![
            CoreTupleTypeElem::Type(CoreType::AtomLiteral("command".into())),
            CoreTupleTypeElem::Field {
                name: "kind".into(),
                ty: CoreType::Union(vec![
                    CoreType::AtomLiteral("await".into()),
                    CoreType::AtomLiteral("cancel".into()),
                ]),
            },
            CoreTupleTypeElem::Field {
                name: "value".into(),
                ty: CoreType::Int,
            },
        ]))
    );
}

#[test]
fn constructor_candidates_follow_only_their_own_transparent_names() {
    let provider = crate::compiler::native_ir::source_constructor_test::checked_provider;
    let cores = [
        provider(
            r#"module app.Values.
pub type Leaf = {Atom["saved"], value: Bool}.
pub type Entry = Leaf.
pub type Alias = Entry.
pub opaque type Private = Leaf.
"#,
        ),
        provider("module app.Other. pub type Leaf = Bool. pub type Entry = Leaf."),
    ];
    let templates = CallableTemplates::declarations(&cores);
    let mut known = HashMap::new();
    let mut candidate = |owner: &str, name: &str| {
        templates.may_form_tagged_tuple(&CoreType::Named(name.into()), owner, &mut known)
    };
    assert!(candidate("app.Values", "Alias"));
    assert!(!candidate("app.Other", "Entry"));
    assert!(candidate("app.Other", "app.Values.Entry"));
    assert!(!candidate("app.Values", "Private"));
    assert!(!candidate("app.Other", "Leaf"));
    assert_eq!(known.len(), 6);
}
