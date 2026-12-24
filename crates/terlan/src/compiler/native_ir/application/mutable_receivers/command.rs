//! A command produces the next owner internally, but its source result is Unit.
use super::*;
use crate::compiler::native_ir::collection_intrinsic_specialization::receiver_intrinsics;

#[derive(Clone, Copy)]
pub(super) enum ResultUse {
    Value,
    WriteBack,
}

impl ResultUse {
    /// Repeated resolution sees the cast inserted for a previous write-back.
    /// Preserve its owner result only when the same local receives the call.
    pub(super) fn binding(
        binding: &crate::terlan_typeck::CoreLetBinding,
        locals: &HashMap<String, CoreType>,
        write_back: bool,
    ) -> Self {
        if write_back {
            return Self::WriteBack;
        }
        if let (CorePattern::Var(name), CoreExpr::Cast { expr, target_type }) =
            (&binding.pattern, &binding.value)
        {
            if let CoreExpr::RemoteCall { args, .. } | CoreExpr::Call { args, .. } = expr.as_ref() {
                if matches!(args.first(), Some(CoreExpr::Var(owner)) if owner == name)
                    && locals.get(name) == Some(target_type)
                {
                    return Self::WriteBack;
                }
            }
        }
        Self::Value
    }

    /// Checked trait calls arrive with a dispatch identity instead of a
    /// receiver expression. Only entries indexed by that complete identity
    /// can distinguish these commands from unrelated module functions.
    pub(super) fn project_qualified(self, expr: &mut CoreExpr, targets: &ReceiverTargets) {
        if matches!(self, Self::WriteBack) {
            return;
        }
        let key = match expr {
            CoreExpr::Call { function, args, .. } if function.contains('.') => {
                (function.clone(), args.len())
            }
            CoreExpr::RemoteCall {
                module,
                function,
                args,
                ..
            } => (format!("{module}.{function}"), args.len()),
            _ => return,
        };
        self.project(expr, qualified_command(targets, &key));
    }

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

/// A generic owner can still be abstract when we thread its replacement.
/// Dispatch has already selected a contract. Every implementation must
/// agree that the first argument receives the replacement before we use it.
fn qualified_command(targets: &ReceiverTargets, key: &(String, usize)) -> bool {
    targets.get(key).is_some_and(|group| {
        !group.is_empty()
            && group
                .iter()
                .all(|target| target.trait_fallback && target.mutable && target.command)
    })
}

pub(super) fn binding_receiver(
    binding: &crate::terlan_typeck::CoreLetBinding,
    locals: &HashMap<String, CoreType>,
    module: &str,
    targets: &ReceiverTargets,
    types: &NominalTypes,
) -> Option<(String, bool)> {
    let statement = matches!(&binding.pattern, CorePattern::Var(name) if name.starts_with("$seq"));
    receiver(&binding.value, statement, locals, module, targets, types)
}

pub(super) fn receiver(
    value: &CoreExpr,
    statement: bool,
    locals: &HashMap<String, CoreType>,
    module: &str,
    targets: &ReceiverTargets,
    types: &NominalTypes,
) -> Option<(String, bool)> {
    let (owner, function, receiver, arity) = match value {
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
    let selected = if owner == "__receiver__" {
        receiver_target(function, arity, receiver_type, module, targets)
    } else {
        receiver_target(
            &format!("{owner}.{function}"),
            arity,
            receiver_type,
            module,
            targets,
        )
        .or_else(|| {
            receiver_target(function, arity, receiver_type, module, targets)
                .filter(|target| target.module == owner)
        })
    };
    if let Some(target) = selected {
        return (target.mutable && (statement || target.command))
            .then(|| (name.clone(), target.command));
    }
    if owner != "__receiver__" {
        return qualified_command(targets, &(format!("{owner}.{function}"), arity))
            .then(|| (name.clone(), true));
    }
    receiver_intrinsics::typed_receiver_intrinsic(
        &target_selection::collection_command_type(receiver_type.clone(), function, arity, types),
        function,
        arity,
    )
    .filter(|(intrinsic, _)| intrinsic.requires_receiver_writeback())
    .map(|_| (name.clone(), true))
}
