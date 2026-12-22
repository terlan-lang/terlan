//! Managed-allocation lowering for direct-AOT native functions.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use cranelift_codegen::ir::{
    types, AbiParam, Block, BlockArg, InstBuilder, Signature, StackSlotData, StackSlotKind, Value,
};
use cranelift_frontend::FunctionBuilder;
use cranelift_module::{DataDescription, DataId, Linkage, Module};
use cranelift_object::ObjectModule;

use super::super::{status, NativeModule};
use super::setup::declare_image_data_in_func;

/// Immutable image metadata shared by the ABI fingerprint and every object.
/// Only the Cranelift data IDs below are local to an object.
pub(super) struct ManagedInventory {
    pub(super) admitted: BTreeSet<Arc<[u8]>>,
    pub(super) atom_words: Arc<BTreeMap<String, i64>>,
}

impl ManagedInventory {
    pub(super) fn new(natives: &[NativeModule]) -> Result<Self, String> {
        let admitted = natives
            .iter()
            .flat_map(|native| native.managed_layouts.iter().cloned())
            .collect();
        let atom_words = natives
            .iter()
            .flat_map(|native| &native.atoms)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .enumerate()
            .map(|(index, identity)| {
                i64::try_from(index)
                    .map(|index| (identity.clone(), index))
                    .map_err(|_| {
                        "error[cranelift.atom_table]: atom index exceeds native word".to_string()
                    })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            admitted,
            atom_words: Arc::new(atom_words),
        })
    }
}

/// Aggregate descriptors admitted for one native object.
pub(super) struct ManagedLayouts {
    encoded: HashMap<Arc<[u8]>, DataId>,
    atom_words: Arc<BTreeMap<String, i64>>,
}

impl ManagedLayouts {
    /// Inventories every constructor descriptor admitted to generated functions.
    pub(super) fn declare(
        module: &mut ObjectModule,
        natives: &[NativeModule],
    ) -> Result<Self, String> {
        let bodies = natives.iter().flat_map(|native| {
            native
                .functions
                .iter()
                .map(|function| &function.body)
                .chain(
                    native
                        .continuations
                        .iter()
                        .map(|continuation| &continuation.body),
                )
        });
        Self::declare_bodies(module, &ManagedInventory::new(natives)?, bodies)
    }

    /// Data symbols are object-local. Only bodies defined or inlined in this
    /// unit need data, while admission and atom numbering remain image-wide.
    pub(super) fn declare_bodies<'a>(
        module: &mut ObjectModule,
        inventory: &ManagedInventory,
        bodies: impl Iterator<Item = &'a super::super::NativeExpr>,
    ) -> Result<Self, String> {
        let mut layouts = Vec::<Arc<[u8]>>::new();
        for body in bodies {
            body.collect_managed_encodings(&mut layouts);
        }
        for layout in &layouts {
            if inventory.admitted.contains(layout) {
                continue;
            }
            let Ok(descriptor) =
                crate::runtime::native_image::managed::decode_aggregate_layout(layout)
            else {
                continue;
            };
            return Err(format!(
                "error[cranelift.managed_layout_metadata]: body layout `{}` variant {:?} with fields {:?} is absent from image metadata",
                descriptor.canonical_type(),
                descriptor.variant_name(),
                descriptor
                    .fields()
                    .iter()
                    .map(|field| (field.name(), field.field_type()))
                    .collect::<Vec<_>>()
            ));
        }
        let mut encoded = HashMap::new();
        for (index, layout) in layouts.into_iter().enumerate() {
            if encoded.contains_key(&layout) {
                continue;
            }
            let mut description = DataDescription::new();
            description.define(layout.to_vec().into_boxed_slice());
            description.set_align(1);
            let data = module
                .declare_data(
                    &format!("terlan_managed_encoding_{index}"),
                    Linkage::Local,
                    false,
                    false,
                )
                .map_err(|error| format!("error[cranelift.managed_data_declare]: {error}"))?;
            module
                .define_data(data, &description)
                .map_err(|error| format!("error[cranelift.managed_data_define]: {error}"))?;
            encoded.insert(layout, data);
        }
        Ok(Self {
            encoded,
            atom_words: Arc::clone(&inventory.atom_words),
        })
    }

    /// Confirms that one encoded aggregate layout belongs to the admitted object.
    fn admit(&self, layout: &Arc<[u8]>) -> Result<DataId, String> {
        self.encoded.get(layout).copied().ok_or_else(|| {
            "error[cranelift.managed_layout]: constructor layout was not inventoried".to_string()
        })
    }

    /// Resolves one semantic atom to the compact index of the emitted image.
    pub(super) fn atom_word(&self, identity: &str) -> Result<i64, String> {
        self.atom_words.get(identity).copied().ok_or_else(|| {
            format!("error[cranelift.atom_literal]: atom `{identity}` was not inventoried")
        })
    }
}

/// One admitted aggregate allocation emitted into generated code.
pub(super) struct ManagedAllocation<'a> {
    pub(super) encoded_layout: &'a Arc<[u8]>,
    pub(super) fields: &'a [Value],
}

