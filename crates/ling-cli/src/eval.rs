use ling_codegen_cranelift::CompiledProgram;
use ling_mir::MirModule;
use ling_rt::{
    alloc_value, get_total_tokens_used, init_runtime, read_value, reset_heap_epoch, LingVal,
    RuntimeConfig,
};
use serde_json::Value;
use std::fs;
use std::time::Instant;

/// 批量数据集评测引擎 (`ling eval <file.ling> --dataset <data.jsonl>`)
/// JSONL 每行格式：{"input": "用户输入", "expected": "期望包含或相等的文本", "field": "可选字段名"}
pub fn run_eval(
    mir: MirModule,
    entry: &str,
    dataset_path: &str,
    mock: bool,
    use_cache: bool,
) -> Result<(), String> {
    let raw = fs::read_to_string(dataset_path)
        .map_err(|e| format!("无法读取评测数据集 '{}': {}", dataset_path, e))?;

    let mut samples: Vec<Value> = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let v: Value = serde_json::from_str(t)
            .map_err(|e| format!("数据集第 {} 行 JSON 解析失败: {}", idx + 1, e))?;
        samples.push(v);
    }

    if samples.is_empty() {
        return Err("评测数据集为空".into());
    }

    let compiled = CompiledProgram::compile(&mir)?;
    init_runtime(
        mir,
        RuntimeConfig {
            mock_mode: mock,
            trace: false,
            stream: false,
            use_cache,
        },
    );

    println!("====================================================================");
    println!(
        "  灵语批量评测 (ling eval) | 入口: {} | 样本数: {} | 模式: {}",
        entry,
        samples.len(),
        if mock { "Mock" } else { "Live API" }
    );
    println!("====================================================================");
    println!(
        "| {:<4} | {:<6} | {:<8} | {:<22} | {:<22} |",
        "#", "状态", "耗时", "期望", "实际输出"
    );
    println!("|------|--------|----------|------------------------|------------------------|");

    let mut passed = 0usize;
    let mut latencies: Vec<u128> = Vec::with_capacity(samples.len());
    let wall_start = Instant::now();

    for (idx, sample) in samples.iter().enumerate() {
        let input_str = sample["input"].as_str().unwrap_or("").to_string();
        let expected = sample["expected"].as_str().unwrap_or("");
        let check_field = sample["field"].as_str();

        let h_in = alloc_value(LingVal::str(input_str));
        let t0 = Instant::now();
        let ret_h = compiled.call_native(entry, &[h_in])?;
        let elapsed_ms = t0.elapsed().as_millis();
        latencies.push(elapsed_ms);

        let actual_val = read_value(ret_h);
        let actual_str = match (check_field, &actual_val) {
            (Some(f), LingVal::Struct { fields, .. }) => fields
                .get(f)
                .map(|v| v.to_display_string())
                .unwrap_or_else(|| "无".into()),
            _ => actual_val.to_display_string(),
        };

        let ok = if expected.is_empty() {
            true
        } else {
            actual_str == expected || actual_str.contains(expected)
        };
        if ok {
            passed += 1;
        }

        let short_exp: String = expected.chars().take(18).collect();
        let short_act: String = actual_str.replace('\n', " ").chars().take(18).collect();
        println!(
            "| {:<4} | {:<6} | {:>6}ms | {:<22} | {:<22} |",
            idx + 1,
            if ok { "PASS" } else { "FAIL" },
            elapsed_ms,
            short_exp,
            short_act
        );
        reset_heap_epoch();
    }

    latencies.sort();
    let total = samples.len();
    let pass_rate = (passed as f64 / total as f64) * 100.0;
    let avg_ms = latencies.iter().sum::<u128>() / total.max(1) as u128;
    let p95_idx = ((total as f64 * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(total - 1);
    let p95_ms = latencies[p95_idx];
    let total_tokens = get_total_tokens_used();

    println!("====================================================================");
    println!(
        "  汇总: 通过 {}/{} ({:.1}%) | 平均耗时 {}ms | P95 {}ms | 总耗时 {}ms | 累计 Tokens: {}",
        passed,
        total,
        pass_rate,
        avg_ms,
        p95_ms,
        wall_start.elapsed().as_millis(),
        total_tokens
    );
    println!("====================================================================");

    if passed < total {
        Err(format!("有 {} 条评测样本未通过", total - passed))
    } else {
        Ok(())
    }
}
