//! 灵语（Ling）零 C 依赖内置轻量关系型 SQL 数据库引擎
//!
//! 特点：
//! - 100% 纯 Rust 实现，无 C 编译依赖，保持 `ling build` 毫秒级单文件 AOT 打包能力
//! - 支持中文表名/列名、参数化 `?` 占位符防注入、本地文件自动持久化落盘（`:memory:` 为内存库）
//! - 支持 SQL：CREATE TABLE / DROP TABLE / INSERT INTO / SELECT (WHERE, AND/OR, LIKE, ORDER BY, LIMIT, COUNT/SUM/AVG/MAX/MIN) / UPDATE / DELETE

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TableData {
    columns: Vec<String>,
    auto_inc_col: Option<String>,
    next_id: i64,
    rows: Vec<HashMap<String, Value>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct DbFile {
    tables: HashMap<String, TableData>,
}

struct DbInstance {
    path: Option<PathBuf>,
    data: DbFile,
}

static DB_REGISTRY: OnceLock<Mutex<HashMap<String, DbInstance>>> = OnceLock::new();

fn registry() -> &'static Mutex<HashMap<String, DbInstance>> {
    DB_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn db_open(path: &str) -> Result<String, String> {
    let key = if path.trim().is_empty() {
        ":memory:".to_string()
    } else {
        path.trim().to_string()
    };
    let mut reg = registry().lock().map_err(|_| "数据库锁异常".to_string())?;
    if reg.contains_key(&key) {
        return Ok(key);
    }
    let (file_path, data) = if key == ":memory:" {
        (None, DbFile::default())
    } else {
        let p = PathBuf::from(&key);
        let loaded = if p.exists() {
            let raw = fs::read_to_string(&p)
                .map_err(|e| format!("读取数据库文件 '{}' 失败: {}", key, e))?;
            if raw.trim().is_empty() {
                DbFile::default()
            } else {
                serde_json::from_str::<DbFile>(&raw)
                    .map_err(|e| format!("解析数据库文件 '{}' 失败: {}", key, e))?
            }
        } else {
            DbFile::default()
        };
        (Some(p), loaded)
    };
    reg.insert(
        key.clone(),
        DbInstance {
            path: file_path,
            data,
        },
    );
    Ok(key)
}

pub fn db_close(handle: &str) -> bool {
    if let Ok(mut reg) = registry().lock() {
        if let Some(inst) = reg.remove(handle) {
            let _ = persist(&inst);
            return true;
        }
    }
    false
}

fn persist(inst: &DbInstance) -> Result<(), String> {
    if let Some(ref p) = inst.path {
        if let Some(parent) = p.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        let json = serde_json::to_string_pretty(&inst.data)
            .map_err(|e| format!("序列化数据库失败: {}", e))?;
        fs::write(p, json).map_err(|e| format!("写入数据库文件 '{}' 失败: {}", p.display(), e))?;
    }
    Ok(())
}

pub fn db_exec(handle: &str, sql: &str, params: &[Value]) -> Result<i64, String> {
    let mut reg = registry().lock().map_err(|_| "数据库锁异常".to_string())?;
    let inst = reg
        .get_mut(handle)
        .ok_or_else(|| format!("数据库 '{}' 尚未打开，请先调用 开数据库()", handle))?;

    let trimmed = sql.trim().trim_end_matches(';').trim();
    let upper = trimmed.to_ascii_uppercase();

    let affected = if upper.starts_with("CREATE TABLE") {
        exec_create_table(&mut inst.data, trimmed)?
    } else if upper.starts_with("DROP TABLE") {
        exec_drop_table(&mut inst.data, trimmed)?
    } else if upper.starts_with("INSERT") {
        exec_insert(&mut inst.data, trimmed, params)?
    } else if upper.starts_with("UPDATE") {
        exec_update(&mut inst.data, trimmed, params)?
    } else if upper.starts_with("DELETE") {
        exec_delete(&mut inst.data, trimmed, params)?
    } else {
        return Err(format!("不支持的写操作 SQL 语句: {}", trimmed));
    };

    persist(inst)?;
    Ok(affected)
}

pub fn db_query(
    handle: &str,
    sql: &str,
    params: &[Value],
) -> Result<Vec<HashMap<String, String>>, String> {
    let reg = registry().lock().map_err(|_| "数据库锁异常".to_string())?;
    let inst = reg
        .get(handle)
        .ok_or_else(|| format!("数据库 '{}' 尚未打开，请先调用 开数据库()", handle))?;

    let trimmed = sql.trim().trim_end_matches(';').trim();
    let upper = trimmed.to_ascii_uppercase();
    if !upper.starts_with("SELECT") {
        return Err(format!("查询语句仅支持 SELECT，当前为: {}", trimmed));
    }
    exec_select(&inst.data, trimmed, params)
}

// ============================================================
// SQL 解析与执行细节
// ============================================================

fn find_kw_ci(haystack: &str, kw: &str) -> Option<usize> {
    let bytes = haystack.as_bytes();
    let kw_u = kw.to_ascii_uppercase();
    let kw_len = kw_u.len();
    let mut in_single = false;
    let mut in_double = false;
    let mut depth = 0usize;

    let mut i = 0;
    while i < bytes.len() {
        let ch = haystack[i..].chars().next()?;
        let clen = ch.len_utf8();
        if ch == '\'' && !in_double {
            in_single = !in_single;
            i += clen;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            i += clen;
            continue;
        }
        if !in_single && !in_double {
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                depth = depth.saturating_sub(1);
            } else if depth == 0 && i + kw_len <= bytes.len() {
                if let Some(slice) = haystack.get(i..i + kw_len) {
                    if slice.to_ascii_uppercase() == kw_u {
                        let left_ok = i == 0
                            || !haystack[..i]
                                .chars()
                                .last()
                                .is_some_and(|c| c.is_alphanumeric() || c == '_');
                        let right_ok = i + kw_len == bytes.len()
                            || !haystack[i + kw_len..]
                                .chars()
                                .next()
                                .is_some_and(|c| c.is_alphanumeric() || c == '_');
                        if left_ok && right_ok {
                            return Some(i);
                        }
                    }
                }
            }
        }
        i += clen;
    }
    None
}

