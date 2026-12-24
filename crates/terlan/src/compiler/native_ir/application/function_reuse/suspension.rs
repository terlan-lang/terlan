//! Reuse only the local lowering, before profile composition and recursive
//! refinement. Every hit still flows through convergence and final validation.
use super::super::super::reuse_encoding::{encode, MAX_ENTRY};
use super::*;

const MAX_TOTAL: usize = 32 * 1024 * 1024;

#[derive(Default)]
pub(in crate::compiler::native_ir::application) struct SuspensionCache {
    prior: BTreeMap<String, String>,
    current: BTreeMap<String, String>,
    bytes: usize,
    restored: HashSet<u64>,
}

impl SuspensionCache {
    pub(super) fn new(prior: BTreeMap<String, String>) -> Self {
        Self {
            prior,
            ..Self::default()
        }
    }

    pub(super) fn finish(self) -> BTreeMap<String, String> {
        self.current
    }

    pub(super) fn hits(&self) -> usize {
        self.restored.len()
    }

    fn keep(&mut self, key: String, encoded: String) {
        let bytes = key.len() + encoded.len();
        if bytes <= MAX_TOTAL.saturating_sub(self.bytes) && !self.current.contains_key(&key) {
            self.current.insert(key, encoded);
            self.bytes += bytes;
        }
    }
}

/// Callers share immutable profile data during convergence. Keep only the
/// last profile per dependency. Retaining the Arcs prevents address reuse
/// and also distinguishes recursive seeds from refined profiles.
#[derive(Default)]
pub(in crate::compiler::native_ir::application) struct ProfileDigests {
    latest: HashMap<usize, (ComposedCallProfile, String)>,
    tails: TailDigests,
    unrestricted: Option<(u64, Option<String>)>,
}

impl ProfileDigests {
    /// A generation belongs to the full callback table. Restricted views
    /// differ between callers even within a single generation.
    pub(in crate::compiler::native_ir::application) fn unrestricted(
        &mut self,
        generation: u64,
        profiles: &super::super::super::call_composition::DynamicCallProfiles,
    ) -> Option<String> {
        if let Some((previous, key)) = &self.unrestricted {
            if *previous == generation {
                return key.clone();
            }
        }
        let key = dynamic_digest(profiles);
        self.unrestricted = Some((generation, key.clone()));
        key
    }

    fn fingerprint(&mut self, index: usize, profile: &ComposedCallProfile) -> Option<String> {
        if let Some((previous, key)) = self.latest.get(&index) {
            if Arc::ptr_eq(&previous.continuations, &profile.continuations)
                && Arc::ptr_eq(&previous.entries, &profile.entries)
                && Arc::ptr_eq(&previous.tail_entries, &profile.tail_entries)
            {
                return Some(key.clone());
            }
        }
        let key = self.tails.profile_digest(profile)?;
        self.latest.insert(index, (profile.clone(), key.clone()));
        Some(key)
    }
}

/// Each target can appear in many transitive profiles. Its allocation
/// identifies an immutable list only within this compilation. Persist the
/// content digest, never the pointer. A weak reference prevents address
/// reuse without retaining captures from a superseded generation.
struct CaptureDigest {
    source: std::sync::Weak<Vec<(u64, usize)>>,
    key: Arc<str>,
}

#[derive(Default)]
struct TailDigests {
    latest: HashMap<usize, CaptureDigest>,
}

impl TailDigests {
    fn captures(&mut self, target: usize, captures: &Arc<Vec<(u64, usize)>>) -> Option<Arc<str>> {
        if let Some(previous) = self.latest.get(&target) {
            if previous.source.as_ptr() == Arc::as_ptr(captures) {
                return Some(Arc::clone(&previous.key));
            }
        }
        let key: Arc<str> = digest(captures.as_ref())?.into();
        self.latest.insert(
            target,
            CaptureDigest {
                source: Arc::downgrade(captures),
                key: Arc::clone(&key),
            },
        );
        Some(key)
    }

