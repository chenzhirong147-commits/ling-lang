use ling_codegen_cranelift::CompiledProgram;
use ling_mir::MirModule;
use ling_rt::{
    alloc_value, gc_scope_enter, gc_scope_leave, get_gc_stats, init_runtime, read_value, LingVal,
    RuntimeConfig,
};
use std::time::Instant;

pub struct BenchOptions {
    pub entry: Option<String>,
    pub iters: usize,
    pub warmup: usize,
    pub args: Vec<String>,
    pub mock: bool,
}

/// 灵语微基准性能测试引擎：Cranelift JIT 一次编译、预热、高精度计时、百分位统计与作用域零泄漏 GC 监测
pub fn run_bench(mir: MirModule, opts: BenchOptions) -> Result<(), String> {
    let entry = opts.entry.unwrap_or_else(|| {
        mir.functions
            .iter()
            .find(|f| {
                !f.name.starts_with("__test_")
                    && !f.name.starts_with("__par_body_")
                    && !f.name.starts_with("__closure_")
                    && !f.name.starts_with("__方法_")
            })
            .map(|f| f.name.clone())
            .unwrap_or_else(|| "主流程".to_string())
    });

    let compile_start = Instant::now();
    let compiled = CompiledProgram::compile(&mir)?;
    let compile_ms = compile_start.elapsed().as_secs_f64() * 1000.0;

    init_runtime(
        mir,
        RuntimeConfig {
            mock_mode: opts.mock,
            trace: false,
            stream: false,
            use_cache: false,
        },
    );

    let arg_handles: Vec<i64> = opts
        .args
        .iter()
        .map(|a| {
            if let Ok(i) = a.parse::<i64>() {
                alloc_value(LingVal::Int(i))
            } else if let Ok(f) = a.parse::<f64>() {
                alloc_value(LingVal::Float(f))
            } else {
                alloc_value(LingVal::str(a.as_str()))
            }
        })
        .collect();

    // 预热轮次
    for _ in 0..opts.warmup {
        let mark = gc_scope_enter();
        let _ = compiled.call_native(&entry, &arg_handles)?;
        gc_scope_leave(mark);
    }

    let iters = opts.iters.max(1);
    let mut samples_ns: Vec<u128> = Vec::with_capacity(iters);
    let mut last_val = LingVal::Null;

    let bench_start = Instant::now();
    for _ in 0..iters {
        let mark = gc_scope_enter();
        let t0 = Instant::now();
        let ret_h = compiled.call_native(&entry, &arg_handles)?;
        let elapsed = t0.elapsed().as_nanos();
        last_val = read_value(ret_h);
        gc_scope_leave(mark);
        samples_ns.push(elapsed);
    }
    let total_ns = bench_start.elapsed().as_nanos();

    samples_ns.sort_unstable();
    let min_us = samples_ns[0] as f64 / 1000.0;
    let max_us = samples_ns[iters - 1] as f64 / 1000.0;
    let avg_us = (samples_ns.iter().sum::<u128>() as f64 / iters as f64) / 1000.0;
    let p50_us = samples_ns[iters / 2] as f64 / 1000.0;
    let p95_us = samples_ns[(iters * 95 / 100).min(iters - 1)] as f64 / 1000.0;
    let p99_us = samples_ns[(iters * 99 / 100).min(iters - 1)] as f64 / 1000.0;
    let total_sec = (total_ns as f64) / 1_000_000_000.0;
    let ops_per_sec = if total_sec > 0.0 {
        iters as f64 / total_sec
    } else {
        0.0
    };

    let gc = get_gc_stats();
    println!("============================================================");
    println!("  灵语（Ling）微基准性能报告  |  入口: {}", entry);
    println!("============================================================");
    println!("  JIT 编译耗时 : {:.2} ms", compile_ms);
    println!("  迭代次数     : {} 次（预热 {} 次）", iters, opts.warmup);
    println!("  吞吐量       : {:.1} ops/sec", ops_per_sec);
    println!(
        "  单次延迟     : 均值 {:.2} µs | 最小 {:.2} µs | P50 {:.2} µs | P95 {:.2} µs | P99 {:.2} µs | 最大 {:.2} µs",
        avg_us, min_us, p50_us, p95_us, p99_us, max_us
    );
    println!(
        "  GC 堆健康度  : 当前总槽位 {} | 回收轮次 {} | 累计回收句柄 {}",
        gc.get("堆总槽位").map(|v| v.to_display_string()).unwrap_or_default(),
        gc.get("回收轮次").map(|v| v.to_display_string()).unwrap_or_default(),
        gc.get("累计回收").map(|v| v.to_display_string()).unwrap_or_default(),
    );
    println!("  末次返回值   : {}", last_val.to_display_string());
    println!("============================================================");
    Ok(())
}
