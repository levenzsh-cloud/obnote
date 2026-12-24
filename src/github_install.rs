//! GitHub Release 直接安装：Obsidian 式「输入 owner/repo 装插件」。
//!
//! 安全模型不降级：下载到的资产一律组装成与市场相同的插件包，
//! 走 `market::verify_package`（签名验证/apiVersion/manifest 校验/
//! TSX 静态校验）→ 确认页（来源/哈希/权限/源码可审计）→
//! `market::install_package` 暂存换装、默认禁用、启用逐权限审批。
//! 吊销名单在确认时复检（与市场同一路径）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::market::{self, VerifiedPackage};

/// 单个资产下载上限（与市场包上限同级）。
const MAX_ASSET_BYTES: usize = 32 * 1024 * 1024;
/// Release JSON 上限。
const MAX_RELEASE_JSON_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRef {
    pub owner: String,
    pub repo: String,
    /// URL 里带的 tag（如 /releases/tag/v1.2.0），可被显式输入覆盖。
    pub tag: Option<String>,
}

fn valid_segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        && !s.starts_with('.')
        && !s.contains("..")
}

/// 解析用户输入：`owner/repo`、完整 GitHub URL（可带 .git、
/// /releases、/releases/tag/<tag> 后缀）、`git@github.com:owner/repo.git`。
pub fn parse_repo_input(input: &str) -> Result<RepoRef, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("请输入 GitHub 仓库，如 owner/repo 或 https://github.com/owner/repo".into());
    }
    let mut tag = None;
    let path: String = if let Some(rest) = raw.strip_prefix("git@github.com:") {
        rest.to_string()
    } else if let Some(rest) = raw
        .strip_prefix("https://github.com/")
        .or_else(|| raw.strip_prefix("http://github.com/"))
        .or_else(|| raw.strip_prefix("github.com/"))
        .or_else(|| raw.strip_prefix("www.github.com/"))
    {
        rest.to_string()
    } else if raw.contains("://") {
        return Err("只支持 github.com 的仓库地址".into());
    } else {
        raw.to_string()
    };
    let path = path.trim_end_matches('/');
    let mut parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return Err(format!("无法解析仓库「{input}」，请用 owner/repo 形式"));
    }
    // /releases/tag/<tag> 后缀提取 tag，其余多余路径忽略（容错）。
    if parts.len() >= 5 && parts[2] == "releases" && parts[3] == "tag" {
        tag = Some(parts[4].to_string());
    }
    let owner = parts[0].to_string();
    let repo = parts[1].trim_end_matches(".git").to_string();
    parts.clear();
    if !valid_segment(&owner) || !valid_segment(&repo) {
        return Err(format!(
            "仓库名不合法「{owner}/{repo}」（只允许字母数字与 - _ .）"
        ));
    }
    Ok(RepoRef { owner, repo, tag })
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    #[serde(default)]
    pub size: u64,
    pub browser_download_url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub target_commitish: String,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

pub fn parse_release_json(text: &str) -> Result<Release, String> {
    serde_json::from_str(text).map_err(|e| format!("GitHub Release 响应解析失败：{e}"))
}

/// 资产选择结果：整包或散文件（二选一，多义报错）。
#[derive(Debug, Clone, PartialEq)]
pub enum AssetSelection {
    Package(ReleaseAsset),
    Loose {
        manifest: ReleaseAsset,
        sources: Vec<ReleaseAsset>,
        signature: Option<ReleaseAsset>,
        readme: Option<ReleaseAsset>,
    },
}