fn split_top_level(s: &str, delim: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut depth = 0usize;
    for ch in s.chars() {
        if ch == '\'' && !in_double {
            in_single = !in_single;
            cur.push(ch);
        } else if ch == '"' && !in_single {
            in_double = !in_double;
            cur.push(ch);
        } else if !in_single && !in_double {
            if ch == '(' {
                depth += 1;
                cur.push(ch);
            } else if ch == ')' {
                depth = depth.saturating_sub(1);
                cur.push(ch);
            } else if ch == delim && depth == 0 {
                parts.push(cur.trim().to_string());
                cur.clear();
            } else {
                cur.push(ch);
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur.trim().to_string());
    }
    parts
}

fn clean_ident(s: &str) -> String {
    s.trim()
        .trim_matches('`')
        .trim_matches('"')
        .trim_matches('[')
        .trim_matches(']')
        .to_string()
}

fn parse_literal_or_param(token: &str, params: &[Value], param_idx: &mut usize) -> Result<Value, String> {
    let t = token.trim();
    if t == "?" {
        let v = params
            .get(*param_idx)
            .cloned()
            .ok_or_else(|| format!("SQL 参数数量不足：缺少第 {} 个参数", *param_idx + 1))?;
        *param_idx += 1;
        return Ok(v);
    }
    if t.eq_ignore_ascii_case("NULL") {
        return Ok(Value::Null);
    }
    if t.eq_ignore_ascii_case("TRUE") {
        return Ok(Value::Bool(true));
    }
    if t.eq_ignore_ascii_case("FALSE") {
        return Ok(Value::Bool(false));
    }
    if (t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2)
        || (t.starts_with('"') && t.ends_with('"') && t.len() >= 2)
    {
        let inner = &t[1..t.len() - 1];
        return Ok(Value::String(inner.replace("''", "'")));
    }
    if let Ok(i) = t.parse::<i64>() {
        return Ok(Value::Number(i.into()));
    }
    if let Ok(f) = t.parse::<f64>() {
        if let Some(n) = serde_json::Number::from_f64(f) {
            return Ok(Value::Number(n));
        }
    }
    Ok(Value::String(t.to_string()))
}

fn value_to_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(f) = n.as_f64() {
                format_clean_num(f)
            } else {
                n.to_string()
            }
        }
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn value_as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn exec_create_table(db: &mut DbFile, sql: &str) -> Result<i64, String> {
    let open = sql
        .find('(')
        .ok_or_else(|| "CREATE TABLE 缺少列定义括号 (...)".to_string())?;
    let close = sql
        .rfind(')')
        .ok_or_else(|| "CREATE TABLE 缺少右括号 )".to_string())?;
    let header = sql[..open].trim();
    let header_u = header.to_ascii_uppercase();
    let if_not_exists = header_u.contains("IF NOT EXISTS");

    let table_name = if let Some(idx) = find_kw_ci(header, "EXISTS") {
        clean_ident(&header[idx + 6..])
    } else if let Some(idx) = find_kw_ci(header, "TABLE") {
        clean_ident(&header[idx + 5..])
    } else {
        return Err("CREATE TABLE 语法无效".into());
    };

    if db.tables.contains_key(&table_name) {
        if if_not_exists {
            return Ok(0);
        }
        return Err(format!("数据表 '{}' 已存在", table_name));
    }

    let cols_raw = &sql[open + 1..close];
    let mut columns = Vec::new();
    let mut auto_inc_col = None;
    for def in split_top_level(cols_raw, ',') {
        let parts: Vec<&str> = def.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        let col_name = clean_ident(parts[0]);
        let def_u = def.to_ascii_uppercase();
        if def_u.contains("AUTOINCREMENT") || (def_u.contains("PRIMARY") && def_u.contains("INT")) {
            auto_inc_col = Some(col_name.clone());
        }
        columns.push(col_name);
    }

    db.tables.insert(
        table_name,
        TableData {
            columns,
            auto_inc_col,
            next_id: 1,
            rows: Vec::new(),
        },
    );
    Ok(0)
}

