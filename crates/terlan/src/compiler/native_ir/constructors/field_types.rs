use crate::runtime::native_image::managed::{
    managed_binary_semantic_id, managed_bytes_semantic_id, managed_string_semantic_id,
    ManagedFieldType,
};

use super::NativeType;

/// Resolves one managed physical field category into its NativeIR word kind.
pub(super) fn native_field_type(field: ManagedFieldType) -> NativeType {
    match field {
        ManagedFieldType::Unit => NativeType::Unit,
        ManagedFieldType::Bool => NativeType::Bool,
        ManagedFieldType::Int => NativeType::Int,
        ManagedFieldType::Float => NativeType::Float,
        ManagedFieldType::Atom => NativeType::Atom,
        ManagedFieldType::Reference(identity) if identity == managed_string_semantic_id() => {
            NativeType::StringRef
        }
        ManagedFieldType::Reference(identity) if identity == managed_bytes_semantic_id() => {
            NativeType::BytesRef
        }
        ManagedFieldType::Reference(identity) if identity == managed_binary_semantic_id() => {
            NativeType::BinaryRef
        }
        ManagedFieldType::Reference(identity) => NativeType::ManagedRef(identity),
    }
}

/// Admit the compiler's value kinds through the same ABI as the VM.
pub(crate) fn managed_field_type(native: NativeType) -> Result<ManagedFieldType, String> {
    ManagedFieldType::from_boundary(&native.boundary_type()).ok_or_else(|| {
        format!("error[native_ir.constructor_type]: no field representation for {native:?}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::native_image::{managed::SemanticTypeId, TvmBoundaryType};

    #[test]
    fn field_storage_preserves_native_and_boundary_identities() {
        let custom = SemanticTypeId::from_canonical("provider.Record").unwrap();
        for (native, field) in [
            (NativeType::Unit, ManagedFieldType::Unit),
            (NativeType::Bool, ManagedFieldType::Bool),
            (NativeType::Int, ManagedFieldType::Int),
            (NativeType::Float, ManagedFieldType::Float),
            (NativeType::Atom, ManagedFieldType::Atom),
            (
                NativeType::StringRef,
                ManagedFieldType::Reference(
                    SemanticTypeId::from_canonical("std.core.String").unwrap(),
                ),
            ),
            (
                NativeType::BytesRef,
                ManagedFieldType::Reference(
                    SemanticTypeId::from_canonical("std.binary.Bytes").unwrap(),
                ),
            ),
            (
                NativeType::BinaryRef,
                ManagedFieldType::Reference(
                    SemanticTypeId::from_canonical("std.binary.Binary").unwrap(),
                ),
            ),
            (
                NativeType::ManagedRef(custom),
                ManagedFieldType::Reference(custom),
            ),
        ] {
            let abi = native.boundary_type();
            assert_eq!(ManagedFieldType::from_boundary(&abi), Some(field));
            assert_eq!(managed_field_type(native), Ok(field));
            assert_eq!(native_field_type(field), native);
            assert_eq!(
                abi.is_managed_reference(),
                matches!(field, ManagedFieldType::Reference(_))
            );
        }
        for unsupported in [TvmBoundaryType::Json, TvmBoundaryType::NativeResource(7)] {
            assert_eq!(ManagedFieldType::from_boundary(&unsupported), None);
        }
    }
}
