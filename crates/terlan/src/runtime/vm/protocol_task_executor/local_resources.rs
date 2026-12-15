//! Fast owner-local protocol resources with cold multi-generation retention.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};

use mio::Token;

thread_local! {
    static OWNER_LOCAL_SCHEDULED: RefCell<VecDeque<Token>> =
        const { RefCell::new(VecDeque::new()) };
}

pub(super) fn push_owner_local_scheduled(token: Token) {
    OWNER_LOCAL_SCHEDULED.with(|scheduled| scheduled.borrow_mut().push_back(token));
}

pub(super) fn pop_owner_local_scheduled() -> Option<Token> {
    OWNER_LOCAL_SCHEDULED.with(|scheduled| scheduled.borrow_mut().pop_front())
}

pub(super) fn has_owner_local_scheduled() -> bool {
    OWNER_LOCAL_SCHEDULED.with(|scheduled| !scheduled.borrow().is_empty())
}

#[derive(Default)]
pub(super) struct VmProtocolLocalResources {
    pub(super) active: Option<VmProtocolLocalResource>,
    pub(super) inactive: BTreeMap<(TypeId, u64), VmProtocolLocalResource>,
}

type ResourceCleanup = Box<dyn Fn(&mut dyn Any) -> Result<(), String>>;

pub(super) struct VmProtocolLocalResource {
    key: (TypeId, u64),
    value: Box<dyn Any>,
    cleanup: Option<ResourceCleanup>,
}

impl VmProtocolLocalResources {
    pub(super) fn with_resource_cleanup<T: 'static, R>(
        &mut self,
        identity: u64,
        initialize: impl FnOnce() -> Result<T, String>,
        cleanup: fn(&mut T) -> Result<(), String>,
        use_resource: impl FnOnce(&mut T) -> Result<R, String>,
    ) -> Result<R, String> {
        self.with_resource(identity, initialize, |_| Ok(()))?;
        let resource = self.active.as_mut().expect("resource just admitted");
        if resource.cleanup.is_none() {
            resource.cleanup = Some(Box::new(move |value| {
                cleanup(value.downcast_mut::<T>().expect("registered resource type"))
            }));
        }
        use_resource(
            resource
                .value
                .downcast_mut::<T>()
                .expect("admitted resource type"),
        )
    }

    pub(super) fn cleanup(&mut self) -> Result<(), String> {
        let mut result = Ok(());
        for resource in self.active.iter_mut().chain(self.inactive.values_mut()) {
            if let Some(cleanup) = &resource.cleanup {
                if let Err(error) = cleanup(resource.value.as_mut()) {
                    result = Err(error);
                }
            }
        }
        result
    }

    pub(super) fn with_resource<T: 'static, R>(
        &mut self,
        identity: u64,
        initialize: impl FnOnce() -> Result<T, String>,
        use_resource: impl FnOnce(&mut T) -> Result<R, String>,
    ) -> Result<R, String> {
        let key = (TypeId::of::<T>(), identity);
        if self.active.as_ref().is_none_or(|active| active.key != key) {
            let resource = match self.inactive.remove(&key) {
                Some(value) => value,
                None => VmProtocolLocalResource {
                    key,
                    value: Box::new(initialize()?),
                    cleanup: None,
                },
            };
            if let Some(previous) = self.active.replace(resource) {
                self.inactive.insert(previous.key, previous);
            }
        }
        let resource = self
            .active
            .as_mut()
            .and_then(|active| active.value.downcast_mut::<T>())
            .ok_or_else(|| {
                format!(
                    "error[vm.protocol_resource]: identity {identity} has a different resource type"
                )
            })?;
        use_resource(resource)
    }

    pub(super) fn with_existing_resource<T: 'static, R>(
        &mut self,
        identity: u64,
        use_resource: impl FnOnce(&mut T) -> Result<R, String>,
    ) -> Result<R, String> {
        let key = (TypeId::of::<T>(), identity);
        if self.active.as_ref().is_none_or(|active| active.key != key) {
            let resource = self.inactive.remove(&key).ok_or_else(|| {
                format!(
                    "error[vm.protocol_resource_missing]: owner-local resource {identity} was retired"
                )
            })?;
            if let Some(previous) = self.active.replace(resource) {
                self.inactive.insert(previous.key, previous);
            }
        }
        let resource = self
            .active
            .as_mut()
            .and_then(|active| active.value.downcast_mut::<T>())
            .ok_or_else(|| {
                format!(
                    "error[vm.protocol_resource]: identity {identity} has a different resource type"
                )
            })?;
        use_resource(resource)
    }

    pub(super) fn retire(&mut self, identity: u64) {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.key.1 == identity)
        {
            self.active = None;
        }
        self.inactive
            .retain(|(_, resource_identity), _| *resource_identity != identity);
    }
}