fn exec_drop_table(db: &mut DbFile, sql: &str) -> Result<i64, String> {
    let if_exists = sql.to_ascii_uppercase().contains("IF EXISTS");
    let table_name = if let Some(idx) = find_kw_ci(sql, "EXISTS") {
        clean_ident(&sql[idx + 6..])
    } else if let Some(idx) = find_kw_ci(sql, "TABLE") {
        clean_ident(&sql[idx + 5..])
    } else {
        return Err("DROP TABLE 语法无效".into());
    };
    if db.tables.remove(&table_name).is_some() {
        Ok(1)
    } else if if_exists {
        Ok(0)
    } else {
        Err(format!("数据表 '{}' 不存在", table_name))
    }
}

fn exec_insert(db: &mut DbFile, sql: &str, params: &[Value]) -> Result<i64, String> {
    let into_pos = find_kw_ci(sql, "INTO").ok_or("INSERT 缺少 INTO")?;
    let val_pos = find_kw_ci(sql, "VALUES").ok_or("INSERT 缺少 VALUES")?;

    let target_part = sql[into_pos + 4..val_pos].trim();
    let (table_name, col_names): (String, Option<Vec<String>>) =
        if let Some(lp) = target_part.find('(') {
            let rp = target_part.rfind(')').ok_or("INSERT 列清单缺少右括号")?;
            let tname = clean_ident(&target_part[..lp]);
            let cols = split_top_level(&target_part[lp + 1..rp], ',')
                .into_iter()
                .map(|c| clean_ident(&c))
                .collect();
            (tname, Some(cols))
        } else {
            (clean_ident(target_part), None)
        };

    let vals_part = sql[val_pos + 6..].trim();
    let v_lp = vals_part.find('(').ok_or("INSERT VALUES 缺少左括号")?;
    let v_rp = vals_part.rfind(')').ok_or("INSERT VALUES 缺少右括号")?;
    let val_tokens = split_top_level(&vals_part[v_lp + 1..v_rp], ',');

    let table = db
        .tables
        .get_mut(&table_name)
        .ok_or_else(|| format!("数据表 '{}' 不存在", table_name))?;

    let cols = match col_names {
        Some(c) => c,
        None => table.columns.clone(),
    };
    if cols.len() != val_tokens.len() {
        return Err(format!(
            "INSERT 列数（{}）与值数（{}）不匹配",
            cols.len(),
            val_tokens.len()
        ));
    }

    let mut row = HashMap::new();
    for c in &table.columns {
        row.insert(c.clone(), Value::Null);
    }
    let mut param_idx = 0usize;
    for (col, tok) in cols.iter().zip(val_tokens.iter()) {
        let val = parse_literal_or_param(tok, params, &mut param_idx)?;
        row.insert(col.clone(), val);
    }

    if let Some(ref pk) = table.auto_inc_col {
        let need_auto = matches!(row.get(pk), None | Some(Value::Null));
        if need_auto {
            let id = table.next_id;
            table.next_id += 1;
            row.insert(pk.clone(), Value::Number(id.into()));
        } else if let Some(v) = row.get(pk).and_then(|v| v.as_i64()) {
            if v >= table.next_id {
                table.next_id = v + 1;
            }
        }
    }

    table.rows.push(row);
    Ok(1)
}