pub fn select_assets(release: &Release) -> Result<AssetSelection, String> {
    let packages: Vec<&ReleaseAsset> = release
        .assets
        .iter()
        .filter(|a| a.name.ends_with(&format!(".{}", market::PACKAGE_EXT)))
        .collect();
    let manifest = release.assets.iter().find(|a| a.name == "manifest.json");
    let main_tsx = release.assets.iter().find(|a| a.name == "main.tsx");
    if packages.len() > 1 {
        return Err(format!(
            "Release {} 里有 {} 个 .{} 包资产，无法确定装哪一个；请作者只保留一个",
            release.tag_name,
            packages.len(),
            market::PACKAGE_EXT
        ));
    }
    if let Some(package) = packages.first() {
        if manifest.is_some() && main_tsx.is_some() {
            return Err(format!(
                "Release {} 同时有 .{} 包和散文件（manifest.json + main.tsx），二选一发布，避免多义",
                release.tag_name,
                market::PACKAGE_EXT
            ));
        }
        return Ok(AssetSelection::Package((*package).clone()));
    }
    let (Some(manifest), Some(_)) = (manifest, main_tsx) else {
        return Err(format!(
            "Release {} 缺少插件资产：需要 manifest.json + main.tsx（散文件）或一个 .{} 包；现有资产：{}",
            release.tag_name,
            market::PACKAGE_EXT,
            if release.assets.is_empty() {
                "（无）".to_string()
            } else {
                release
                    .assets
                    .iter()
                    .map(|a| a.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ));
    };
    let sources: Vec<ReleaseAsset> = release
        .assets
        .iter()
        .filter(|a| a.name.ends_with(".tsx") || a.name.ends_with(".ts"))
        .cloned()
        .collect();
    Ok(AssetSelection::Loose {
        manifest: manifest.clone(),
        sources,
        signature: release
            .assets
            .iter()
            .find(|a| a.name == "signature.json")
            .cloned(),
        readme: release
            .assets
            .iter()
            .find(|a| a.name == "README.md")
            .cloned(),
    })
}

/// 安装来源记录（更新检查与审计用）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginSource {
    pub repo: String,
    pub tag: String,
    pub version: String,
    /// 主资产（包或 main.tsx）的 sha256。
    pub asset_sha256: String,
    #[serde(default)]
    pub release_url: String,
}

fn sources_path(vault_root: &Path) -> PathBuf {
    vault_root.join(".obnote").join("plugin-sources.json")
}

pub fn load_sources(vault_root: &Path) -> BTreeMap<String, PluginSource> {
    std::fs::read_to_string(sources_path(vault_root))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn record_source(vault_root: &Path, plugin_id: &str, source: PluginSource) {
    let mut all = load_sources(vault_root);
    all.insert(plugin_id.to_string(), source);
    let path = sources_path(vault_root);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&all) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// tag 是否比已装版本新（tag 形如 v1.2.0 / 1.2.0）。
pub fn tag_is_newer(tag: &str, installed_version: &str) -> bool {
    market::version_tuple(tag) > market::version_tuple(installed_version)
}

// ---------------------------------------------------------------------------
// 网络（GitHub 公共 API，无 token；https + 大小上限 + 超时）
// ---------------------------------------------------------------------------

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(std::time::Duration::from_secs(15)))
        .timeout_recv_response(Some(std::time::Duration::from_secs(60)))
        .build()
        .into()
}

fn http_get(url: &str, cap: usize, accept: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err("只允许 https:// 下载".into());
    }
    let mut response = agent()
        .get(url)
        .header("User-Agent", "ObNote")
        .header("Accept", accept)
        .call()
        .map_err(|e| match &e {
            ureq::Error::StatusCode(403) | ureq::Error::StatusCode(429) => {
                "GitHub API 限速（未登录每小时 60 次），请稍后再试".to_string()
            }
            ureq::Error::StatusCode(404) => {
                "GitHub 上找不到该仓库或 Release（404）：检查 owner/repo 与 tag，私有仓库暂不支持"
                    .into()
            }
            _ => format!("请求 GitHub 失败：{e}"),
        })?;
    let mut reader = response.body_mut().as_reader();
    let mut out = Vec::new();
    use std::io::Read;
    let mut buf = [0u8; 8192];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("下载失败：{e}"))?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() > cap {
            return Err(format!("下载内容超过 {}MB 上限", cap / 1024 / 1024));
        }
    }
    Ok(out)
}

pub fn fetch_release(repo: &RepoRef, tag: Option<&str>) -> Result<Release, String> {
    let url = match tag.or(repo.tag.as_deref()) {
        Some(tag) if !tag.trim().is_empty() => format!(
            "https://api.github.com/repos/{}/{}/releases/tags/{}",
            repo.owner,
            repo.repo,
            tag.trim()
        ),
        _ => format!(
            "https://api.github.com/repos/{}/{}/releases/latest",
            repo.owner, repo.repo
        ),
    };
    let bytes = http_get(&url, MAX_RELEASE_JSON_BYTES, "application/vnd.github+json")?;
    parse_release_json(&String::from_utf8_lossy(&bytes))
}

