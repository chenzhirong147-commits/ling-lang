use crate::manifest::{DepSpec, LingManifest};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedPackage {
    pub name: String,
    pub source: String,
    pub checksum: String,
    pub files: usize,
}

#[derive(Debug, Clone, Default)]
pub struct LingLock {
    pub lock_version: u32,
    pub packages: BTreeMap<String, LockedPackage>,
}

fn strip_lock_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_double && !in_single => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn validate_pkg_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains('\0')
        || trimmed.contains(':')
    {
        return Err(format!(
            "非法包名 '{}'：包名不能包含路径分隔符、'..' 或 ':'",
            name
        ));
    }
    Ok(())
}

impl LingLock {
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self {
                lock_version: 1,
                packages: BTreeMap::new(),
            };
        };
        let mut lock = Self {
            lock_version: 1,
            packages: BTreeMap::new(),
        };
        let mut cur_name = String::new();
        let mut cur_source = String::new();
        let mut cur_checksum = String::new();
        let mut cur_files = 0usize;

        let flush = |lock: &mut Self, name: &mut String, source: &mut String, checksum: &mut String, files: &mut usize| {
            if !name.is_empty() {
                lock.packages.insert(
                    name.clone(),
                    LockedPackage {
                        name: std::mem::take(name),
                        source: std::mem::take(source),
                        checksum: std::mem::take(checksum),
                        files: *files,
                    },
                );
                *files = 0;
            }
        };

        for line in raw.lines() {
            let trimmed = strip_lock_comment(line).trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed == "[[package]]" {
                flush(&mut lock, &mut cur_name, &mut cur_source, &mut cur_checksum, &mut cur_files);
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim();
                let val = v.trim().trim_matches('"').trim_matches('\'');
                match key {
                    "lock_version" => lock.lock_version = val.parse().unwrap_or(1),
                    "name" => cur_name = val.to_string(),
                    "source" => cur_source = val.to_string(),
                    "checksum" => cur_checksum = val.to_string(),
                    "files" => cur_files = val.parse().unwrap_or(0),
                    _ => {}
                }
            }
        }
        flush(&mut lock, &mut cur_name, &mut cur_source, &mut cur_checksum, &mut cur_files);
        lock
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let mut out = String::new();
        out.push_str("# 灵语（Ling）依赖锁定文件（由 ling add / ling install 自动生成）\n");
        out.push_str(&format!("lock_version = {}\n", self.lock_version.max(1)));
        for pkg in self.packages.values() {
            out.push_str("\n[[package]]\n");
            out.push_str(&format!("name = \"{}\"\n", pkg.name));
            out.push_str(&format!("source = \"{}\"\n", pkg.source));
            out.push_str(&format!("checksum = \"{}\"\n", pkg.checksum));
            out.push_str(&format!("files = {}\n", pkg.files));
        }
        fs::write(path, out).map_err(|e| format!("写入 '{}' 失败: {}", path.display(), e))
    }
}

/// 添加纯 .ling 依赖包：`ling add <包名> <路径|Git仓库|URL|registry:版本> [--rev <分支/标签>] [--registry <地址>]`
pub fn cmd_add(project_dir: &Path, name: &str, source_arg: &str, rev: Option<&str>) -> Result<(), String> {
    cmd_add_with_registry(project_dir, name, source_arg, rev, None)
}

pub fn cmd_add_with_registry(
    project_dir: &Path,
    name: &str,
    source_arg: &str,
    rev: Option<&str>,
    registry_override: Option<&str>,
) -> Result<(), String> {
    validate_pkg_name(name)?;
    let manifest_path = project_dir.join("ling.toml");
    let mut manifest = LingManifest::load_from_path(&manifest_path).unwrap_or_else(|| {
        let mut m = LingManifest::default();
        if let Some(dir_name) = project_dir.file_name().and_then(|s| s.to_str()) {
            m.name = dir_name.to_string();
        }
        m
    });

    let mut spec = DepSpec::parse_value(source_arg);
    if let Some(reg_url) = registry_override {
        spec = match spec {
            DepSpec::Registry { version, .. } => DepSpec::Registry {
                registry: reg_url.to_string(),
                version,
            },
            _ => DepSpec::Registry {
                registry: reg_url.to_string(),
                version: source_arg
                    .trim_start_matches("registry:")
                    .trim_start_matches('@')
                    .to_string(),
            },
        };
    }
    if let (DepSpec::Git { rev: r, .. }, Some(explicit_rev)) = (&mut spec, rev) {
        *r = Some(explicit_rev.to_string());
    }

    let locked = install_one(project_dir, name, &spec)?;
    manifest.dependencies.insert(name.to_string(), spec);
    manifest.save_to_path(&manifest_path)?;

    let lock_path = project_dir.join("ling.lock");
    let mut lock = LingLock::load(&lock_path);
    lock.packages.insert(name.to_string(), locked.clone());
    lock.save(&lock_path)?;

    println!(
        "已添加依赖 '{}' ({}) -> .ling_packages/{} [{} 个文件, 校验 {}]",
        name, locked.source, name, locked.files, locked.checksum
    );
    println!("可在 .ling 代码中直接使用: 引入 “{}”", name);
    Ok(())
}