fn eval_where(
    where_clause: Option<&str>,
    row: &HashMap<String, Value>,
    params: &[Value],
    base_param_idx: usize,
) -> Result<bool, String> {
    let Some(clause) = where_clause else {
        return Ok(true);
    };
    let trimmed = clause.trim();
    if trimmed.is_empty() {
        return Ok(true);
    }

    // 先按 OR 拆分，再按 AND 拆分
    let mut p_idx = base_param_idx;
    let or_branches = split_by_kw_ci(trimmed, "OR");
    let mut any_or = false;
    for branch in or_branches {
        let and_parts = split_by_kw_ci(&branch, "AND");
        let mut all_and = true;
        for cond in and_parts {
            let matched = eval_single_cond(&cond, row, params, &mut p_idx)?;
            if !matched {
                all_and = false;
            }
        }
        if all_and {
            any_or = true;
        }
    }
    Ok(any_or)
}

fn split_by_kw_ci(s: &str, kw: &str) -> Vec<String> {
    let mut res = Vec::new();
    let mut rest = s;
    while let Some(pos) = find_kw_ci(rest, kw) {
        res.push(rest[..pos].trim().to_string());
        rest = &rest[pos + kw.len()..];
    }
    if !rest.trim().is_empty() {
        res.push(rest.trim().to_string());
    }
    res
}

fn like_match(text: &str, pattern: &str) -> bool {
    let t: Vec<char> = text.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    let mut dp = vec![vec![false; p.len() + 1]; t.len() + 1];
    dp[0][0] = true;
    for j in 1..=p.len() {
        if p[j - 1] == '%' {
            dp[0][j] = dp[0][j - 1];
        }
    }
    for i in 1..=t.len() {
        for j in 1..=p.len() {
            if p[j - 1] == '%' {
                dp[i][j] = dp[i - 1][j] || dp[i][j - 1];
            } else if p[j - 1] == '_' || p[j - 1] == t[i - 1] {
                dp[i][j] = dp[i - 1][j - 1];
            }
        }
    }
    dp[t.len()][p.len()]
}

fn eval_single_cond(
    cond: &str,
    row: &HashMap<String, Value>,
    params: &[Value],
    p_idx: &mut usize,
) -> Result<bool, String> {
    let c = cond.trim().trim_start_matches('(').trim_end_matches(')').trim();

    if let Some(pos) = find_kw_ci(c, "LIKE") {
        let col = clean_ident(&c[..pos]);
        let rhs = parse_literal_or_param(&c[pos + 4..], params, p_idx)?;
        let lhs = row.get(&col).cloned().unwrap_or(Value::Null);
        return Ok(like_match(&value_to_string(&lhs), &value_to_string(&rhs)));
    }

    let ops = [">=", "<=", "!=", "<>", "=", ">", "<"];
    for op in ops {
        if let Some(pos) = find_op_outside_quotes(c, op) {
            let col = clean_ident(&c[..pos]);
            let rhs = parse_literal_or_param(&c[pos + op.len()..], params, p_idx)?;
            let lhs = row.get(&col).cloned().unwrap_or(Value::Null);
            return Ok(compare_values(&lhs, op, &rhs));
        }
    }
    Err(format!("无法解析 WHERE 条件: {}", cond))
}