/// 下载并组装、校验插件包。返回 (校验后包, 来源记录)。
/// 签名若存在由 verify_package 强制验过；无签名 signer=None，
/// 确认页红警告（与市场一致）。
pub fn fetch_package(
    repo: &RepoRef,
    tag: Option<&str>,
) -> Result<(VerifiedPackage, PluginSource), String> {
    let release = fetch_release(repo, tag)?;
    let selection = select_assets(&release)?;
    let (package_bytes, asset_sha256) = match &selection {
        AssetSelection::Package(asset) => {
            let bytes = http_get(&asset.browser_download_url, MAX_ASSET_BYTES, "*/*")?;
            let sha = market::sha256_hex(&bytes);
            (bytes, sha)
        }
        AssetSelection::Loose {
            manifest,
            sources,
            signature,
            readme,
        } => {
            let mut files: Vec<(String, Vec<u8>)> = Vec::new();
            files.push((
                "manifest.json".into(),
                http_get(&manifest.browser_download_url, MAX_ASSET_BYTES, "*/*")?,
            ));
            let mut main_sha = String::new();
            for source in sources {
                let bytes = http_get(&source.browser_download_url, MAX_ASSET_BYTES, "*/*")?;
                if source.name == "main.tsx" {
                    main_sha = market::sha256_hex(&bytes);
                }
                files.push((source.name.clone(), bytes));
            }
            if let Some(readme) = readme {
                files.push((
                    "README.md".into(),
                    http_get(&readme.browser_download_url, MAX_ASSET_BYTES, "*/*")?,
                ));
            }
            if let Some(signature) = signature {
                files.push((
                    "signature.json".into(),
                    http_get(&signature.browser_download_url, MAX_ASSET_BYTES, "*/*")?,
                ));
            }
            (market::tar_write(&files), main_sha)
        }
    };
    let package = verify_github_package(&package_bytes)?;
    let source = PluginSource {
        repo: format!("{}/{}", repo.owner, repo.repo),
        tag: release.tag_name.clone(),
        version: package.manifest.version.clone(),
        asset_sha256,
        release_url: release.html_url.clone(),
    };
    Ok((package, source))
}