/// 根据 ling.toml 与 ling.lock 还原并校验全部依赖：`ling install`
pub fn cmd_install(project_dir: &Path) -> Result<(), String> {
    let manifest_path = project_dir.join("ling.toml");
    let manifest = LingManifest::load_from_path(&manifest_path)
        .ok_or_else(|| format!("未找到项目配置文件 '{}'", manifest_path.display()))?;
    let lock_path = project_dir.join("ling.lock");
    let old_lock = LingLock::load(&lock_path);
    let mut new_lock = LingLock {
        lock_version: 1,
        packages: BTreeMap::new(),
    };

    if manifest.dependencies.is_empty() {
        println!("ling.toml 中暂无声明依赖包。");
        return Ok(());
    }

    for (name, spec) in &manifest.dependencies {
        let locked = install_one(project_dir, name, spec)?;
        if let Some(prev) = old_lock.packages.get(name) {
            if prev.checksum != locked.checksum {
                println!(
                    "  [更新] {} 校验值变更: {} -> {}",
                    name, prev.checksum, locked.checksum
                );
            } else {
                println!(
                    "  [校验一致] {} ({} 个文件, {})",
                    name, locked.files, locked.checksum
                );
            }
        } else {
            println!(
                "  [已安装] {} ({} 个文件, {})",
                name, locked.files, locked.checksum
            );
        }
        new_lock.packages.insert(name.clone(), locked);
    }

    new_lock.save(&lock_path)?;
    println!(
        "全部 {} 个依赖包已同步完成，锁定文件已更新至 {}",
        new_lock.packages.len(),
        lock_path.display()
    );
    Ok(())
}

/// 移除依赖：`ling remove <包名>`
pub fn cmd_remove(project_dir: &Path, name: &str) -> Result<(), String> {
    validate_pkg_name(name)?;
    let manifest_path = project_dir.join("ling.toml");
    let mut manifest = LingManifest::load_from_path(&manifest_path)
        .ok_or_else(|| format!("未找到 '{}'", manifest_path.display()))?;
    let existed = manifest.dependencies.remove(name).is_some();
    manifest.save_to_path(&manifest_path)?;

    let lock_path = project_dir.join("ling.lock");
    let mut lock = LingLock::load(&lock_path);
    lock.packages.remove(name);
    lock.save(&lock_path)?;

    let pkg_dir = project_dir.join(".ling_packages").join(name);
    if pkg_dir.exists() {
        let _ = fs::remove_dir_all(&pkg_dir);
    }
    if existed {
        println!("已移除依赖 '{}' 并清理 .ling_packages/{}", name, name);
    } else {
        println!("依赖 '{}' 不在 ling.toml 中（已清理残留缓存）。", name);
    }
    Ok(())
}

/// 列出当前项目依赖与锁定状态
pub fn cmd_list(project_dir: &Path) -> Result<(), String> {
    let manifest_path = project_dir.join("ling.toml");
    let manifest = LingManifest::load_from_path(&manifest_path)
        .ok_or_else(|| format!("未找到 '{}'", manifest_path.display()))?;
    let lock = LingLock::load(&project_dir.join("ling.lock"));
    if manifest.dependencies.is_empty() {
        println!("当前项目无外部依赖包。");
        return Ok(());
    }
    println!("项目 '{}' 依赖清单 ({} 个):", manifest.name, manifest.dependencies.len());
    for (name, spec) in &manifest.dependencies {
        let status = match lock.packages.get(name) {
            Some(l) => format!("已锁定 [{}]", l.checksum),
            None => "未安装（请运行 ling install）".to_string(),
        };
        println!("  - {} = {}  |  {}", name, spec.to_toml_value(), status);
    }
    Ok(())
}