fn find_op_outside_quotes(s: &str, op: &str) -> Option<usize> {
    let mut in_s = false;
    let mut in_d = false;
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let ch = s[i..].chars().next()?;
        let clen = ch.len_utf8();
        if ch == '\'' && !in_d {
            in_s = !in_s;
        } else if ch == '"' && !in_s {
            in_d = !in_d;
        } else if !in_s && !in_d && s[i..].starts_with(op) {
            return Some(i);
        }
        i += clen;
    }
    None
}

fn compare_values(lhs: &Value, op: &str, rhs: &Value) -> bool {
    if let (Some(a), Some(b)) = (value_as_f64(lhs), value_as_f64(rhs)) {
        return match op {
            "=" => (a - b).abs() < 1e-12,
            "!=" | "<>" => (a - b).abs() >= 1e-12,
            ">" => a > b,
            ">=" => a >= b,
            "<" => a < b,
            "<=" => a <= b,
            _ => false,
        };
    }
    let a = value_to_string(lhs);
    let b = value_to_string(rhs);
    match op {
        "=" => a == b,
        "!=" | "<>" => a != b,
        ">" => a > b,
        ">=" => a >= b,
        "<" => a < b,
        "<=" => a <= b,
        _ => false,
    }
}

fn exec_update(db: &mut DbFile, sql: &str, params: &[Value]) -> Result<i64, String> {
    let set_pos = find_kw_ci(sql, "SET").ok_or("UPDATE 缺少 SET")?;
    let table_name = clean_ident(&sql[6..set_pos]);
    let after_set = &sql[set_pos + 3..];
    let (set_part, where_part) = if let Some(wp) = find_kw_ci(after_set, "WHERE") {
        (after_set[..wp].trim(), Some(after_set[wp + 5..].trim()))
    } else {
        (after_set.trim(), None)
    };

    let mut assignments = Vec::new();
    let mut param_idx = 0usize;
    for item in split_top_level(set_part, ',') {
        let eq = find_op_outside_quotes(&item, "=").ok_or("UPDATE SET 缺少 =")?;
        let col = clean_ident(&item[..eq]);
        let val = parse_literal_or_param(&item[eq + 1..], params, &mut param_idx)?;
        assignments.push((col, val));
    }

    let table = db
        .tables
        .get_mut(&table_name)
        .ok_or_else(|| format!("数据表 '{}' 不存在", table_name))?;

    let mut count = 0i64;
    for row in &mut table.rows {
        if eval_where(where_part, row, params, param_idx)? {
            for (c, v) in &assignments {
                row.insert(c.clone(), v.clone());
            }
            count += 1;
        }
    }
    Ok(count)
}

fn exec_delete(db: &mut DbFile, sql: &str, params: &[Value]) -> Result<i64, String> {
    let from_pos = find_kw_ci(sql, "FROM").ok_or("DELETE 缺少 FROM")?;
    let after_from = &sql[from_pos + 4..];
    let (table_name, where_part) = if let Some(wp) = find_kw_ci(after_from, "WHERE") {
        (
            clean_ident(&after_from[..wp]),
            Some(after_from[wp + 5..].trim()),
        )
    } else {
        (clean_ident(after_from), None)
    };

    let table = db
        .tables
        .get_mut(&table_name)
        .ok_or_else(|| format!("数据表 '{}' 不存在", table_name))?;

    let before = table.rows.len();
    let mut kept = Vec::with_capacity(before);
    for row in table.rows.drain(..) {
        if !eval_where(where_part, &row, params, 0)? {
            kept.push(row);
        }
    }
    let deleted = (before - kept.len()) as i64;
    table.rows = kept;
    Ok(deleted)
}