    fn profile_digest(&mut self, profile: &ComposedCallProfile) -> Option<String> {
        let mut tails = BTreeMap::new();
        for (&target, captures) in profile.tail_entries.entries() {
            tails.insert(target, self.captures(target, captures)?);
        }
        digest(&(
            "suspension-profile-v2",
            profile.continuations.as_ref(),
            profile.entries.as_ref(),
            tails,
        ))
    }
}

/// Hash the exact restricted target set seen by the lowerer, including
/// captures' callable ABI and all composed continuation bodies. Hash-map
/// iteration order has no meaning, but target order within a signature does.
pub(in crate::compiler::native_ir::application) fn dynamic_digest(
    profiles: &super::super::super::call_composition::DynamicCallProfiles,
) -> Option<String> {
    let mut tails = TailDigests::default();
    let mut rows = Vec::with_capacity(profiles.len());
    for (signature, targets) in profiles {
        let mut values = Vec::with_capacity(targets.len());
        for target in targets {
            values.push((
                target.export_id,
                &target.source,
                tails.profile_digest(&target.profile)?,
            ));
        }
        rows.push(digest(&(&signature.parameters, signature.result, values))?);
    }
    rows.sort_unstable();
    digest(&rows)
}

type StoredLowering = (
    NativeFunction,
    Vec<NativeContinuation>,
    Vec<NativeFunction>,
    Vec<u64>,
);

impl Branch<'_> {
    /// Use the actual profiles seen by lowering, including recursive seeds.
    /// Generation counters are valid only within the current invocation.
    pub(in crate::compiler::native_ir::application) fn with_profiles(
        mut self,
        dependencies: &[usize],
        profiles: &HashMap<usize, ComposedCallProfile>,
        keys: &mut ProfileDigests,
    ) -> Option<Self> {
        let mut inputs = Vec::with_capacity(dependencies.len());
        for &index in dependencies {
            let key = match profiles.get(&index) {
                Some(profile) => Some(keys.fingerprint(index, profile)?),
                None => None,
            };
            inputs.push((index, key));
        }
        self.input = digest(&(&self.input, inputs))?;
        Some(self)
    }

    pub(in crate::compiler::native_ir::application) fn restore_suspension(
        &self,
    ) -> Option<StoredLowering> {
        let mut cache = self.reuse.suspension.lock().ok()?;
        let encoded = cache.prior.remove(&self.input)?;
        if encoded.len() > MAX_ENTRY {
            return None;
        }
        let result: StoredLowering =
            crate::support::deserialize_json_with_depth_limit(encoded.as_bytes()).ok()?;
        if result.0.export_id != self.id
            || !result.3.windows(2).all(|pair| pair[0] < pair[1])
            || result.3.binary_search(&self.id).is_err()
            || result
                .2
                .iter()
                .any(|lifted| result.3.binary_search(&lifted.export_id).is_err())
            || result
                .1
                .iter()
                .any(|continuation| result.3.binary_search(&continuation.id).is_err())
        {
            return None;
        }
        cache.restored.insert(self.id);
        cache.keep(self.input.clone(), encoded);
        Some(result)
    }

    pub(in crate::compiler::native_ir::application) fn record_suspension(
        self,
        function: &NativeFunction,
        continuations: &[NativeContinuation],
        lifted: &[NativeFunction],
        ids: &HashSet<u64>,
    ) {
        // Interning can merge continuations, but the original identities
        // must still participate in application-wide collision checks.
        let mut ids = ids.iter().copied().collect::<Vec<_>>();
        ids.sort_unstable();
        if let Ok(mut cache) = self.reuse.suspension.lock() {
            cache.restored.remove(&self.id);
            if let Some(encoded) = encode(&(function, continuations, lifted, ids)) {
                cache.keep(self.input, encoded);
            }
        }
    }
}

