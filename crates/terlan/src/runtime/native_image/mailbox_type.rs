//! Type metadata shared by the compiler and VM for typed mailbox traffic.
//! The value codec uses the first three words. Matching also compares the
//! final two, which distinguish source types with identical storage.

#[cfg(any(test, feature = "native-codegen"))]
use super::managed::SemanticTypeId;
use super::TvmBoundaryType;

// New statuses keep an old frame's captures from being read as type words.
pub(crate) const SEND_TYPED: i32 = 37;
pub(crate) const RECEIVE_TYPED: i32 = 38;
pub(crate) const RECEIVE_SELECTED: i32 = 39;
pub(crate) const TYPE_WORDS: usize = 5;
pub(crate) const SEND_WORDS: usize = TYPE_WORDS + 2;
pub(crate) const SELECT_WORDS: usize = TYPE_WORDS + 3;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct MailboxType {
    storage: TvmBoundaryType,
    identity: [i64; 2],
}

impl From<TvmBoundaryType> for MailboxType {
    fn from(storage: TvmBoundaryType) -> Self {
        Self {
            storage,
            identity: [0; 2],
        }
    }
}

impl MailboxType {
    pub(crate) fn storage(&self) -> &TvmBoundaryType {
        &self.storage
    }

    pub(crate) fn is_refined(&self) -> bool {
        self.identity != [0; 2]
    }

    /// The zero pair is reserved for payloads identified by storage alone.
    #[cfg(any(test, feature = "native-codegen"))]
    pub(crate) fn for_source(storage: TvmBoundaryType, id: SemanticTypeId) -> Option<Self> {
        let bytes = id.bytes();
        let identity = [
            i64::from_le_bytes(bytes[..8].try_into().expect("low word")),
            i64::from_le_bytes(bytes[8..].try_into().expect("high word")),
        ];
        (identity != [0; 2]).then_some(Self { storage, identity })
    }

    #[cfg(any(test, feature = "native-codegen"))]
    pub(crate) fn transition_words(&self) -> [i64; TYPE_WORDS] {
        let [tag, lo, hi] = self.storage.transition_words();
        [tag, lo, hi, self.identity[0], self.identity[1]]
    }

    pub(crate) fn decode(words: &[i64]) -> Result<Self, String> {
        let [tag, lo, hi, first, second] = words else {
            return Err(
                "error[tvm.transition.boundary_type]: invalid mailbox header length".into(),
            );
        };
        let storage = TvmBoundaryType::from_transition_words(&[*tag, *lo, *hi])?;
        Ok(Self {
            storage,
            identity: [*first, *second],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_identity_is_independent_of_storage_identity() {
        let id = SemanticTypeId::from_canonical("app.Test.Mode").unwrap();
        for storage in [
            TvmBoundaryType::Int,
            TvmBoundaryType::Atom,
            TvmBoundaryType::String,
            TvmBoundaryType::Managed([7; 16]),
        ] {
            let route = MailboxType::for_source(storage.clone(), id).unwrap();
            let words = route.transition_words();
            assert_eq!(MailboxType::decode(&words).unwrap(), route);
            assert_eq!(&words[..3], &storage.transition_words());
            assert_ne!(MailboxType::from(storage.clone()), route);
            assert!(MailboxType::decode(&words[..3]).is_err());
            assert!(TvmBoundaryType::from_transition_words(&words).is_err());
        }
        assert!(MailboxType::decode(&[2, 42, 0, 0, 0]).is_err());
        assert!(
            MailboxType::for_source(TvmBoundaryType::Int, SemanticTypeId::from_bytes([0; 16]))
                .is_none()
        );
    }
}
