//! Cross-target regression coverage for image-local function and data relocations.

use cranelift_codegen::ir::{types, Function, InstBuilder, UserFuncName};
use cranelift_codegen::Context;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{DataDescription, Linkage, Module};

use super::super::NativeCodegenPolicy;
use super::setup::{declare_image_data_in_func, declare_image_func_in_func, object_module_for_isa};

#[cfg(target_arch = "aarch64")]
#[test]
fn image_local_function_calls_emit_on_windows_aarch64_coff() {
    check_windows_image("aarch64-pc-windows-msvc");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn image_local_function_calls_emit_on_windows_x86_64_coff() {
    check_windows_image("x86_64-pc-windows-msvc");
}

fn check_windows_image(target: &str) {
    let isa = cranelift_codegen::isa::lookup_by_name(target).expect("Windows target ISA");
    let mut module =
        object_module_for_isa("windows_image_call", NativeCodegenPolicy::Development, isa)
            .expect("Windows object module");
    let signature = module.make_signature();
    let callee = module
        .declare_function("image_callee", Linkage::Local, &signature)
        .expect("declare image callee");
    let caller = module
        .declare_function("image_caller", Linkage::Export, &signature)
        .expect("declare image caller");
    let data = module
        .declare_data("image_data", Linkage::Local, false, false)
        .expect("declare image data");
    let mut data_description = DataDescription::new();
    data_description.define(vec![1_u8].into_boxed_slice());
    module
        .define_data(data, &data_description)
        .expect("define image data");

    define_return_only_function(&mut module, callee, signature.clone());

    let mut context = Context::new();
    context.func = Function::with_name_signature(UserFuncName::user(0, caller.as_u32()), signature);
    let mut frontend_context = FunctionBuilderContext::new();
    {
        let mut builder = FunctionBuilder::new(&mut context.func, &mut frontend_context);
        let entry = builder.create_block();
        builder.switch_to_block(entry);
        let data_global = declare_image_data_in_func(&mut module, data, builder.func);
        let _data_pointer = builder.ins().symbol_value(types::I64, data_global);
        let callee_ref = declare_image_func_in_func(&mut module, callee, builder.func);
        builder.ins().call(callee_ref, &[]);
        builder.ins().return_(&[]);
        builder.seal_all_blocks();
        builder.finalize(module.target_config());
    }
    module
        .define_function(caller, &mut context)
        .expect("define image caller");

    let object = module.finish().emit().expect("emit Windows COFF");
    assert!(!object.is_empty(), "Windows object must not be empty");
}

fn define_return_only_function(
    module: &mut cranelift_object::ObjectModule,
    function_id: cranelift_module::FuncId,
    signature: cranelift_codegen::ir::Signature,
) {
    let mut context = Context::new();
    context.func =
        Function::with_name_signature(UserFuncName::user(0, function_id.as_u32()), signature);
    let mut frontend_context = FunctionBuilderContext::new();
    {
        let mut builder = FunctionBuilder::new(&mut context.func, &mut frontend_context);
        let entry = builder.create_block();
        builder.switch_to_block(entry);
        builder.ins().return_(&[]);
        builder.seal_all_blocks();
        builder.finalize(module.target_config());
    }
    module
        .define_function(function_id, &mut context)
        .expect("define image callee");
}
