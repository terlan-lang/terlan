//! Resolve written arities to declaration signatures without scanning the module.
use super::*;

#[derive(Default)]
pub(in crate::compiler::typeck) struct CallArities<'a> {
    locals: HashMap<&'a str, Vec<(usize, &'a FunctionSymbol)>>,
    methods: HashMap<&'a str, Vec<(usize, &'a ReceiverMethodDispatchSignature)>>,
}

impl<'a> CallArities<'a> {
    pub(in crate::compiler::typeck) fn new(
        locals: &'a HashMap<(String, usize), FunctionSymbol>,
        receivers: &'a HashMap<(String, usize), Vec<ReceiverMethodDispatchSignature>>,
    ) -> Self {
        let mut index = Self::default();
        for ((name, _), symbol) in locals {
            let required = *parameter_arities(&symbol.params).start();
            if required < symbol.arity {
                index
                    .locals
                    .entry(name)
                    .or_default()
                    .push((required, symbol));
            }
        }
        for ((name, _), candidates) in receivers {
            let methods = index.methods.entry(name).or_default();
            for candidate in candidates {
                let required = candidate
                    .param_defaults
                    .iter()
                    .filter(|arg| arg.is_none())
                    .count();
                methods.push((required, candidate));
            }
        }
        index
    }

    /// Exact matches have priority. Ambiguous omitted arguments cannot select
    /// a declaration or supply an effect proof.
    pub(super) fn defaulted(&self, name: &str, supplied: usize) -> Option<&'a FunctionSymbol> {
        let mut matches = self
            .locals
            .get(name)?
            .iter()
            .filter_map(|&(required, symbol)| {
                (required <= supplied && supplied < symbol.arity).then_some(symbol)
            });
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    }

    pub(super) fn methods(
        &self,
        name: &str,
        supplied: usize,
    ) -> impl Iterator<Item = &'a ReceiverMethodDispatchSignature> + '_ {
        self.methods
            .get(name)
            .into_iter()
            .flatten()
            .filter_map(move |&(required, candidate)| {
                (required <= supplied && supplied <= candidate.scheme.params.len())
                    .then_some(candidate)
            })
    }
}