fn exec_select(
    db: &DbFile,
    sql: &str,
    params: &[Value],
) -> Result<Vec<HashMap<String, String>>, String> {
    let from_pos = find_kw_ci(sql, "FROM").ok_or("SELECT 缺少 FROM")?;
    let select_cols_raw = sql[6..from_pos].trim();
    let rest = sql[from_pos + 4..].trim();

    let where_pos = find_kw_ci(rest, "WHERE");
    let order_pos = find_kw_ci(rest, "ORDER");
    let limit_pos = find_kw_ci(rest, "LIMIT");

    let table_end = [where_pos, order_pos, limit_pos]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(rest.len());
    let table_name = clean_ident(&rest[..table_end]);

    let where_clause = where_pos.map(|wp| {
        let end = [order_pos, limit_pos]
            .into_iter()
            .flatten()
            .filter(|&p| p > wp)
            .min()
            .unwrap_or(rest.len());
        rest[wp + 5..end].trim()
    });

    let order_clause = order_pos.map(|op| {
        let end = limit_pos
            .filter(|&p| p > op)
            .unwrap_or(rest.len());
        let inner = rest[op + 5..end].trim();
        let after_by = if let Some(by_p) = find_kw_ci(inner, "BY") {
            inner[by_p + 2..].trim()
        } else {
            inner
        };
        let parts: Vec<&str> = after_by.split_whitespace().collect();
        let col = parts.first().map(|s| clean_ident(s)).unwrap_or_default();
        let desc = parts
            .get(1)
            .is_some_and(|s| s.eq_ignore_ascii_case("DESC"));
        (col, desc)
    });

    let limit_val = limit_pos.and_then(|lp| rest[lp + 5..].trim().parse::<usize>().ok());

    let table = db
        .tables
        .get(&table_name)
        .ok_or_else(|| format!("数据表 '{}' 不存在", table_name))?;

    let mut matched: Vec<&HashMap<String, Value>> = Vec::new();
    for row in &table.rows {
        if eval_where(where_clause, row, params, 0)? {
            matched.push(row);
        }
    }

    // 聚合查询：COUNT(*) / SUM(col) / AVG(col) / MAX(col) / MIN(col)
    let items = split_top_level(select_cols_raw, ',');
    let is_agg = items.iter().any(|it| {
        let u = it.to_ascii_uppercase();
        u.starts_with("COUNT(")
            || u.starts_with("SUM(")
            || u.starts_with("AVG(")
            || u.starts_with("MAX(")
            || u.starts_with("MIN(")
    });
    if is_agg {
        let mut out_row = HashMap::new();
        for it in &items {
            let (expr, alias) = if let Some(ap) = find_kw_ci(it, "AS") {
                (it[..ap].trim(), clean_ident(&it[ap + 2..]))
            } else {
                (it.trim(), it.trim().to_string())
            };
            let u = expr.to_ascii_uppercase();
            let val_str = if u.starts_with("COUNT(") {
                matched.len().to_string()
            } else if let (Some(lp), Some(rp)) = (expr.find('('), expr.rfind(')')) {
                let col = clean_ident(&expr[lp + 1..rp]);
                let nums: Vec<f64> = matched
                    .iter()
                    .filter_map(|r| r.get(&col).and_then(value_as_f64))
                    .collect();
                if u.starts_with("SUM(") {
                    format_clean_num(nums.iter().sum::<f64>())
                } else if u.starts_with("AVG(") {
                    if nums.is_empty() {
                        "0".into()
                    } else {
                        format_clean_num(nums.iter().sum::<f64>() / nums.len() as f64)
                    }
                } else if u.starts_with("MAX(") {
                    nums.into_iter()
                        .reduce(f64::max)
                        .map(format_clean_num)
                        .unwrap_or_default()
                } else if u.starts_with("MIN(") {
                    nums.into_iter()
                        .reduce(f64::min)
                        .map(format_clean_num)
                        .unwrap_or_default()
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            out_row.insert(alias, val_str);
        }
        return Ok(vec![out_row]);
    }

    if let Some((ref ocol, desc)) = order_clause {
        matched.sort_by(|a, b| {
            let va = a.get(ocol).unwrap_or(&Value::Null);
            let vb = b.get(ocol).unwrap_or(&Value::Null);
            let ord = match (value_as_f64(va), value_as_f64(vb)) {
                (Some(fa), Some(fb)) => fa.partial_cmp(&fb).unwrap_or(std::cmp::Ordering::Equal),
                _ => value_to_string(va).cmp(&value_to_string(vb)),
            };
            if desc { ord.reverse() } else { ord }
        });
    }

    if let Some(lim) = limit_val {
        matched.truncate(lim);
    }

    let select_all = items.len() == 1 && items[0] == "*";
    let mut results = Vec::with_capacity(matched.len());
    for row in matched {
        let mut map = HashMap::new();
        if select_all {
            for col in &table.columns {
                let v = row.get(col).map(value_to_string).unwrap_or_default();
                map.insert(col.clone(), v);
            }
        } else {
            for it in &items {
                let (col_raw, alias) = if let Some(ap) = find_kw_ci(it, "AS") {
                    (clean_ident(&it[..ap]), clean_ident(&it[ap + 2..]))
                } else {
                    let c = clean_ident(it);
                    (c.clone(), c)
                };
                let v = row.get(&col_raw).map(value_to_string).unwrap_or_default();
                map.insert(alias, v);
            }
        }
        results.push(map);
    }
    Ok(results)
}

fn format_clean_num(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{:.6}", v);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_sql_crud_like_order_agg_and_persistence() {
        let tmp = std::env::temp_dir().join(format!(
            "ling_db_test_{}.json",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path_str = tmp.to_string_lossy().to_string();

        let db = db_open(&path_str).unwrap();
        db_exec(
            &db,
            "CREATE TABLE IF NOT EXISTS 账本 (编号 INTEGER PRIMARY KEY AUTOINCREMENT, 分类 TEXT, 金额 REAL, 备注 TEXT)",
            &[],
        )
        .unwrap();
        db_exec(
            &db,
            "INSERT INTO 账本 (分类, 金额, 备注) VALUES (?, ?, ?)",
            &[json!("餐饮"), json!(38.5), json!("午餐牛肉面")],
        )
        .unwrap();
        db_exec(
            &db,
            "INSERT INTO 账本 (分类, 金额, 备注) VALUES (?, ?, ?)",
            &[json!("交通"), json!(12.0), json!("地铁通勤")],
        )
        .unwrap();
        db_exec(
            &db,
            "INSERT INTO 账本 (分类, 金额, 备注) VALUES (?, ?, ?)",
            &[json!("餐饮"), json!(61.5), json!("晚饭火锅")],
        )
        .unwrap();

        let rows = db_query(
            &db,
            "SELECT 编号, 备注, 金额 FROM 账本 WHERE 分类 = ? AND 备注 LIKE ? ORDER BY 金额 DESC LIMIT 2",
            &[json!("餐饮"), json!("%面%")],
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["备注"], "午餐牛肉面");

        let agg = db_query(
            &db,
            "SELECT COUNT(*) AS 总条数, SUM(金额) AS 总金额 FROM 账本 WHERE 分类 = ?",
            &[json!("餐饮")],
        )
        .unwrap();
        assert_eq!(agg[0]["总条数"], "2");
        assert_eq!(agg[0]["总金额"], "100");

        let upd = db_exec(
            &db,
            "UPDATE 账本 SET 金额 = ? WHERE 分类 = ?",
            &[json!(15.0), json!("交通")],
        )
        .unwrap();
        assert_eq!(upd, 1);

        assert!(db_close(&db));

        // 重新打开验证磁盘持久化
        let db2 = db_open(&path_str).unwrap();
        let all = db_query(&db2, "SELECT * FROM 账本 ORDER BY 金额 ASC", &[]).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0]["金额"], "15");

        let del = db_exec(&db2, "DELETE FROM 账本 WHERE 分类 = ?", &[json!("交通")]).unwrap();
        assert_eq!(del, 1);
        assert!(db_close(&db2));
        let _ = fs::remove_file(&tmp);
    }
}