/// VM-owned state required by the generated managed allocator callback.
pub(super) struct ManagedAllocationRuntime {
    pub(super) context: Value,
    pub(super) allocator: Value,
}

/// Emits one checked call to the VM-owned managed aggregate allocator.
pub(super) fn emit_managed_allocation(
    builder: &mut FunctionBuilder<'_>,
    module: &mut ObjectModule,
    layouts: &ManagedLayouts,
    allocation: ManagedAllocation<'_>,
    runtime: ManagedAllocationRuntime,
    error_block: Block,
) -> Result<Value, String> {
    let ManagedAllocation {
        encoded_layout,
        fields,
    } = allocation;
    let ManagedAllocationRuntime {
        context: runtime_context,
        allocator,
    } = runtime;
    let pointer = module.target_config().pointer_type();
    let allocator_missing =
        builder
            .ins()
            .icmp_imm_s(cranelift_codegen::ir::condcodes::IntCC::Equal, allocator, 0);
    branch_on_error(
        builder,
        allocator_missing,
        status::MANAGED_RUNTIME_UNAVAILABLE,
        error_block,
    );

    let field_bytes = fields.len().checked_mul(8).ok_or_else(|| {
        "error[cranelift.managed_fields]: aggregate field storage overflows usize".to_string()
    })?;
    let stack_bytes = u32::try_from(field_bytes.max(8)).map_err(|_| {
        "error[cranelift.managed_fields]: aggregate field storage exceeds u32".to_string()
    })?;
    let field_slot = builder.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        stack_bytes,
        3,
    ));
    for (index, field) in fields.iter().enumerate() {
        let offset = i32::try_from(index.saturating_mul(8)).map_err(|_| {
            "error[cranelift.managed_fields]: aggregate field offset exceeds i32".to_string()
        })?;
        builder
            .ins()
            .stack_store(pointer, *field, field_slot, offset);
    }
    let result_slot =
        builder.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
    let zero = builder.ins().iconst(types::I64, 0);
    builder.ins().stack_store(pointer, zero, result_slot, 0);

    let layout_data = layouts.admit(encoded_layout)?;
    let layout_global = declare_image_data_in_func(module, layout_data, builder.func);
    let layout_pointer = builder.ins().symbol_value(pointer, layout_global);
    let layout_length = i64::try_from(encoded_layout.len()).map_err(|_| {
        "error[cranelift.managed_layout]: descriptor length exceeds i64".to_string()
    })?;
    let layout_length = builder.ins().iconst(types::I64, layout_length);
    let fields_pointer = builder.ins().stack_addr(pointer, field_slot, 0);
    let field_count = i64::try_from(fields.len()).map_err(|_| {
        "error[cranelift.managed_fields]: aggregate field count exceeds i64".to_string()
    })?;
    let field_count = builder.ins().iconst(types::I64, field_count);
    let result_pointer = builder.ins().stack_addr(pointer, result_slot, 0);
    let signature = Signature {
        params: vec![
            AbiParam::new(pointer),
            AbiParam::new(pointer),
            AbiParam::new(types::I64),
            AbiParam::new(pointer),
            AbiParam::new(types::I64),
            AbiParam::new(pointer),
        ],
        returns: vec![AbiParam::new(types::I32)],
        call_conv: module.target_config().default_call_conv,
    };
    let signature = builder.import_signature(signature);
    let call = builder.ins().call_indirect(
        signature,
        allocator,
        &[
            runtime_context,
            layout_pointer,
            layout_length,
            fields_pointer,
            field_count,
            result_pointer,
        ],
    );
    let callback_status = builder.inst_results(call)[0];
    let failed = builder.ins().icmp_imm_s(
        cranelift_codegen::ir::condcodes::IntCC::NotEqual,
        callback_status,
        i64::from(status::OK),
    );
    let next = builder.create_block();
    let error = [BlockArg::Value(callback_status)];
    builder.ins().brif(failed, error_block, &error, next, &[]);
    builder.switch_to_block(next);
    let result = builder
        .ins()
        .stack_load(pointer, types::I64, result_slot, 0);
    if crate::runtime::native_image::managed::managed_abi_result_is_reference(encoded_layout) {
        builder.declare_value_needs_stack_map(result);
        let invalid_reference =
            builder
                .ins()
                .icmp_imm_s(cranelift_codegen::ir::condcodes::IntCC::Equal, result, 0);
        branch_on_error(
            builder,
            invalid_reference,
            status::INVALID_MANAGED_REFERENCE,
            error_block,
        );
    }
    Ok(result)
}

/// Routes a failed precondition to the native function's shared error block.
fn branch_on_error(
    builder: &mut FunctionBuilder<'_>,
    failed: Value,
    status: i32,
    error_block: Block,
) {
    let next = builder.create_block();
    let status = builder.ins().iconst(types::I32, i64::from(status));
    let error = [BlockArg::Value(status)];
    builder.ins().brif(failed, error_block, &error, next, &[]);
    builder.switch_to_block(next);
}
