//! A command produces the next owner internally, but its source result is Unit.
use super::*;
use crate::compiler::native_ir::collection_intrinsic_specialization::receiver_intrinsics;

#[derive(Clone, Copy)]
pub(super) enum ResultUse {
    Value,
    WriteBack,
}

impl ResultUse {
    /// Keep a call in the execution order even when its updated owner has
    /// no continuation, such as a function returning the command directly.
    pub(super) fn project(self, call: &mut CoreExpr, command: bool) {
        if command && matches!(self, Self::Value) {
            let value = std::mem::replace(call, CoreExpr::Atom("Unit".into()));
            *call = CoreExpr::Let {
                bindings: vec![crate::terlan_typeck::CoreLetBinding {
                    pattern: CorePattern::Wildcard,
                    value,
                }],
                body: Box::new(CoreExpr::Atom("Unit".into())),
            };
        }
    }
}

pub(super) fn binding_receiver(
    binding: &crate::terlan_typeck::CoreLetBinding,
    locals: &HashMap<String, CoreType>,
    module: &str,
    targets: &ReceiverTargets,
    types: &NominalTypes,
) -> Option<(String, bool)> {
    // Sequence temporaries cannot collide with source identifiers.
    let (owner, function, receiver, arity) = match &binding.value {
        CoreExpr::RemoteCall {
            module: owner,
            function,
            args,
            ..
        } => (owner.as_str(), function.as_str(), args.first()?, args.len()),
        CoreExpr::Call { function, args, .. } => {
            if local_callback(locals, function, args.len()) {
                return None;
            }
            let (owner, function) = function.rsplit_once('.').unwrap_or((module, function));
            (owner, function, args.first()?, args.len())
        }
        CoreExpr::MutableReceiverCall {
            receiver,
            method,
            args,
            ..
        } => (
            "__receiver__",
            method.as_str(),
            receiver.as_ref(),
            args.len() + 1,
        ),
        _ => return None,
    };
    let CoreExpr::Var(name) = receiver else {
        return None;
    };
    let receiver_type = locals.get(name)?;
    if let Some(target) = receiver_target(function, arity, receiver_type, module, targets) {
        if owner != "__receiver__" && owner != target.module {
            return None;
        }
        let statement =
            matches!(&binding.pattern, CorePattern::Var(name) if name.starts_with("$seq"));
        return (target.mutable && (statement || target.command))
            .then(|| (name.clone(), target.command));
    }
    if owner != "__receiver__" {
        return None;
    }
    receiver_intrinsics::typed_receiver_intrinsic(
        &target_selection::collection_command_type(receiver_type.clone(), function, arity, types),
        function,
        arity,
    )
    .filter(|(intrinsic, _)| intrinsic.requires_receiver_writeback())
    .map(|_| (name.clone(), true))
}
