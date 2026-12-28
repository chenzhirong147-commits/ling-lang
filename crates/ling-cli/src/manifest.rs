use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DepSpec {
    Path(String),
    Git { url: String, rev: Option<String> },
    Url(String),
    Registry { registry: String, version: String },
}

impl DepSpec {
    pub fn to_toml_value(&self) -> String {
        match self {
            DepSpec::Path(p) => format!("{{ path = \"{}\" }}", p.replace('\\', "/")),
            DepSpec::Git { url, rev: Some(r) } => {
                format!("{{ git = \"{}\", rev = \"{}\" }}", url, r)
            }
            DepSpec::Git { url, rev: None } => format!("{{ git = \"{}\" }}", url),
            DepSpec::Url(u) => format!("{{ url = \"{}\" }}", u),
            DepSpec::Registry { registry, version } => format!(
                "{{ registry = \"{}\", version = \"{}\" }}",
                registry, version
            ),
        }
    }

    pub fn parse_value(raw: &str) -> Self {
        let s = raw.trim();
        if s.starts_with('{') && s.ends_with('}') {
            let inner = &s[1..s.len() - 1];
            let mut path_v = None;
            let mut git_v = None;
            let mut rev_v = None;
            let mut url_v = None;
            let mut reg_v = None;
            let mut ver_v = None;
            for part in inner.split(',') {
                if let Some((k, v)) = part.split_once('=') {
                    let kk = k.trim().to_lowercase();
                    let vv = v.trim().trim_matches('"').trim_matches('\'').to_string();
                    match kk.as_str() {
                        "path" | "路径" => path_v = Some(vv),
                        "git" => git_v = Some(vv),
                        "rev" | "branch" | "tag" => rev_v = Some(vv),
                        "url" | "链接" => url_v = Some(vv),
                        "registry" | "注册中心" => reg_v = Some(vv),
                        "version" | "版本" => ver_v = Some(vv),
                        _ => {}
                    }
                }
            }
            if let Some(p) = path_v {
                return DepSpec::Path(p);
            }
            if let Some(g) = git_v {
                return DepSpec::Git {
                    url: g,
                    rev: rev_v.or(ver_v),
                };
            }
            if let Some(r) = reg_v {
                return DepSpec::Registry {
                    registry: r,
                    version: ver_v.unwrap_or_else(|| "latest".to_string()),
                };
            }
            if let Some(v) = ver_v {
                return DepSpec::Registry {
                    registry: crate::registry::default_registry_url(),
                    version: v,
                };
            }
            if let Some(u) = url_v {
                return DepSpec::Url(u);
            }
        }
        let cleaned = s.trim_matches('"').trim_matches('\'').to_string();
        if let Some(rest) = cleaned.strip_prefix("registry:") {
            if let Some((url, ver)) = rest.rsplit_once('#') {
                if url.starts_with("http://") || url.starts_with("https://") {
                    return DepSpec::Registry {
                        registry: url.to_string(),
                        version: ver.to_string(),
                    };
                }
            }
            return DepSpec::Registry {
                registry: crate::registry::default_registry_url(),
                version: if rest.is_empty() {
                    "latest".to_string()
                } else {
                    rest.to_string()
                },
            };
        }
        if let Some(ver) = cleaned.strip_prefix('@') {
            return DepSpec::Registry {
                registry: crate::registry::default_registry_url(),
                version: if ver.is_empty() {
                    "latest".to_string()
                } else {
                    ver.to_string()
                },
            };
        }
        if cleaned.ends_with(".git") || cleaned.starts_with("git@") {
            DepSpec::Git {
                url: cleaned,
                rev: None,
            }
        } else if cleaned.starts_with("http://") || cleaned.starts_with("https://") {
            if cleaned.ends_with(".ling") {
                DepSpec::Url(cleaned)
            } else {
                DepSpec::Git {
                    url: cleaned,
                    rev: None,
                }
            }
        } else {
            DepSpec::Path(cleaned)
        }
    }
}

#[derive(Debug, Clone)]
pub struct LingManifest {
    pub name: String,
    pub version: String,
    pub entry: String,
    pub default_flow: Option<String>,
    pub serve_host: String,
    pub serve_port: u16,
    pub serve_cache: bool,
    pub serve_watch: bool,
    pub serve_sessions_dir: Option<String>,
    pub dependencies: BTreeMap<String, DepSpec>,
}

impl Default for LingManifest {
    fn default() -> Self {
        Self {
            name: "ling-app".into(),
            version: "0.1.0".into(),
            entry: "main.ling".into(),
            default_flow: None,
            serve_host: "127.0.0.1".into(),
            serve_port: 8080,
            serve_cache: false,
            serve_watch: false,
            serve_sessions_dir: None,
            dependencies: BTreeMap::new(),
        }
    }
}

impl LingManifest {
    pub fn load_from_cwd() -> Option<Self> {
        Self::load_from_path(Path::new("ling.toml"))
    }

    pub fn load_from_path(p: &Path) -> Option<Self> {
        if !p.exists() {
            return None;
        }
        let raw = fs::read_to_string(p).ok()?;
        Some(Self::parse(&raw))
    }

