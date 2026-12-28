use cranelift_codegen::entity::EntityRef;
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{types, AbiParam, InstBuilder, StackSlotData, StackSlotKind, Value};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{DataDescription, DataId, FuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use ling_mir::{MirFunc, MirInst, MirModule, ParallelKind, Terminator};
use ling_rt::{bin_op_code, unary_op_code};
use std::collections::HashMap;

pub struct CompiledProgram {
    module: JITModule,
    func_ids: HashMap<String, (FuncId, usize)>,
    pub clif_ir: String,
}

// SAFETY: CompiledProgram 在 finalize_definitions() 完成后，其 JIT 机器码内存区域完全只读，
// call_native 仅通过只读函数指针跳转执行，且所有运行时状态均隔离在调用线程的 thread_local RT_CTX 中。
unsafe impl Send for CompiledProgram {}
unsafe impl Sync for CompiledProgram {}

impl CompiledProgram {
    /// 将 Ling-MIR 编译为本地原生 x86_64/ARM64 机器码（Cranelift JIT 内存直跑）
    pub fn compile(mir: &MirModule) -> Result<Self, String> {
        let isa = build_host_isa(false)?;
        let mut jit_builder = JITBuilder::with_isa(isa, cranelift_module::default_libcall_names());
        register_runtime_symbols(&mut jit_builder);

        let mut module = JITModule::new(jit_builder);
        let (func_ids, clif_dump, _) = compile_all_functions(&mut module, mir)?;

        module
            .finalize_definitions()
            .map_err(|e| format!("JIT 链接定稿失败: {}", e))?;

        let compiled = Self {
            module,
            func_ids,
            clif_ir: clif_dump,
        };
        compiled.register_all_functions();
        Ok(compiled)
    }

    /// 将当前模块编译好的全部灵语函数注册到运行时回调表（供原生 GUI 按钮/键盘事件直接调用）
    pub fn register_all_functions(&self) {
        ling_rt::clear_registered_fns();
        for (name, &(func_id, param_count)) in &self.func_ids {
            let ptr = self.module.get_finalized_function(func_id);
            ling_rt::register_native_fn(name, ptr, param_count);
        }
    }

    /// 直接跳转到内存中的原生机器码执行目标函数（支持 0~3 个句柄参数）
    pub fn call_native(&self, func_name: &str, args: &[i64]) -> Result<i64, String> {
        let &(func_id, param_count) = self
            .func_ids
            .get(func_name)
            .ok_or_else(|| format!("找不到已编译函数 '{}'", func_name))?;
        let code_ptr = self.module.get_finalized_function(func_id);

        let g = |i: usize| args.get(i).copied().unwrap_or(0);

        let ret = unsafe {
            match param_count {
                0 => {
                    let f: extern "C" fn() -> i64 = std::mem::transmute(code_ptr);
                    f()
                }
                1 => {
                    let f: extern "C" fn(i64) -> i64 = std::mem::transmute(code_ptr);
                    f(g(0))
                }
                2 => {
                    let f: extern "C" fn(i64, i64) -> i64 = std::mem::transmute(code_ptr);
                    f(g(0), g(1))
                }
                3 => {
                    let f: extern "C" fn(i64, i64, i64) -> i64 = std::mem::transmute(code_ptr);
                    f(g(0), g(1), g(2))
                }
                4 => {
                    let f: extern "C" fn(i64, i64, i64, i64) -> i64 = std::mem::transmute(code_ptr);
                    f(g(0), g(1), g(2), g(3))
                }
                5 => {
                    let f: extern "C" fn(i64, i64, i64, i64, i64) -> i64 =
                        std::mem::transmute(code_ptr);
                    f(g(0), g(1), g(2), g(3), g(4))
                }
                6 => {
                    let f: extern "C" fn(i64, i64, i64, i64, i64, i64) -> i64 =
                        std::mem::transmute(code_ptr);
                    f(g(0), g(1), g(2), g(3), g(4), g(5))
                }
                n => return Err(format!("v0.2 入口函数暂最多支持 6 个参数，当前为 {}", n)),
            }
        };
        Ok(ret)
    }
}

/// 将 Ling-MIR 编译为原生 AOT 目标文件字节（.obj / .o），包含内嵌 MIR 元数据与原生 `main` 入口
pub fn compile_to_object(mir: &MirModule, entry_name: &str) -> Result<(Vec<u8>, String), String> {
    let isa = build_host_isa(true)?;
    let obj_builder =
        ObjectBuilder::new(isa, "ling_program", cranelift_module::default_libcall_names())
            .map_err(|e| format!("初始化 Cranelift ObjectBuilder 失败: {}", e))?;
    let mut module = ObjectModule::new(obj_builder);
    let ptr_ty = module.target_config().pointer_type();

    // 1. 编译模块内全部流程函数为原生机器码
    let (func_ids, mut clif_dump, mut str_pool) = compile_all_functions(&mut module, mir)?;

    let &(entry_func_id, entry_param_count) = func_ids
        .get(entry_name)
        .ok_or_else(|| format!("找不到入口流程 '{}'", entry_name))?;

    // 2. 将精简后的 MIR 元数据（模型/策略/结构/任务/工具 + 入口流程名与参数名）嵌入 .rodata
    let mut meta_only = mir.clone();
    let entry_stub = mir
        .functions
        .iter()
        .find(|f| f.name == entry_name)
        .map(|f| MirFunc {
            name: f.name.clone(),
            params: f.params.clone(),
            num_regs: 0,
            blocks: Vec::new(),
        });
    meta_only.functions = entry_stub.into_iter().collect();
    meta_only.tests.clear();
    let mir_json = serde_json::to_string(&meta_only)
        .map_err(|e| format!("序列化 MIR 元数据失败: {}", e))?;

    // 3. 声明 ling_rt_register_fn 与 ling_rt_aot_run
    let mut reg_fn_sig = module.make_signature();
    reg_fn_sig.params.push(AbiParam::new(ptr_ty));
    reg_fn_sig.params.push(AbiParam::new(ptr_ty));
    reg_fn_sig.params.push(AbiParam::new(ptr_ty));
    reg_fn_sig.params.push(AbiParam::new(types::I64));
    let reg_fn_id = module
        .declare_function("ling_rt_register_fn", Linkage::Import, &reg_fn_sig)
        .map_err(|e| format!("声明 ling_rt_register_fn 失败: {}", e))?;

    let mut aot_run_sig = module.make_signature();
    aot_run_sig.params.push(AbiParam::new(ptr_ty));
    aot_run_sig.params.push(AbiParam::new(ptr_ty));
    aot_run_sig.params.push(AbiParam::new(ptr_ty));
    aot_run_sig.params.push(AbiParam::new(types::I64));
    aot_run_sig.returns.push(AbiParam::new(types::I32));
    let aot_run_id = module
        .declare_function("ling_rt_aot_run", Linkage::Import, &aot_run_sig)
        .map_err(|e| format!("声明 ling_rt_aot_run 失败: {}", e))?;

    // 4. 生成原生 OS 入口函数 `main() -> i32`
    let mut main_sig = module.make_signature();
    main_sig.returns.push(AbiParam::new(types::I32));
    let main_id = module
        .declare_function("main", Linkage::Export, &main_sig)
        .map_err(|e| format!("声明原生入口 main 失败: {}", e))?;

    let mut ctx = module.make_context();
    ctx.func.signature = main_sig;
    let mut fb_ctx = FunctionBuilderContext::new();
    {
        let mut fb = FunctionBuilder::new(&mut ctx.func, &mut fb_ctx);
        let entry_bb = fb.create_block();
        fb.switch_to_block(entry_bb);

        // 先将模块内全部用户函数注册到运行时回调表，确保 AOT .exe 中 GUI 按钮/键盘回调开箱即用
        let reg_fref = module.declare_func_in_func(reg_fn_id, fb.func);
        for f in &mir.functions {
            if f.name.starts_with("__test_")
                || f.name.starts_with("__par_body_")
                || f.name.starts_with("__closure_")
            {
                continue;
            }
            if let Some(&(fid, pcnt)) = func_ids.get(&f.name) {
                let (fn_name_ptr, fn_name_len) =
                    emit_str_slice(&mut module, &mut fb, ptr_ty, &mut str_pool, &f.name)?;
                let fref = module.declare_func_in_func(fid, fb.func);
                let faddr = fb.ins().func_addr(ptr_ty, fref);
                let pcnt_imm = fb.ins().iconst(types::I64, pcnt as i64);
                fb.ins()
                    .call(reg_fref, &[fn_name_ptr, fn_name_len, faddr, pcnt_imm]);
            }
        }

        let (mir_ptr, mir_len) =
            emit_str_slice(&mut module, &mut fb, ptr_ty, &mut str_pool, &mir_json)?;
        let entry_fref = module.declare_func_in_func(entry_func_id, fb.func);
        let entry_ptr = fb.ins().func_addr(ptr_ty, entry_fref);
        let argc_imm = fb.ins().iconst(types::I64, entry_param_count as i64);

        let aot_fref = module.declare_func_in_func(aot_run_id, fb.func);
        let call = fb
            .ins()
            .call(aot_fref, &[mir_ptr, mir_len, entry_ptr, argc_imm]);
        let exit_code = fb.inst_results(call)[0];
        fb.ins().return_(&[exit_code]);

        fb.seal_all_blocks();
        fb.finalize();
    }

    clif_dump.push_str(&format!(
        "; === Cranelift CLIF IR (AOT main): entry={} ===\n{}\n",
        entry_name,
        ctx.func.display()
    ));

    module
        .define_function(main_id, &mut ctx)
        .map_err(|e| format!("编译原生 main 入口失败: {:?}", e))?;
    module.clear_context(&mut ctx);

    let product = module.finish();
    let obj_bytes = product
        .emit()
        .map_err(|e| format!("生成目标文件 .obj 失败: {}", e))?;

    Ok((obj_bytes, clif_dump))
}

fn build_host_isa(is_aot: bool) -> Result<std::sync::Arc<dyn cranelift_codegen::isa::TargetIsa>, String> {
    let mut flag_builder = settings::builder();
    flag_builder
        .set("use_colocated_libcalls", "false")
        .map_err(|e| format!("Cranelift flag 错误: {}", e))?;
    flag_builder
        .set("is_pic", if is_aot { "true" } else { "false" })
        .map_err(|e| format!("Cranelift flag 错误: {}", e))?;
    flag_builder
        .set("opt_level", if is_aot { "speed" } else { "none" })
        .map_err(|e| format!("Cranelift opt_level 错误: {}", e))?;
    // Windows x86-64 栈按 4 KiB 守护页按需提交：对大型函数启用内联栈探测，防止单帧 >4 KiB 越过守护页触发 0xC0000005
    flag_builder
        .set("enable_probestack", "true")
        .map_err(|e| format!("Cranelift enable_probestack 错误: {}", e))?;
    flag_builder
        .set("probestack_strategy", "inline")
        .map_err(|e| format!("Cranelift probestack_strategy 错误: {}", e))?;
    let isa_builder = cranelift_native::builder()
        .map_err(|msg| format!("不支持当前宿主 CPU 架构: {}", msg))?;
    isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| format!("创建目标 ISA 失败: {}", e))
}

