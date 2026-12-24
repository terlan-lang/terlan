//! Declaration templates for one consumer. The provider snapshot and the
//! consumer's aliases are fixed here. Each call still instantiates its own
//! variables, checks bounds and records its selected overload.
use super::*;
use crate::terlan_hir::FunctionSignature;
use std::borrow::Cow;
use std::cell::OnceCell;

pub(super) trait ImportedContracts {
    fn scheme(
        &self,
        interface: &ModuleInterface,
        signature: &FunctionSignature,
    ) -> Option<Cow<'_, FunctionScheme>>;
    fn public<'a>(
        &'a self,
        interface: &'a ModuleInterface,
        name: &str,
        arity: Option<usize>,
    ) -> Vec<&'a FunctionSignature>;
}

pub(super) struct Contracts<'a> {
    providers: HashMap<&'a str, Provider<'a>>,
    aliases: &'a HashMap<String, TypeAlias>,
    short_names: OnceCell<HashSet<String>>,
}

struct Provider<'a> {
    interface: &'a ModuleInterface,
    context: OnceCell<Box<InterfaceSignatureContext<'a>>>,
    members: OnceCell<HashMap<&'a str, Vec<Member<'a>>>>,
}

struct Member<'a> {
    signature: &'a FunctionSignature,
    overload: bool,
    arities: std::ops::RangeInclusive<usize>,
    scheme: OnceCell<Option<Box<FunctionScheme>>>,
}

impl<'a> Provider<'a> {
    fn named(&self, name: &str) -> &[Member<'a>] {
        let members = self.members.get_or_init(|| {
            let mut by_name = HashMap::<&str, Vec<Member<'a>>>::new();
            for (name, signature, overload) in self
                .interface
                .function_overloads
                .iter()
                .flat_map(|((name, _), group)| group.iter().map(move |s| (name, s, true)))
                .chain(
                    self.interface
                        .functions
                        .iter()
                        .map(|((name, _), s)| (name, s, false)),
                )
            {
                by_name.entry(name).or_default().push(Member {
                    signature,
                    overload,
                    arities: parameter_arities(&signature.params),
                    scheme: OnceCell::new(),
                });
            }
            by_name
        });
        members.get(name).map(Vec::as_slice).unwrap_or_default()
    }
}

impl<'a> Contracts<'a> {
    pub(super) fn new(
        interfaces: &'a HashMap<String, ModuleInterface>,
        aliases: &'a HashMap<String, TypeAlias>,
    ) -> Self {
        let providers = interfaces
            .values()
            .map(|interface| {
                (
                    interface.module.as_str(),
                    Provider {
                        interface,
                        context: OnceCell::new(),
                        members: OnceCell::new(),
                    },
                )
            })
            .collect();
        Self {
            providers,
            aliases,
            short_names: OnceCell::new(),
        }
    }

    fn provider(&self, interface: &ModuleInterface) -> Option<&Provider<'a>> {
        self.providers
            .get(interface.module.as_str())
            .filter(|p| std::ptr::eq(p.interface, interface))
    }
}

impl ImportedContracts for Contracts<'_> {
    fn scheme(
        &self,
        interface: &ModuleInterface,
        signature: &FunctionSignature,
    ) -> Option<Cow<'_, FunctionScheme>> {
        let Some(provider) = self.provider(interface) else {
            return parse_interface_signature(signature, interface, self.aliases).map(Cow::Owned);
        };
        let context = provider.context.get_or_init(|| {
            let names = self
                .short_names
                .get_or_init(|| unique_global_alias_short_names(self.aliases));
            Box::new(InterfaceSignatureContext::with_global_alias_names(
                provider.interface,
                self.aliases,
                names.iter().cloned(),
            ))
        });
        // Same-name and same-arity overloads can have different bounds,
        // results and effects. Only reuse the exact immutable declaration.
        let Some(member) = provider
            .named(&signature.name)
            .iter()
            .find(|member| std::ptr::eq(member.signature, signature))
        else {
            return context.parse(signature).map(Cow::Owned);
        };
        member
            .scheme
            .get_or_init(|| context.parse(signature).map(Box::new))
            .as_deref()
            .map(Cow::Borrowed)
    }

    fn public<'a>(
        &'a self,
        interface: &'a ModuleInterface,
        name: &str,
        arity: Option<usize>,
    ) -> Vec<&'a FunctionSignature> {
        let Some(provider) = self.provider(interface) else {
            return public_function_signatures(interface, name, arity);
        };
        let mut selected = Vec::new();
        let mut has_overloads = false;
        // Overload metadata precedes compatibility entries in the index.
        for member in provider.named(name) {
            if member.signature.public && arity.is_none_or(|n| member.arities.contains(&n)) {
                if !member.overload && has_overloads {
                    break;
                }
                has_overloads |= member.overload;
                selected.push(member.signature);
            }
        }
        selected
    }
}
