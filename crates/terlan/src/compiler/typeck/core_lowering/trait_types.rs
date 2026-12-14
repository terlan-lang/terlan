//! Structured type evidence for trait declarations without runtime functions.

use super::*;
use CoreTraitTypePosition::{Constant, Parameter, Return};

fn annotation(
    public: bool,
    owner: &str,
    member: &str,
    position: CoreTraitTypePosition,
    text: &str,
) -> CoreTraitType {
    CoreTraitType {
        trait_name: owner.to_owned(),
        public,
        member: member.to_owned(),
        position,
        annotation: text.to_owned(),
        core_ty: core_type_from_text(text),
    }
}

fn order(types: &mut [CoreTraitType]) {
    types.sort_unstable_by(|a, b| {
        (&a.trait_name, &a.member, a.position).cmp(&(&b.trait_name, &b.member, b.position))
    });
}

/// Preserve qualified public signatures from the resolver, including receiver types.
pub(super) fn from_interface(interface: &ModuleInterface) -> Vec<CoreTraitType> {
    let mut types = Vec::new();
    for (name, signature) in &interface.traits {
        for (member, method) in &signature.methods {
            for (index, param) in method.params.iter().enumerate() {
                types.push(annotation(
                    true,
                    name,
                    member,
                    Parameter(index),
                    &param.annotation,
                ));
            }
            types.push(annotation(true, name, member, Return, &method.return_type));
        }
        for (member, constant) in &signature.constants {
            types.push(annotation(
                true,
                name,
                member,
                Constant,
                &constant.annotation,
            ));
        }
    }
    order(&mut types);
    types
}

/// Private declarations have no exported interface. Include their local types once.
pub(super) fn include_private(types: &mut Vec<CoreTraitType>, module: &SyntaxModuleOutput) {
    let prior = types.len();
    for declaration in &module.declarations {
        let SyntaxDeclarationPayload::Trait {
            name,
            is_public: false,
            methods,
            constants,
            ..
        } = &declaration.payload
        else {
            continue;
        };
        for method in methods {
            for (index, param) in method.params.iter().enumerate() {
                types.push(annotation(
                    false,
                    name,
                    &method.name,
                    Parameter(index),
                    &param.annotation.text,
                ));
            }
            types.push(annotation(
                false,
                name,
                &method.name,
                Return,
                &method.return_type.text,
            ));
        }
        for constant in constants {
            types.push(annotation(
                false,
                name,
                &constant.name,
                Constant,
                &constant.annotation.text,
            ));
        }
    }
    if types.len() != prior {
        order(types);
    }
}