/// GitHub 包校验：市场管线（验签/apiVersion/manifest/TSX 静态）
/// + 只收 TSX 公开轨道。
pub fn verify_github_package(bytes: &[u8]) -> Result<VerifiedPackage, String> {
    let package = market::verify_package(bytes)?;
    if package.manifest.kind != crate::plugin::PluginKind::Tsx {
        return Err(
            "GitHub 安装只支持 TSX 插件（唯一公开轨道）；声明式/WASM 请改用 TSX 版本".into(),
        );
    }
    Ok(package)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_repo_input_forms() {
        let r = parse_repo_input("acme/task-board").unwrap();
        assert_eq!(
            (r.owner.as_str(), r.repo.as_str(), r.tag),
            ("acme", "task-board", None)
        );
        let r = parse_repo_input("https://github.com/acme/task-board").unwrap();
        assert_eq!(r.repo, "task-board");
        let r = parse_repo_input("https://github.com/acme/task-board.git/").unwrap();
        assert_eq!(r.repo, "task-board");
        let r = parse_repo_input("https://github.com/acme/task-board/releases/tag/v1.2.0").unwrap();
        assert_eq!(r.tag.as_deref(), Some("v1.2.0"));
        let r = parse_repo_input("git@github.com:acme/task-board.git").unwrap();
        assert_eq!(r.owner, "acme");
        assert!(parse_repo_input("").is_err());
        assert!(parse_repo_input("justone").is_err());
        assert!(parse_repo_input("https://gitlab.com/a/b").is_err());
        assert!(parse_repo_input("../evil").is_err());
        assert!(parse_repo_input("a/b c").is_err());
    }

    fn release_with(names: &[&str]) -> Release {
        Release {
            tag_name: "v1.0.0".into(),
            html_url: String::new(),
            target_commitish: String::new(),
            assets: names
                .iter()
                .map(|n| ReleaseAsset {
                    name: n.to_string(),
                    size: 1,
                    browser_download_url: format!("https://example.com/{n}"),
                })
                .collect(),
        }
    }

    #[test]
    fn select_assets_rules() {
        // 散文件
        match select_assets(&release_with(&["manifest.json", "main.tsx", "util.ts"])).unwrap() {
            AssetSelection::Loose { sources, .. } => assert_eq!(sources.len(), 2),
            _ => panic!("expected loose"),
        }
        // 整包
        assert!(matches!(
            select_assets(&release_with(&["acme.demo-1.0.0.obnote-plugin"])).unwrap(),
            AssetSelection::Package(_)
        ));
        // 多包多义
        assert!(select_assets(&release_with(&["a.obnote-plugin", "b.obnote-plugin"])).is_err());
        // 包+散文件多义
        assert!(select_assets(&release_with(&[
            "a.obnote-plugin",
            "manifest.json",
            "main.tsx"
        ]))
        .is_err());
        // 缺资产
        let err = select_assets(&release_with(&["notes.zip"])).unwrap_err();
        assert!(err.contains("manifest.json"), "{err}");
        assert!(select_assets(&release_with(&[])).is_err());
    }

    #[test]
    fn parse_release_mock_json() {
        let text = r#"{"tag_name":"v2.0.0","html_url":"https://github.com/a/b/releases/tag/v2.0.0","target_commitish":"main","assets":[{"name":"manifest.json","size":10,"browser_download_url":"https://github.com/a/b/releases/download/v2.0.0/manifest.json"},{"name":"main.tsx","size":20,"browser_download_url":"https://github.com/a/b/releases/download/v2.0.0/main.tsx"}]}"#;
        let release = parse_release_json(text).unwrap();
        assert_eq!(release.tag_name, "v2.0.0");
        assert_eq!(release.assets.len(), 2);
        assert!(parse_release_json("not json").is_err());
    }

    #[test]
    fn tag_version_compare() {
        assert!(tag_is_newer("v1.2.0", "1.1.9"));
        assert!(!tag_is_newer("v1.2.0", "1.2.0"));
        assert!(!tag_is_newer("v1.1.0", "1.2.0"));
    }

    fn tsx_files(manifest_extra: &str) -> Vec<(String, Vec<u8>)> {
        vec![
            (
                "manifest.json".into(),
                format!(
                    r#"{{"id":"acme.demo","name":"演示","version":"1.0.0","kind":"tsx","apiVersion":"1.0","permissions":[] {manifest_extra}}}"#
                )
                .into_bytes(),
            ),
            (
                "main.tsx".into(),
                b"export default function App() { return <Text>hi</Text>; }".to_vec(),
            ),
        ]
    }

    #[test]
    fn rejection_paths() {
        // 正常 TSX 通过
        assert!(verify_github_package(&market::tar_write(&tsx_files(""))).is_ok());
        // apiVersion 超范围拒
        let mut files = tsx_files("");
        files[0].1 = String::from_utf8(files[0].1.clone())
            .unwrap()
            .replace("\"1.0\"", "\"2.0\"")
            .into_bytes();
        assert!(verify_github_package(&market::tar_write(&files)).is_err());
        // 坏签名拒
        let mut files = tsx_files("");
        files.push((
            "signature.json".into(),
            br#"{"publicKey":"00","signature":"00","files":{}}"#.to_vec(),
        ));
        assert!(verify_github_package(&market::tar_write(&files)).is_err());
    }

    #[test]
    fn sources_roundtrip() {
        let dir = std::env::temp_dir().join(format!("obnote-gh-src-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        record_source(
            &dir,
            "acme.demo",
            PluginSource {
                repo: "acme/demo".into(),
                tag: "v1.0.0".into(),
                version: "1.0.0".into(),
                asset_sha256: "ab".into(),
                release_url: String::new(),
            },
        );
        let loaded = load_sources(&dir);
        assert_eq!(loaded["acme.demo"].repo, "acme/demo");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