fn compile_all_functions<M: Module>(
    module: &mut M,
    mir: &MirModule,
) -> Result<
    (
        HashMap<String, (FuncId, usize)>,
        String,
        HashMap<String, (DataId, usize)>,
    ),
    String,
> {
    let ptr_ty = module.target_config().pointer_type();
    let rt = RuntimeFuncs::declare(module, ptr_ty)?;

    let mut func_ids: HashMap<String, (FuncId, usize)> = HashMap::new();
    for f in &mir.functions {
        let mut sig = module.make_signature();
        for _ in &f.params {
            sig.params.push(AbiParam::new(types::I64));
        }
        sig.returns.push(AbiParam::new(types::I64));
        let sym = mangle_func_name(&f.name);
        let id = module
            .declare_function(&sym, Linkage::Export, &sig)
            .map_err(|e| format!("声明函数 '{}' 失败: {}", f.name, e))?;
        func_ids.insert(f.name.clone(), (id, f.params.len()));
    }

    let mut str_pool: HashMap<String, (DataId, usize)> = HashMap::new();
    let mut ctx = module.make_context();
    let mut fb_ctx = FunctionBuilderContext::new();
    let mut clif_dump = String::new();

    for f in &mir.functions {
        let (func_id, _) = func_ids[&f.name];
        compile_func(
            module,
            &mut ctx,
            &mut fb_ctx,
            f,
            func_id,
            ptr_ty,
            &rt,
            &func_ids,
            &mut str_pool,
            &mut clif_dump,
        )?;
    }

    Ok((func_ids, clif_dump, str_pool))
}