#[test]
fn profile_keys_follow_replaced_inputs_and_recursive_seeds() {
    use crate::compiler::native_ir::{call_composition::ComposedContinuationProfile, NativeExpr};
    let mut keys = ProfileDigests::default();
    let seed = ComposedCallProfile {
        entries: Arc::new(vec![7]),
        tail_entries: Arc::new(HashMap::from([(4, vec![(7, 1)]), (3, vec![(7, 2)])]).into()),
        continuations: Arc::new(vec![ComposedContinuationProfile {
            id: 7,
            source_span: None,
            params: vec![],
            body: NativeExpr::Int(1),
            completion_result: false,
        }]),
    };
    let original = keys.fingerprint(2, &seed).unwrap();
    assert_eq!(original, keys.fingerprint(2, &seed.clone()).unwrap());
    let mut refined = seed.clone();
    refined.tail_entries = Arc::new(HashMap::from([(3, vec![(7, 2)]), (4, vec![(7, 1)])]).into());
    assert_eq!(original, keys.fingerprint(2, &refined).unwrap());
    Arc::make_mut(&mut refined.tail_entries)
        .entries_mut()
        .remove(&4);
    let tails = keys.fingerprint(2, &refined).unwrap();
    assert_ne!(original, tails);
    Arc::make_mut(&mut refined.entries).push(9);
    let entries = keys.fingerprint(2, &refined).unwrap();
    assert_ne!(entries, tails);
    Arc::make_mut(&mut refined.continuations)[0].body = NativeExpr::Int(2);
    assert_ne!(keys.fingerprint(2, &refined).unwrap(), entries);
    assert_eq!(original, keys.fingerprint(2, &seed).unwrap());
    assert_eq!(keys.latest.len(), 1);
}

#[test]
fn shared_captures_reuse_only_the_same_immutable_input() {
    let mut keys = TailDigests::default();
    let mut captures = Arc::new(vec![(5, 1), (7, 2)]);
    let first = keys.captures(3, &captures).unwrap();
    assert!(Arc::ptr_eq(&first, &keys.captures(3, &captures).unwrap()));
    let old = Arc::downgrade(&captures);
    Arc::make_mut(&mut captures)[1].1 += 1;
    assert!(old.upgrade().is_none());
    let changed = keys.captures(3, &captures).unwrap();
    assert_ne!(first, changed);
    Arc::make_mut(&mut captures).reverse();
    assert_ne!(changed, keys.captures(3, &captures).unwrap());
    assert_eq!(
        first,
        keys.captures(3, &Arc::new(vec![(5, 1), (7, 2)])).unwrap()
    );
    assert_eq!(keys.latest.len(), 1);
}

#[test]
fn callback_keys_track_target_identity_and_profile_contents() {
    use crate::compiler::native_ir::{
        call_composition::{DynamicCallSignature, DynamicTargetProfile},
        NativeType,
    };
    let signature = DynamicCallSignature {
        parameters: vec![NativeType::Int],
        result: NativeType::Int,
    };
    let target = DynamicTargetProfile {
        export_id: 17,
        source: "test.callback/1".into(),
        profile: ComposedCallProfile::pure(),
    };
    let mut targets = HashMap::from([(signature.clone(), vec![target])]);
    let mut keys = ProfileDigests::default();
    let original = keys.unrestricted(0, &targets).unwrap();
    assert_eq!(keys.unrestricted(0, &targets).unwrap(), original);
    assert_ne!(dynamic_digest(&HashMap::new()).unwrap(), original);
    targets.get_mut(&signature).unwrap()[0].export_id = 19;
    assert_ne!(original, keys.unrestricted(1, &targets).unwrap());
    let target = &mut targets.get_mut(&signature).unwrap()[0];
    target.export_id = 17;
    Arc::make_mut(&mut target.profile.entries).push(42);
    assert_ne!(original, keys.unrestricted(2, &targets).unwrap());
    assert_eq!(keys.unrestricted(2, &targets), dynamic_digest(&targets));
}
