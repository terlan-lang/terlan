//! Immutable aggregate layouts admitted with one native executable image.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::runtime::native_image::{TvmManagedCollectionDescriptor, TvmManagedLayoutDescriptor};

use super::{
    decode_aggregate_layout, decode_collection_layout, ActorHeap, AtomIndex, AtomTable,
    ManagedAggregateDescriptor, ManagedCollectionDescriptor, ManagedMemoryError, SemanticTypeId,
    TvmRef,
};

/// Canonical fixed layouts grouped by their shared semantic type identity.
#[derive(Debug, Default)]
pub(crate) struct ManagedLayoutRegistry {
    /// Ordered active layouts for every aggregate semantic identity.
    layouts: BTreeMap<SemanticTypeId, Box<[Arc<ManagedAggregateDescriptor>]>>,
    /// Exact compiler-emitted ABI layouts decoded once when the image is admitted.
    aggregate_abi: HashMap<Vec<u8>, Arc<ManagedAggregateDescriptor>>,
    /// Unique collection schema for every admitted collection semantic identity.
    collections: BTreeMap<SemanticTypeId, Arc<ManagedCollectionDescriptor>>,
    /// Finite image-local atom identities shared by every actor heap.
    atoms: AtomTable,
}

impl ManagedLayoutRegistry {
    /// Decodes the already admitted image table into immutable runtime descriptors.
    pub(crate) fn from_image(
        layouts: &[TvmManagedLayoutDescriptor],
        collections: &[TvmManagedCollectionDescriptor],
        atoms: &[String],
    ) -> Result<Self, String> {
        let mut grouped = BTreeMap::<SemanticTypeId, Vec<Arc<ManagedAggregateDescriptor>>>::new();
        let mut aggregate_abi = HashMap::new();
        for layout in layouts {
            let semantic = SemanticTypeId::from_bytes(layout.semantic_id);
            let descriptor = Arc::new(
                decode_aggregate_layout(&layout.encoded_layout)
                    .map_err(|error| format!("error[managed_layout_registry.decode]: {error}"))?,
            );
            if descriptor.managed().semantic_id() != semantic {
                return Err(
                    "error[managed_layout_registry.identity]: aggregate layout identity mismatch"
                        .to_string(),
                );
            }
            let descriptors = grouped.entry(semantic).or_default();
            if !descriptors
                .iter()
                .any(|existing| existing.as_ref() == descriptor.as_ref())
            {
                descriptors.push(Arc::clone(&descriptor));
            }
            aggregate_abi
                .entry(layout.encoded_layout.clone())
                .or_insert(descriptor);
        }
        let mut decoded_collections = BTreeMap::new();
        for collection in collections {
            let semantic = SemanticTypeId::from_bytes(collection.semantic_id);
            let descriptor = Arc::new(
                decode_collection_layout(&collection.encoded_layout).map_err(|error| {
                    format!(
                        "error[managed_layout_registry.collection_decode]: {error}; semantic={:?}; encoded_bytes={}",
                        collection.semantic_id,
                        collection.encoded_layout.len(),
                    )
                })?,
            );
            if descriptor.semantic_id() != semantic {
                return Err(
                    "error[managed_layout_registry.collection_identity]: collection schema identity mismatch"
                        .to_string(),
                );
            }
            if decoded_collections.insert(semantic, descriptor).is_some() {
                return Err(
                    "error[managed_layout_registry.collection_duplicate]: duplicate collection schema"
                        .to_string(),
                );
            }
        }
        Ok(Self {
            layouts: grouped
                .into_iter()
                .map(|(semantic, descriptors)| (semantic, descriptors.into_boxed_slice()))
                .collect(),
            aggregate_abi,
            collections: decoded_collections,
            atoms: AtomTable::new(atoms.iter().cloned())
                .map_err(|error| format!("error[managed_layout_registry.atoms]: {error}"))?,
        })
    }

    /// Returns the descriptor decoded when this exact ABI layout was admitted.
    pub(crate) fn aggregate_for_abi(
        &self,
        encoded: &[u8],
    ) -> Option<&Arc<ManagedAggregateDescriptor>> {
        self.aggregate_abi.get(encoded)
    }

    /// Borrows the finite compiler-declared atom vocabulary of this image.
    pub(crate) fn atom_identities(&self) -> impl ExactSizeIterator<Item = &str> {
        self.atoms.identities()
    }

    /// Resolves public atom text into its compact image-local index.
    pub(crate) fn atom_index(&self, identity: &str) -> Result<AtomIndex, ManagedMemoryError> {
        self.atoms.index(identity)
    }

    /// Resolves one compact image-local atom index into public atom text.
    pub(crate) fn atom_identity(&self, index: AtomIndex) -> Result<&str, ManagedMemoryError> {
        self.atoms.identity(index)
    }

    /// Returns one admitted collection schema by exact semantic identity.
    pub(crate) fn collection(
        &self,
        semantic: SemanticTypeId,
    ) -> Option<&Arc<ManagedCollectionDescriptor>> {
        self.collections.get(&semantic)
    }

    /// Returns deterministic collection identities for runtime diagnostics.
    pub(crate) fn collection_inventory(&self) -> Vec<([u8; 16], &str)> {
        self.collections
            .iter()
            .map(|(semantic, descriptor)| (semantic.bytes(), descriptor.canonical_type()))
            .collect()
    }

    /// Returns every admitted active layout for one semantic type.
    pub(crate) fn layouts(&self, semantic: SemanticTypeId) -> &[Arc<ManagedAggregateDescriptor>] {
        self.layouts
            .get(&semantic)
            .map(Box::as_ref)
            .unwrap_or_default()
    }

    /// Resolves the exact active layout attached to one live aggregate object.
    pub(crate) fn layout_for_reference(
        &self,
        heap: &ActorHeap,
        semantic: SemanticTypeId,
        reference: TvmRef<()>,
    ) -> Result<&ManagedAggregateDescriptor, String> {
        let actual = heap
            .descriptor(reference)
            .map_err(|error| format!("error[managed_layout_registry.reference]: {error}"))?;
        if actual.semantic_id() != semantic {
            return Err(
                "error[managed_layout_registry.reference]: managed semantic identity mismatch"
                    .to_string(),
            );
        }
        self.layouts(semantic)
            .iter()
            .find(|layout| layout.managed().fingerprint() == actual.fingerprint())
            .map(Arc::as_ref)
            .ok_or_else(|| {
                let admitted = self
                    .layouts(semantic)
                    .iter()
                    .map(|layout| {
                        (
                            layout.canonical_type(),
                            layout.variant_name(),
                            layout.managed().fingerprint(),
                        )
                    })
                    .collect::<Vec<_>>();
                format!(
                    "error[managed_layout_registry.layout]: live aggregate has no admitted layout; semantic={:?}; actual={:?}; admitted={admitted:?}",
                    semantic.bytes(),
                    actual.fingerprint(),
                )
            })
    }
}