fn install_one(project_dir: &Path, name: &str, spec: &DepSpec) -> Result<LockedPackage, String> {
    validate_pkg_name(name)?;
    let packages_root = project_dir.join(".ling_packages");
    fs::create_dir_all(&packages_root)
        .map_err(|e| format!("创建依赖目录 '{}' 失败: {}", packages_root.display(), e))?;
    let pkg_dir = packages_root.join(name);
    let staging_dir = packages_root.join(format!(".{}.tmp_install", name));
    if staging_dir.exists() {
        let _ = fs::remove_dir_all(&staging_dir);
    }
    fs::create_dir_all(&staging_dir)
        .map_err(|e| format!("创建暂存目录 '{}' 失败: {}", staging_dir.display(), e))?;

    let install_res: Result<String, String> = match spec {
        DepSpec::Path(raw_path) => {
            let src = if Path::new(raw_path).is_absolute() {
                PathBuf::from(raw_path)
            } else {
                project_dir.join(raw_path)
            };
            if !src.exists() {
                Err(format!("本地依赖路径不存在: {}", src.display()))
            } else if src.is_file() {
                let target_file = staging_dir.join("lib.ling");
                fs::copy(&src, &target_file)
                    .map(|_| format!("path:{}", raw_path.replace('\\', "/")))
                    .map_err(|e| format!("复制单文件依赖 '{}' 失败: {}", src.display(), e))
            } else {
                copy_dir_filtered(&src, &staging_dir)
                    .map(|_| format!("path:{}", raw_path.replace('\\', "/")))
            }
        }
        DepSpec::Git { url, rev } => {
            let mut cmd = Command::new("git");
            cmd.arg("clone").arg("--depth").arg("1");
            if let Some(r) = rev {
                cmd.arg("--branch").arg(r);
            }
            cmd.arg(url).arg(&staging_dir);
            let mut cloned_ok = false;
            let mut last_err = String::new();
            match cmd.output() {
                Ok(output) if output.status.success() => {
                    cloned_ok = true;
                }
                Ok(output) => {
                    last_err = String::from_utf8_lossy(&output.stderr).to_string();
                }
                Err(e) => {
                    last_err = format!("执行 git clone 失败（请确认已安装 git）: {}", e);
                }
            }
            // 若 rev 是 commit SHA（--branch 不支持直接检出 SHA），回退到完整 clone + git checkout <rev>
            if !cloned_ok {
                if let Some(r) = rev {
                    let _ = fs::remove_dir_all(&staging_dir);
                    let _ = fs::create_dir_all(&staging_dir);
                    if let Ok(out) = Command::new("git")
                        .arg("clone")
                        .arg(url)
                        .arg(&staging_dir)
                        .output()
                    {
                        if out.status.success() {
                            if let Ok(co) = Command::new("git")
                                .arg("-C")
                                .arg(&staging_dir)
                                .arg("checkout")
                                .arg(r)
                                .output()
                            {
                                if co.status.success() {
                                    cloned_ok = true;
                                } else {
                                    last_err = String::from_utf8_lossy(&co.stderr).to_string();
                                }
                            }
                        } else {
                            last_err = String::from_utf8_lossy(&out.stderr).to_string();
                        }
                    }
                }
            }
            if cloned_ok {
                let _ = fs::remove_dir_all(staging_dir.join(".git"));
                Ok(match rev {
                    Some(r) => format!("git:{}#{}", url, r),
                    None => format!("git:{}", url),
                })
            } else {
                Err(format!("拉取 Git 依赖 '{}' 失败:\n{}", url, last_err))
            }
        }
        DepSpec::Url(url) => {
            let target_file = staging_dir.join("lib.ling");
            let ok = Command::new("curl")
                .args(["-fsSL", url, "-o"])
                .arg(&target_file)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !ok {
                Err(format!("下载远程 .ling 依赖 '{}' 失败（需要 curl）", url))
            } else {
                Ok(format!("url:{}", url))
            }
        }
        DepSpec::Registry { registry, version } => {
            crate::registry::download_registry_package(registry, name, version, &staging_dir)
                .map(|(resolved_ver, _)| format!("registry:{}#{}", registry, resolved_ver))
        }
    };

    let source_desc = match install_res {
        Ok(desc) => desc,
        Err(e) => {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(e);
        }
    };

    if pkg_dir.exists() {
        let _ = fs::remove_dir_all(&pkg_dir);
    }
    fs::rename(&staging_dir, &pkg_dir)
        .map_err(|e| format!("提交依赖目录 '{}' 失败: {}", pkg_dir.display(), e))?;

    let (checksum, files) = hash_package_dir(&pkg_dir)?;
    Ok(LockedPackage {
        name: name.to_string(),
        source: source_desc,
        checksum,
        files,
    })
}