    pub fn parse(raw: &str) -> Self {
        let mut m = Self::default();
        let mut section = String::new();
        for line in raw.lines() {
            let trimmed = strip_toml_comment(line).trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                section = trimmed[1..trimmed.len() - 1].trim().to_lowercase();
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let raw_key = k.trim().trim_matches('"').trim_matches('\'');
                let key_lower = raw_key.to_lowercase();
                if section == "dependencies" || section == "依赖" {
                    m.dependencies
                        .insert(raw_key.to_string(), DepSpec::parse_value(v));
                    continue;
                }
                let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
                match (section.as_str(), key_lower.as_str()) {
                    ("project" | "package" | "项目" | "包" | "", "name" | "名称") => m.name = val,
                    ("project" | "package" | "项目" | "包" | "", "version" | "版本") => m.version = val,
                    ("project" | "package" | "项目" | "包" | "", "entry" | "入口") => m.entry = val,
                    ("project" | "package" | "项目" | "包" | "", "default_flow" | "flow" | "默认流程") => {
                        if !val.is_empty() {
                            m.default_flow = Some(val);
                        }
                    }
                    ("serve", "host") => m.serve_host = val,
                    ("serve", "port") => {
                        if let Ok(p) = val.parse::<u16>() {
                            m.serve_port = p;
                        }
                    }
                    ("serve", "cache") => {
                        m.serve_cache = matches!(val.as_str(), "true" | "真" | "1")
                    }
                    ("serve", "watch") => {
                        m.serve_watch = matches!(val.as_str(), "true" | "真" | "1")
                    }
                    ("serve", "sessions_dir") => {
                        if !val.is_empty() {
                            m.serve_sessions_dir = Some(val);
                        }
                    }
                    _ => {}
                }
            }
        }
        m
    }

    pub fn to_toml_string(&self) -> String {
        let mut out = String::new();
        out.push_str("# 灵语（Ling）项目配置文件\n[project]\n");
        out.push_str(&format!("name = \"{}\"\n", self.name));
        out.push_str(&format!("version = \"{}\"\n", self.version));
        out.push_str(&format!("entry = \"{}\"\n", self.entry));
        if let Some(ref flow) = self.default_flow {
            out.push_str(&format!("default_flow = \"{}\"\n", flow));
        }
        out.push_str("\n[serve]\n");
        out.push_str(&format!("host = \"{}\"\n", self.serve_host));
        out.push_str(&format!("port = {}\n", self.serve_port));
        out.push_str(&format!("cache = {}\n", self.serve_cache));
        out.push_str(&format!("watch = {}\n", self.serve_watch));
        if let Some(ref sd) = self.serve_sessions_dir {
            out.push_str(&format!("sessions_dir = \"{}\"\n", sd));
        }
        if !self.dependencies.is_empty() {
            out.push_str("\n[dependencies]\n");
            for (name, spec) in &self.dependencies {
                out.push_str(&format!("{} = {}\n", name, spec.to_toml_value()));
            }
        }
        out
    }

    pub fn save_to_path(&self, p: &Path) -> Result<(), String> {
        fs::write(p, self.to_toml_string())
            .map_err(|e| format!("写入 '{}' 失败: {}", p.display(), e))
    }

    pub fn default_template(project_name: &str) -> String {
        format!(
            r#"# 灵语（Ling）项目配置文件
[project]
name = "{}"
version = "0.1.0"
entry = "main.ling"
default_flow = "主流程"

[serve]
host = "127.0.0.1"
port = 8080
cache = true
watch = true

[dependencies]
"#,
            project_name
        )
    }
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        match ch {
            '"' => in_double = true,
            '\'' => in_single = true,
            '#' => return &line[..idx],
            _ => {}
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_ling_toml() {
        let raw = r#"
[project]
name = "demo-ai" # 行尾注释
entry = "src/app.ling"
default_flow = "分类入口"

[serve]
host = "0.0.0.0"
port = 9000
cache = true
watch = true

[dependencies]
数学扩展 = { path = "./vendor/math_ext" }
远程工具 = { git = "https://github.com/example/ling-tools.git", rev = "v0.1.0" }
带井号链接 = { url = "https://example.com/lib.ling#v2" } # 尾部注释
"#;
        let m = LingManifest::parse(raw);
        assert_eq!(m.name, "demo-ai");
        assert_eq!(m.entry, "src/app.ling");
        assert_eq!(m.default_flow.as_deref(), Some("分类入口"));
        assert_eq!(m.serve_host, "0.0.0.0");
        assert_eq!(m.serve_port, 9000);
        assert!(m.serve_cache);
        assert!(m.serve_watch);
        assert_eq!(
            m.dependencies.get("数学扩展"),
            Some(&DepSpec::Path("./vendor/math_ext".into()))
        );
        assert_eq!(
            m.dependencies.get("远程工具"),
            Some(&DepSpec::Git {
                url: "https://github.com/example/ling-tools.git".into(),
                rev: Some("v0.1.0".into()),
            })
        );
        assert_eq!(
            m.dependencies.get("带井号链接"),
            Some(&DepSpec::Url("https://example.com/lib.ling#v2".into()))
        );
    }
}
