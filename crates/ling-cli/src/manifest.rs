use std::fs;
use std::path::Path;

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
        }
    }
}

impl LingManifest {
    pub fn load_from_cwd() -> Option<Self> {
        let p = Path::new("ling.toml");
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
            let trimmed = line.split('#').next().unwrap_or("").trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                section = trimmed[1..trimmed.len() - 1].trim().to_lowercase();
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim().to_lowercase();
                let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
                match (section.as_str(), key.as_str()) {
                    ("project" | "", "name") => m.name = val,
                    ("project" | "", "version") => m.version = val,
                    ("project" | "", "entry") => m.entry = val,
                    ("project" | "", "default_flow" | "flow") => {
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
                    ("serve", "cache") => m.serve_cache = matches!(val.as_str(), "true" | "真" | "1"),
                    ("serve", "watch") => m.serve_watch = matches!(val.as_str(), "true" | "真" | "1"),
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
"#,
            project_name
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_ling_toml() {
        let raw = r#"
[project]
name = "demo-ai"
entry = "src/app.ling"
default_flow = "分类入口"

[serve]
host = "0.0.0.0"
port = 9000
cache = true
watch = true
"#;
        let m = LingManifest::parse(raw);
        assert_eq!(m.name, "demo-ai");
        assert_eq!(m.entry, "src/app.ling");
        assert_eq!(m.default_flow.as_deref(), Some("分类入口"));
        assert_eq!(m.serve_host, "0.0.0.0");
        assert_eq!(m.serve_port, 9000);
        assert!(m.serve_cache);
        assert!(m.serve_watch);
    }
}