fn copy_dir_filtered(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("创建目录 '{}' 失败: {}", dst.display(), e))?;
    let entries = fs::read_dir(src)
        .map_err(|e| format!("读取目录 '{}' 失败: {}", src.display(), e))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(
            name_str.as_ref(),
            ".git" | "target" | ".ling_packages" | ".env" | "node_modules"
        ) {
            continue;
        }
        let sp = entry.path();
        let dp = dst.join(&name);
        if sp.is_dir() {
            copy_dir_filtered(&sp, &dp)?;
        } else {
            fs::copy(&sp, &dp).map_err(|e| format!("复制文件 '{}' 失败: {}", sp.display(), e))?;
        }
    }
    Ok(())
}

fn hash_package_dir(dir: &Path) -> Result<(String, usize), String> {
    let mut files = Vec::new();
    collect_files_sorted(dir, dir, &mut files)?;
    files.sort();
    // FNV-1a 128-bit 组合哈希（零外部依赖、跨平台完全确定）
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    for rel in &files {
        for &b in rel.as_bytes() {
            h1 ^= b as u64;
            h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
        }
        let bytes = fs::read(dir.join(rel))
            .map_err(|e| format!("计算校验读取 '{}' 失败: {}", rel, e))?;
        for &b in &bytes {
            h1 ^= b as u64;
            h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
            h2 ^= (b as u64).rotate_left(3);
            h2 = h2.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    Ok((format!("fnv1a:{:016x}{:016x}", h1, h2), files.len()))
}

fn collect_files_sorted(root: &Path, cur: &Path, out: &mut Vec<String>) -> Result<(), String> {
    let entries = fs::read_dir(cur)
        .map_err(|e| format!("读取目录 '{}' 失败: {}", cur.display(), e))?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_files_sorted(root, &p, out)?;
        } else if let Ok(rel) = p.strip_prefix(root) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pkg_add_lock_and_import_resolution() {
        let tmp = std::env::temp_dir().join(format!(
            "ling_pkg_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let vendor = tmp.join("vendor_geo");
        let app_dir = tmp.join("my_app");
        fs::create_dir_all(&vendor).unwrap();
        fs::create_dir_all(&app_dir).unwrap();

        fs::write(
            vendor.join("lib.ling"),
            "函数 圆面积（半径：小数）-》 小数 ｛\n    返回 3.14 × 半径 × 半径\n｝\n",
        )
        .unwrap();

        cmd_add(&app_dir, "几何包", "../vendor_geo", None).unwrap();
        assert!(app_dir.join("ling.toml").exists());
        assert!(app_dir.join("ling.lock").exists());
        assert!(app_dir.join(".ling_packages").join("几何包").join("lib.ling").exists());

        // 校验 ling install 可复现且校验值一致
        cmd_install(&app_dir).unwrap();

        // 校验 ling_parser 能通过 `引入 “几何包”` 直接加载该包
        let main_file = app_dir.join("main.ling");
        fs::write(
            &main_file,
            "引入 “几何包”\n流程 主流程（）-》 小数 ｛\n    返回 圆面积（2.0）\n｝\n",
        )
        .unwrap();
        let (prog, _) = ling_parser::parse_file_with_imports(&main_file).unwrap();
        assert!(prog.decls.iter().any(|d| matches!(d, ling_ast::TopDecl::Flow(f) if f.name == "圆面积")));

        cmd_remove(&app_dir, "几何包").unwrap();
        assert!(!app_dir.join(".ling_packages").join("几何包").exists());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_pkg_lock_preserves_hash_inside_quotes_and_rejects_traversal() {
        assert!(validate_pkg_name("../evil").is_err());
        assert!(validate_pkg_name("a/b").is_err());
        assert!(validate_pkg_name("a\\b").is_err());
        assert!(validate_pkg_name("合法包_1").is_ok());

        let tmp = std::env::temp_dir().join("ling_lock_hash_test.lock");
        let mut lock = LingLock::default();
        lock.packages.insert(
            "网络包".into(),
            LockedPackage {
                name: "网络包".into(),
                source: "git:https://example.com/repo.git#v1.2.3".into(),
                checksum: "fnv1a:0123456789abcdef".into(),
                files: 3,
            },
        );
        lock.save(&tmp).unwrap();
        let reloaded = LingLock::load(&tmp);
        let _ = fs::remove_file(&tmp);
        assert_eq!(
            reloaded.packages["网络包"].source,
            "git:https://example.com/repo.git#v1.2.3"
        );
    }
}