fn register_runtime_symbols(builder: &mut JITBuilder) {
    builder.symbol("ling_rt_const_int", ling_rt::ling_rt_const_int as *const u8);
    builder.symbol(
        "ling_rt_const_float",
        ling_rt::ling_rt_const_float as *const u8,
    );
    builder.symbol(
        "ling_rt_const_bool",
        ling_rt::ling_rt_const_bool as *const u8,
    );
    builder.symbol(
        "ling_rt_const_null",
        ling_rt::ling_rt_const_null as *const u8,
    );
    builder.symbol("ling_rt_const_str", ling_rt::ling_rt_const_str as *const u8);
    builder.symbol("ling_rt_list_new", ling_rt::ling_rt_list_new as *const u8);
    builder.symbol("ling_rt_list_push", ling_rt::ling_rt_list_push as *const u8);
    builder.symbol("ling_rt_map_new", ling_rt::ling_rt_map_new as *const u8);
    builder.symbol("ling_rt_index_get", ling_rt::ling_rt_index_get as *const u8);
    builder.symbol("ling_rt_index_set", ling_rt::ling_rt_index_set as *const u8);
    builder.symbol("ling_rt_try_enter", ling_rt::ling_rt_try_enter as *const u8);
    builder.symbol("ling_rt_try_exit", ling_rt::ling_rt_try_exit as *const u8);
    builder.symbol(
        "ling_rt_try_take_err",
        ling_rt::ling_rt_try_take_err as *const u8,
    );
    builder.symbol(
        "ling_rt_has_err",
        ling_rt::ling_rt_has_err as *const u8,
    );
    builder.symbol(
        "ling_rt_gc_frame_push",
        ling_rt::ling_rt_gc_frame_push as *const u8,
    );
    builder.symbol(
        "ling_rt_gc_frame_pop",
        ling_rt::ling_rt_gc_frame_pop as *const u8,
    );
    builder.symbol("ling_rt_throw", ling_rt::ling_rt_throw as *const u8);
    builder.symbol(
        "ling_rt_struct_new",
        ling_rt::ling_rt_struct_new as *const u8,
    );
    builder.symbol(
        "ling_rt_struct_set",
        ling_rt::ling_rt_struct_set as *const u8,
    );
    builder.symbol("ling_rt_is_truthy", ling_rt::ling_rt_is_truthy as *const u8);
    builder.symbol("ling_rt_unary", ling_rt::ling_rt_unary as *const u8);
    builder.symbol("ling_rt_binary", ling_rt::ling_rt_binary as *const u8);
    builder.symbol("ling_rt_field_get", ling_rt::ling_rt_field_get as *const u8);
    builder.symbol("ling_rt_arg_clear", ling_rt::ling_rt_arg_clear as *const u8);
    builder.symbol("ling_rt_arg_push", ling_rt::ling_rt_arg_push as *const u8);
    builder.symbol(
        "ling_rt_call_builtin",
        ling_rt::ling_rt_call_builtin as *const u8,
    );
    builder.symbol(
        "ling_rt_register_fn",
        ling_rt::ling_rt_register_fn as *const u8,
    );
    builder.symbol("ling_rt_call_tool", ling_rt::ling_rt_call_tool as *const u8);
    builder.symbol(
        "ling_rt_invoke_task",
        ling_rt::ling_rt_invoke_task as *const u8,
    );
    builder.symbol(
        "ling_rt_semantic_check",
        ling_rt::ling_rt_semantic_check as *const u8,
    );
    builder.symbol("ling_rt_assert", ling_rt::ling_rt_assert as *const u8);
    builder.symbol("ling_rt_par_begin", ling_rt::ling_rt_par_begin as *const u8);
    builder.symbol("ling_rt_par_add", ling_rt::ling_rt_par_add as *const u8);
    builder.symbol("ling_rt_par_exec", ling_rt::ling_rt_par_exec as *const u8);
    builder.symbol("ling_rt_par_take", ling_rt::ling_rt_par_take as *const u8);
    builder.symbol("ling_rt_par_map", ling_rt::ling_rt_par_map as *const u8);
    builder.symbol(
        "ling_rt_make_closure",
        ling_rt::ling_rt_make_closure as *const u8,
    );
    builder.symbol(
        "ling_rt_call_closure",
        ling_rt::ling_rt_call_closure as *const u8,
    );
    builder.symbol(
        "ling_rt_enum_new",
        ling_rt::ling_rt_enum_new as *const u8,
    );
    builder.symbol(
        "ling_rt_enum_is_variant",
        ling_rt::ling_rt_enum_is_variant as *const u8,
    );
    builder.symbol(
        "ling_rt_enum_field",
        ling_rt::ling_rt_enum_field as *const u8,
    );
    builder.symbol(
        "ling_rt_call_method",
        ling_rt::ling_rt_call_method as *const u8,
    );
}

struct RuntimeFuncs {
    const_int: FuncId,
    const_float: FuncId,
    const_bool: FuncId,
    const_null: FuncId,
    const_str: FuncId,
    list_new: FuncId,
    list_push: FuncId,
    map_new: FuncId,
    index_get: FuncId,
    index_set: FuncId,
    try_enter: FuncId,
    try_exit: FuncId,
    try_take_err: FuncId,
    has_err: FuncId,
    gc_frame_push: FuncId,
    gc_frame_pop: FuncId,
    throw_fn: FuncId,
    struct_new: FuncId,
    struct_set: FuncId,
    is_truthy: FuncId,
    unary: FuncId,
    binary: FuncId,
    field_get: FuncId,
    arg_clear: FuncId,
    arg_push: FuncId,
    call_builtin: FuncId,
    call_tool: FuncId,
    invoke_task: FuncId,
    semantic_check: FuncId,
    assert_fn: FuncId,
    par_begin: FuncId,
    par_add: FuncId,
    par_exec: FuncId,
    par_take: FuncId,
    par_map: FuncId,
    make_closure: FuncId,
    call_closure: FuncId,
    enum_new: FuncId,
    enum_is_variant: FuncId,
    enum_field: FuncId,
    call_method: FuncId,
}

