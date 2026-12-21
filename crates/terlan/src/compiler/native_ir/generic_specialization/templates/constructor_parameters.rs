//! Resolve type constructor arguments before comparing a signature with its expanded storage.

use super::*;
use std::borrow::Cow;

impl CallableTemplates {
    pub(in crate::compiler::native_ir::generic_specialization) fn instantiate_constructors<'a>(
        &self,
        template: &'a CoreFunction,
        arguments: &[CoreType],
        module: &str,
    ) -> Cow<'a, CoreFunction> {
        if arguments.is_empty() || template.generic_params.len() != arguments.len() {
            return Cow::Borrowed(template);
        }
        let mut bindings = HashMap::new();
        for (parameter, argument) in template.generic_params.iter().zip(arguments) {
            let CoreType::Named(name) = argument else {
                continue;
            };
            // The constructor can occur only inside a callback or container.
            // A plain type argument named F does not supply a constructor.
            let applied = template
                .params
                .iter()
                .filter_map(|p| p.core_ty.as_ref())
                .chain(&template.core_return_type)
                .any(
                    |ty| ty.any_type(|part| matches!(part, CoreType::Apply { constructor, .. } if constructor == parameter)),
                );
            if !applied {
                continue;
            }
            let local = format!("{module}.{name}");
            let canonical = if self.nominal_types.contains_key(&local) {
                local
            } else {
                match name.as_str() {
                    "Option" | "Result" => format!("std.core.{name}"),
                    "List" | "Set" => format!("std.collections.{name}"),
                    _ => name.clone(),
                }
            };
            bindings.insert(parameter.clone(), CoreType::Named(canonical));
        }
        if bindings.is_empty() {
            return Cow::Borrowed(template);
        }
        let mut concrete = template.clone();
        for ty in concrete
            .params
            .iter_mut()
            .filter_map(|p| p.core_ty.as_mut())
            .chain(&mut concrete.core_return_type)
        {
            *ty = self.pattern_type(&substitute(ty, &template.generic_params, &bindings), module);
        }
        Cow::Owned(concrete)
    }
}