impl RuntimeFuncs {
    fn declare<M: Module>(module: &mut M, ptr_ty: types::Type) -> Result<Self, String> {
        let decl = |m: &mut M,
                    name: &str,
                    params: &[types::Type],
                    ret: Option<types::Type>|
         -> Result<FuncId, String> {
            let mut sig = m.make_signature();
            for &p in params {
                sig.params.push(AbiParam::new(p));
            }
            if let Some(r) = ret {
                sig.returns.push(AbiParam::new(r));
            }
            m.declare_function(name, Linkage::Import, &sig)
                .map_err(|e| format!("声明运行时符号 '{}' 失败: {}", name, e))
        };

        Ok(Self {
            const_int: decl(module, "ling_rt_const_int", &[types::I64], Some(types::I64))?,
            const_float: decl(module, "ling_rt_const_float", &[types::I64], Some(types::I64))?,
            const_bool: decl(module, "ling_rt_const_bool", &[types::I64], Some(types::I64))?,
            const_null: decl(module, "ling_rt_const_null", &[], Some(types::I64))?,
            const_str: decl(
                module,
                "ling_rt_const_str",
                &[ptr_ty, ptr_ty],
                Some(types::I64),
            )?,
            list_new: decl(module, "ling_rt_list_new", &[], Some(types::I64))?,
            list_push: decl(
                module,
                "ling_rt_list_push",
                &[types::I64, types::I64],
                Some(types::I64),
            )?,
            map_new: decl(module, "ling_rt_map_new", &[], Some(types::I64))?,
            index_get: decl(
                module,
                "ling_rt_index_get",
                &[types::I64, types::I64],
                Some(types::I64),
            )?,
            index_set: decl(
                module,
                "ling_rt_index_set",
                &[types::I64, types::I64, types::I64],
                None,
            )?,
            try_enter: decl(module, "ling_rt_try_enter", &[], None)?,
            try_exit: decl(module, "ling_rt_try_exit", &[], None)?,
            try_take_err: decl(module, "ling_rt_try_take_err", &[], Some(types::I64))?,
            has_err: decl(module, "ling_rt_has_err", &[], Some(types::I64))?,
            gc_frame_push: decl(module, "ling_rt_gc_frame_push", &[ptr_ty, ptr_ty], None)?,
            gc_frame_pop: decl(module, "ling_rt_gc_frame_pop", &[], None)?,
            throw_fn: decl(module, "ling_rt_throw", &[types::I64], None)?,
            struct_new: decl(
                module,
                "ling_rt_struct_new",
                &[ptr_ty, ptr_ty],
                Some(types::I64),
            )?,
            struct_set: decl(
                module,
                "ling_rt_struct_set",
                &[types::I64, ptr_ty, ptr_ty, types::I64],
                None,
            )?,
            is_truthy: decl(module, "ling_rt_is_truthy", &[types::I64], Some(types::I64))?,
            unary: decl(
                module,
                "ling_rt_unary",
                &[types::I64, types::I64],
                Some(types::I64),
            )?,
            binary: decl(
                module,
                "ling_rt_binary",
                &[types::I64, types::I64, types::I64],
                Some(types::I64),
            )?,
            field_get: decl(
                module,
                "ling_rt_field_get",
                &[types::I64, ptr_ty, ptr_ty],
                Some(types::I64),
            )?,
            arg_clear: decl(module, "ling_rt_arg_clear", &[], None)?,
            arg_push: decl(module, "ling_rt_arg_push", &[ptr_ty, ptr_ty, types::I64], None)?,
            call_builtin: decl(
                module,
                "ling_rt_call_builtin",
                &[ptr_ty, ptr_ty],
                Some(types::I64),
            )?,
            call_tool: decl(
                module,
                "ling_rt_call_tool",
                &[ptr_ty, ptr_ty],
                Some(types::I64),
            )?,
            invoke_task: decl(
                module,
                "ling_rt_invoke_task",
                &[ptr_ty, ptr_ty],
                Some(types::I64),
            )?,
            semantic_check: decl(
                module,
                "ling_rt_semantic_check",
                &[types::I64, ptr_ty, ptr_ty],
                Some(types::I64),
            )?,
            assert_fn: decl(module, "ling_rt_assert", &[types::I64, ptr_ty, ptr_ty], None)?,
            par_begin: decl(module, "ling_rt_par_begin", &[], None)?,
            par_add: decl(
                module,
                "ling_rt_par_add",
                &[types::I64, ptr_ty, ptr_ty],
                None,
            )?,
            par_exec: decl(module, "ling_rt_par_exec", &[], None)?,
            par_take: decl(module, "ling_rt_par_take", &[types::I64], Some(types::I64))?,
            par_map: decl(
                module,
                "ling_rt_par_map",
                &[ptr_ty, types::I64, types::I64, types::I64, types::I64],
                Some(types::I64),
            )?,
            make_closure: decl(
                module,
                "ling_rt_make_closure",
                &[ptr_ty, types::I64, types::I64, types::I64],
                Some(types::I64),
            )?,
            call_closure: decl(
                module,
                "ling_rt_call_closure",
                &[types::I64],
                Some(types::I64),
            )?,
            enum_new: decl(
                module,
                "ling_rt_enum_new",
                &[ptr_ty, ptr_ty, ptr_ty, ptr_ty],
                Some(types::I64),
            )?,
            enum_is_variant: decl(
                module,
                "ling_rt_enum_is_variant",
                &[types::I64, ptr_ty, ptr_ty],
                Some(types::I64),
            )?,
            enum_field: decl(
                module,
                "ling_rt_enum_field",
                &[types::I64, types::I64],
                Some(types::I64),
            )?,
            call_method: decl(
                module,
                "ling_rt_call_method",
                &[types::I64, ptr_ty, ptr_ty],
                Some(types::I64),
            )?,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn compile_func<M: Module>(
    module: &mut M,
    ctx: &mut cranelift_codegen::Context,
    fb_ctx: &mut FunctionBuilderContext,
    mir_fn: &MirFunc,
    func_id: FuncId,
    ptr_ty: types::Type,
    rt: &RuntimeFuncs,
    func_ids: &HashMap<String, (FuncId, usize)>,
    str_pool: &mut HashMap<String, (DataId, usize)>,
    clif_dump: &mut String,
) -> Result<(), String> {
    ctx.func.signature = module.make_signature();
    for _ in &mir_fn.params {
        ctx.func.signature.params.push(AbiParam::new(types::I64));
    }
    ctx.func.signature.returns.push(AbiParam::new(types::I64));

    let mut fb = FunctionBuilder::new(&mut ctx.func, fb_ctx);

    let clif_blocks: Vec<_> = (0..mir_fn.blocks.len()).map(|_| fb.create_block()).collect();

    let mut vars: Vec<Variable> = Vec::with_capacity(mir_fn.num_regs as usize);
    for idx in 0..mir_fn.num_regs as usize {
        let var = Variable::new(idx);
        fb.declare_var(var, types::I64);
        vars.push(var);
    }

    let root_slot = if mir_fn.num_regs > 0 {
        Some(fb.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            mir_fn.num_regs * 8,
            3,
        )))
    } else {
        None
    };

    let def_reg = |fb: &mut FunctionBuilder, reg: u32, val: Value| {
        fb.def_var(vars[reg as usize], val);
        if let Some(slot) = root_slot {
            fb.ins().stack_store(val, slot, (reg * 8) as i32);
        }
    };

    fb.append_block_params_for_function_params(clif_blocks[0]);
    fb.switch_to_block(clif_blocks[0]);
    let zero = fb.ins().iconst(types::I64, 0);
    for (idx, &v) in vars.iter().enumerate() {
        let init_v = if idx < mir_fn.params.len() {
            fb.block_params(clif_blocks[0])[idx]
        } else {
            zero
        };
        fb.def_var(v, init_v);
        if let Some(slot) = root_slot {
            fb.ins().stack_store(init_v, slot, (idx * 8) as i32);
        }
    }
    if let Some(slot) = root_slot {
        let sptr = fb.ins().stack_addr(ptr_ty, slot, 0);
        let slen = fb.ins().iconst(ptr_ty, mir_fn.num_regs as i64);
        let push_ref = module.declare_func_in_func(rt.gc_frame_push, fb.func);
        fb.ins().call(push_ref, &[sptr, slen]);
    }

    for (b_idx, bb) in mir_fn.blocks.iter().enumerate() {
        if b_idx > 0 {
            fb.switch_to_block(clif_blocks[b_idx]);
        }

        for inst in &bb.insts {
            match inst {
                MirInst::ConstInt { dst, value } => {
                    let fref = module.declare_func_in_func(rt.const_int, fb.func);
                    let imm = fb.ins().iconst(types::I64, *value);
                    let call = fb.ins().call(fref, &[imm]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::ConstFloat { dst, value } => {
                    let fref = module.declare_func_in_func(rt.const_float, fb.func);
                    let imm = fb.ins().iconst(types::I64, value.to_bits() as i64);
                    let call = fb.ins().call(fref, &[imm]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::ConstBool { dst, value } => {
                    let fref = module.declare_func_in_func(rt.const_bool, fb.func);
                    let imm = fb.ins().iconst(types::I64, if *value { 1 } else { 0 });
                    let call = fb.ins().call(fref, &[imm]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::ConstNull { dst } => {
                    let fref = module.declare_func_in_func(rt.const_null, fb.func);
                    let call = fb.ins().call(fref, &[]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::ConstStr { dst, value } => {
                    let (ptr, len) = emit_str_slice(module, &mut fb, ptr_ty, str_pool, value)?;
                    let fref = module.declare_func_in_func(rt.const_str, fb.func);
                    let call = fb.ins().call(fref, &[ptr, len]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::Copy { dst, src } => {
                    let val = fb.use_var(vars[*src as usize]);
                    def_reg(&mut fb, *dst, val);
                }
                MirInst::ListNew { dst, items } => {
                    let new_ref = module.declare_func_in_func(rt.list_new, fb.func);
                    let call = fb.ins().call(new_ref, &[]);
                    let list_val = fb.inst_results(call)[0];
                    let push_ref = module.declare_func_in_func(rt.list_push, fb.func);
                    for &item_reg in items {
                        let iv = fb.use_var(vars[item_reg as usize]);
                        fb.ins().call(push_ref, &[list_val, iv]);
                    }
                    def_reg(&mut fb, *dst, list_val);
                }
                MirInst::MapNew { dst, pairs } => {
                    let new_ref = module.declare_func_in_func(rt.map_new, fb.func);
                    let call = fb.ins().call(new_ref, &[]);
                    let map_val = fb.inst_results(call)[0];
                    let set_ref = module.declare_func_in_func(rt.index_set, fb.func);
                    for &(kr, vr) in pairs {
                        let kv = fb.use_var(vars[kr as usize]);
                        let vv = fb.use_var(vars[vr as usize]);
                        fb.ins().call(set_ref, &[map_val, kv, vv]);
                    }
                    def_reg(&mut fb, *dst, map_val);
                }
                MirInst::StructNew { dst, name, fields } => {
                    let (ptr, len) = emit_str_slice(module, &mut fb, ptr_ty, str_pool, name)?;
                    let new_ref = module.declare_func_in_func(rt.struct_new, fb.func);
                    let call = fb.ins().call(new_ref, &[ptr, len]);
                    let obj_val = fb.inst_results(call)[0];
                    let set_ref = module.declare_func_in_func(rt.struct_set, fb.func);
                    for (fname, f_reg) in fields {
                        let (fptr, flen) =
                            emit_str_slice(module, &mut fb, ptr_ty, str_pool, fname)?;
                        let fv = fb.use_var(vars[*f_reg as usize]);
                        fb.ins().call(set_ref, &[obj_val, fptr, flen, fv]);
                    }
                    def_reg(&mut fb, *dst, obj_val);
                }
                MirInst::EnumNew {
                    dst,
                    type_name,
                    variant,
                    fields,
                } => {
                    let clear_ref = module.declare_func_in_func(rt.arg_clear, fb.func);
                    fb.ins().call(clear_ref, &[]);
                    if !fields.is_empty() {
                        let push_ref = module.declare_func_in_func(rt.arg_push, fb.func);
                        let null_ptr = fb.ins().iconst(ptr_ty, 0);
                        let zero_len = fb.ins().iconst(ptr_ty, 0);
                        for f in fields {
                            let fv = fb.use_var(vars[*f as usize]);
                            fb.ins().call(push_ref, &[null_ptr, zero_len, fv]);
                        }
                    }
                    let (tptr, tlen) = emit_str_slice(module, &mut fb, ptr_ty, str_pool, type_name)?;
                    let (vptr, vlen) = emit_str_slice(module, &mut fb, ptr_ty, str_pool, variant)?;
                    let fref = module.declare_func_in_func(rt.enum_new, fb.func);
                    let call = fb.ins().call(fref, &[tptr, tlen, vptr, vlen]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::EnumIsVariant {
                    dst,
                    value,
                    variant,
                } => {
                    let (vptr, vlen) = emit_str_slice(module, &mut fb, ptr_ty, str_pool, variant)?;
                    let fref = module.declare_func_in_func(rt.enum_is_variant, fb.func);
                    let vv = fb.use_var(vars[*value as usize]);
                    let call = fb.ins().call(fref, &[vv, vptr, vlen]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::EnumField { dst, value, index } => {
                    let fref = module.declare_func_in_func(rt.enum_field, fb.func);
                    let vv = fb.use_var(vars[*value as usize]);
                    let idx_imm = fb.ins().iconst(types::I64, *index as i64);
                    let call = fb.ins().call(fref, &[vv, idx_imm]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::CallMethod {
                    dst,
                    object,
                    method,
                    args,
                } => {
                    let clear_ref = module.declare_func_in_func(rt.arg_clear, fb.func);
                    fb.ins().call(clear_ref, &[]);
                    if !args.is_empty() {
                        let push_ref = module.declare_func_in_func(rt.arg_push, fb.func);
                        let null_ptr = fb.ins().iconst(ptr_ty, 0);
                        let zero_len = fb.ins().iconst(ptr_ty, 0);
                        for a in args {
                            let av = fb.use_var(vars[*a as usize]);
                            fb.ins().call(push_ref, &[null_ptr, zero_len, av]);
                        }
                    }
                    let (mptr, mlen) = emit_str_slice(module, &mut fb, ptr_ty, str_pool, method)?;
                    let fref = module.declare_func_in_func(rt.call_method, fb.func);
                    let ov = fb.use_var(vars[*object as usize]);
                    let call = fb.ins().call(fref, &[ov, mptr, mlen]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::IndexGet { dst, target, index } => {
                    let fref = module.declare_func_in_func(rt.index_get, fb.func);
                    let tv = fb.use_var(vars[*target as usize]);
                    let iv = fb.use_var(vars[*index as usize]);
                    let call = fb.ins().call(fref, &[tv, iv]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::IndexSet {
                    target,
                    index,
                    value,
                } => {
                    let fref = module.declare_func_in_func(rt.index_set, fb.func);
                    let tv = fb.use_var(vars[*target as usize]);
                    let iv = fb.use_var(vars[*index as usize]);
                    let vv = fb.use_var(vars[*value as usize]);
                    fb.ins().call(fref, &[tv, iv, vv]);
                }
                MirInst::FieldSet {
                    object,
                    field,
                    value,
                } => {
                    let (fptr, flen) = emit_str_slice(module, &mut fb, ptr_ty, str_pool, field)?;
                    let set_ref = module.declare_func_in_func(rt.struct_set, fb.func);
                    let obj = fb.use_var(vars[*object as usize]);
                    let vv = fb.use_var(vars[*value as usize]);
                    fb.ins().call(set_ref, &[obj, fptr, flen, vv]);
                }
                MirInst::Throw { value } => {
                    let fref = module.declare_func_in_func(rt.throw_fn, fb.func);
                    let vv = fb.use_var(vars[*value as usize]);
                    fb.ins().call(fref, &[vv]);
                }
                MirInst::TryEnter => {
                    let fref = module.declare_func_in_func(rt.try_enter, fb.func);
                    fb.ins().call(fref, &[]);
                }
                MirInst::TryExit => {
                    let fref = module.declare_func_in_func(rt.try_exit, fb.func);
                    fb.ins().call(fref, &[]);
                }
                MirInst::TryTakeErr { dst } => {
                    let fref = module.declare_func_in_func(rt.try_take_err, fb.func);
                    let call = fb.ins().call(fref, &[]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::TryHasErr { dst } => {
                    let fref = module.declare_func_in_func(rt.has_err, fb.func);
                    let call = fb.ins().call(fref, &[]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::Unary { dst, op, src } => {
                    let fref = module.declare_func_in_func(rt.unary, fb.func);
                    let opc = fb.ins().iconst(types::I64, unary_op_code(*op));
                    let v = fb.use_var(vars[*src as usize]);
                    let call = fb.ins().call(fref, &[opc, v]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::Binary {
                    dst,
                    op,
                    left,
                    right,
                } => {
                    let fref = module.declare_func_in_func(rt.binary, fb.func);
                    let opc = fb.ins().iconst(types::I64, bin_op_code(*op));
                    let lv = fb.use_var(vars[*left as usize]);
                    let rv = fb.use_var(vars[*right as usize]);
                    let call = fb.ins().call(fref, &[opc, lv, rv]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::FieldGet { dst, object, field } => {
                    let (ptr, len) = emit_str_slice(module, &mut fb, ptr_ty, str_pool, field)?;
                    let fref = module.declare_func_in_func(rt.field_get, fb.func);
                    let obj = fb.use_var(vars[*object as usize]);
                    let call = fb.ins().call(fref, &[obj, ptr, len]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::InvokeTask {
                    dst,
                    task_name,
                    args,
                } => {
                    emit_stage_named_args(module, &mut fb, ptr_ty, rt, str_pool, &vars, args)?;
                    let (ptr, len) = emit_str_slice(module, &mut fb, ptr_ty, str_pool, task_name)?;
                    let fref = module.declare_func_in_func(rt.invoke_task, fb.func);
                    let call = fb.ins().call(fref, &[ptr, len]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::CallTool {
                    dst,
                    tool_name,
                    args,
                } => {
                    emit_stage_named_args(module, &mut fb, ptr_ty, rt, str_pool, &vars, args)?;
                    let (ptr, len) = emit_str_slice(module, &mut fb, ptr_ty, str_pool, tool_name)?;
                    let fref = module.declare_func_in_func(rt.call_tool, fb.func);
                    let call = fb.ins().call(fref, &[ptr, len]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::CallBuiltin { dst, name, args } => {
                    let named: Vec<(Option<String>, u32)> =
                        args.iter().map(|&r| (None, r)).collect();
                    emit_stage_named_args(module, &mut fb, ptr_ty, rt, str_pool, &vars, &named)?;
                    let (ptr, len) = emit_str_slice(module, &mut fb, ptr_ty, str_pool, name)?;
                    let fref = module.declare_func_in_func(rt.call_builtin, fb.func);
                    let call = fb.ins().call(fref, &[ptr, len]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::CallFlow {
                    dst,
                    flow_name,
                    args,
                } => {
                    let &(callee_id, expected_argc) = func_ids
                        .get(flow_name)
                        .ok_or_else(|| format!("找不到流程 '{}'", flow_name))?;
                    let fref = module.declare_func_in_func(callee_id, fb.func);
                    let mut call_args = Vec::with_capacity(expected_argc);
                    for i in 0..expected_argc {
                        if let Some(&r) = args.get(i) {
                            call_args.push(fb.use_var(vars[r as usize]));
                        } else {
                            call_args.push(fb.ins().iconst(types::I64, 0));
                        }
                    }
                    let call = fb.ins().call(fref, &call_args);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::ParallelInvoke { items } => {
                    let begin_ref = module.declare_func_in_func(rt.par_begin, fb.func);
                    fb.ins().call(begin_ref, &[]);

                    let add_ref = module.declare_func_in_func(rt.par_add, fb.func);
                    for item in items {
                        emit_stage_named_args(
                            module,
                            &mut fb,
                            ptr_ty,
                            rt,
                            str_pool,
                            &vars,
                            &item.args,
                        )?;
                        let kind_code = match item.kind {
                            ParallelKind::Task => 0,
                            ParallelKind::Tool => 1,
                        };
                        let kc = fb.ins().iconst(types::I64, kind_code);
                        let (ptr, len) =
                            emit_str_slice(module, &mut fb, ptr_ty, str_pool, &item.name)?;
                        fb.ins().call(add_ref, &[kc, ptr, len]);
                    }

                    let exec_ref = module.declare_func_in_func(rt.par_exec, fb.func);
                    fb.ins().call(exec_ref, &[]);

                    let take_ref = module.declare_func_in_func(rt.par_take, fb.func);
                    for (idx, item) in items.iter().enumerate() {
                        let idx_val = fb.ins().iconst(types::I64, idx as i64);
                        let call = fb.ins().call(take_ref, &[idx_val]);
                        let res = fb.inst_results(call)[0];
                        def_reg(&mut fb, item.dst, res);
                    }
                }
                MirInst::ParallelMap {
                    dst,
                    func_name,
                    iterable,
                    concurrency,
                    captures,
                    has_kv,
                } => {
                    let &(helper_id, _) = func_ids
                        .get(func_name)
                        .ok_or_else(|| format!("找不到并发遍历体函数 '{}'", func_name))?;
                    let helper_fref = module.declare_func_in_func(helper_id, fb.func);
                    let fn_ptr = fb.ins().func_addr(ptr_ty, helper_fref);

                    let list_new_ref = module.declare_func_in_func(rt.list_new, fb.func);
                    let caps_call = fb.ins().call(list_new_ref, &[]);
                    let caps_val = fb.inst_results(caps_call)[0];
                    if !captures.is_empty() {
                        let push_ref = module.declare_func_in_func(rt.list_push, fb.func);
                        for &cr in captures {
                            let cv = fb.use_var(vars[cr as usize]);
                            fb.ins().call(push_ref, &[caps_val, cv]);
                        }
                    }

                    let iter_v = fb.use_var(vars[*iterable as usize]);
                    let conc_v = fb.use_var(vars[*concurrency as usize]);
                    let has_kv_imm = fb.ins().iconst(types::I64, if *has_kv { 1 } else { 0 });
                    let map_ref = module.declare_func_in_func(rt.par_map, fb.func);
                    let call = fb
                        .ins()
                        .call(map_ref, &[fn_ptr, iter_v, conc_v, caps_val, has_kv_imm]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::MakeClosure {
                    dst,
                    func_name,
                    param_count,
                    captures,
                    has_captures,
                } => {
                    let &(helper_id, _) = func_ids
                        .get(func_name)
                        .ok_or_else(|| format!("找不到闭包目标函数 '{}'", func_name))?;
                    let helper_fref = module.declare_func_in_func(helper_id, fb.func);
                    let fn_ptr = fb.ins().func_addr(ptr_ty, helper_fref);

                    let list_new_ref = module.declare_func_in_func(rt.list_new, fb.func);
                    let caps_call = fb.ins().call(list_new_ref, &[]);
                    let caps_val = fb.inst_results(caps_call)[0];
                    if !captures.is_empty() {
                        let push_ref = module.declare_func_in_func(rt.list_push, fb.func);
                        for cap_r in captures {
                            let cv = fb.use_var(vars[*cap_r as usize]);
                            fb.ins().call(push_ref, &[caps_val, cv]);
                        }
                    }

                    let make_ref = module.declare_func_in_func(rt.make_closure, fb.func);
                    let pcnt_imm = fb.ins().iconst(types::I64, *param_count as i64);
                    let has_caps_imm = fb
                        .ins()
                        .iconst(types::I64, if *has_captures { 1 } else { 0 });
                    let call = fb
                        .ins()
                        .call(make_ref, &[fn_ptr, pcnt_imm, caps_val, has_caps_imm]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::CallClosure { dst, callee, args } => {
                    let clear_ref = module.declare_func_in_func(rt.arg_clear, fb.func);
                    fb.ins().call(clear_ref, &[]);
                    if !args.is_empty() {
                        let push_ref = module.declare_func_in_func(rt.arg_push, fb.func);
                        let null_ptr = fb.ins().iconst(ptr_ty, 0);
                        let zero_len = fb.ins().iconst(ptr_ty, 0);
                        for a in args {
                            let av = fb.use_var(vars[*a as usize]);
                            fb.ins().call(push_ref, &[null_ptr, zero_len, av]);
                        }
                    }
                    let callee_v = fb.use_var(vars[*callee as usize]);
                    let call_ref = module.declare_func_in_func(rt.call_closure, fb.func);
                    let call = fb.ins().call(call_ref, &[callee_v]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::SemanticCheck {
                    dst,
                    target,
                    condition,
                } => {
                    let (ptr, len) = emit_str_slice(module, &mut fb, ptr_ty, str_pool, condition)?;
                    let fref = module.declare_func_in_func(rt.semantic_check, fb.func);
                    let tgt = fb.use_var(vars[*target as usize]);
                    let call = fb.ins().call(fref, &[tgt, ptr, len]);
                    let res = fb.inst_results(call)[0];
                    def_reg(&mut fb, *dst, res);
                }
                MirInst::Assert { cond, message } => {
                    let (ptr, len) = emit_str_slice(module, &mut fb, ptr_ty, str_pool, message)?;
                    let fref = module.declare_func_in_func(rt.assert_fn, fb.func);
                    let cv = fb.use_var(vars[*cond as usize]);
                    fb.ins().call(fref, &[cv, ptr, len]);
                }
            }
        }

        match &bb.terminator {
            Terminator::Jump { target } => {
                fb.ins().jump(clif_blocks[*target as usize], &[]);
            }
            Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } => {
                let fref = module.declare_func_in_func(rt.is_truthy, fb.func);
                let cv = fb.use_var(vars[*cond as usize]);
                let call = fb.ins().call(fref, &[cv]);
                let truthy = fb.inst_results(call)[0];
                let cmp = fb.ins().icmp_imm(IntCC::NotEqual, truthy, 0);
                fb.ins().brif(
                    cmp,
                    clif_blocks[*then_bb as usize],
                    &[],
                    clif_blocks[*else_bb as usize],
                    &[],
                );
            }
            Terminator::Return { value } => {
                let rv = fb.use_var(vars[*value as usize]);
                if root_slot.is_some() {
                    let pop_ref = module.declare_func_in_func(rt.gc_frame_pop, fb.func);
                    fb.ins().call(pop_ref, &[]);
                }
                fb.ins().return_(&[rv]);
            }
        }
    }

    fb.seal_all_blocks();
    fb.finalize();

    clif_dump.push_str(&format!(
        "; === Cranelift CLIF IR: {} ===\n{}\n",
        mir_fn.name,
        ctx.func.display()
    ));

    module
        .define_function(func_id, ctx)
        .map_err(|e| format!("Cranelift 编译函数 '{}' 失败: {:?}", mir_fn.name, e))?;
    module.clear_context(ctx);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_stage_named_args<M: Module>(
    module: &mut M,
    fb: &mut FunctionBuilder,
    ptr_ty: types::Type,
    rt: &RuntimeFuncs,
    str_pool: &mut HashMap<String, (DataId, usize)>,
    vars: &[Variable],
    args: &[(Option<String>, u32)],
) -> Result<(), String> {
    let clear_ref = module.declare_func_in_func(rt.arg_clear, fb.func);
    fb.ins().call(clear_ref, &[]);
    let push_ref = module.declare_func_in_func(rt.arg_push, fb.func);
    for (name_opt, reg) in args {
        let (ptr, len) = match name_opt {
            Some(n) => emit_str_slice(module, fb, ptr_ty, str_pool, n)?,
            None => (
                fb.ins().iconst(ptr_ty, 0),
                fb.ins().iconst(ptr_ty, 0),
            ),
        };
        let val = fb.use_var(vars[*reg as usize]);
        fb.ins().call(push_ref, &[ptr, len, val]);
    }
    Ok(())
}

fn emit_str_slice<M: Module>(
    module: &mut M,
    fb: &mut FunctionBuilder,
    ptr_ty: types::Type,
    str_pool: &mut HashMap<String, (DataId, usize)>,
    text: &str,
) -> Result<(Value, Value), String> {
    if text.is_empty() {
        return Ok((fb.ins().iconst(ptr_ty, 0), fb.ins().iconst(ptr_ty, 0)));
    }
    let (data_id, byte_len) = if let Some(&entry) = str_pool.get(text) {
        entry
    } else {
        let idx = str_pool.len();
        let sym = format!("__ling_str_{}", idx);
        let id = module
            .declare_data(&sym, Linkage::Local, false, false)
            .map_err(|e| format!("声明字符串常量失败: {}", e))?;
        let mut desc = DataDescription::new();
        let bytes = text.as_bytes().to_vec();
        let len = bytes.len();
        desc.define(bytes.into_boxed_slice());
        module
            .define_data(id, &desc)
            .map_err(|e| format!("定义字符串常量失败: {}", e))?;
        str_pool.insert(text.to_string(), (id, len));
        (id, len)
    };

    let gv = module.declare_data_in_func(data_id, fb.func);
    let ptr = fb.ins().symbol_value(ptr_ty, gv);
    let len = fb.ins().iconst(ptr_ty, byte_len as i64);
    Ok((ptr, len))
}

fn mangle_func_name(name: &str) -> String {
    let mut hex = String::from("ling_fn_");
    for b in name.as_bytes() {
        hex.push_str(&format!("{:02x}", b));
    }
    hex
}
