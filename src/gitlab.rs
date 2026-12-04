//! GitLab Releases プロバイダー。GitHub と同じ使い勝手 (最新リリース / タグ指定 / 資産名で選択)。
//!
//! - 最新: `GET /api/v4/projects/:id/releases?order_by=released_at&sort=desc&per_page=1`
//! - タグ指定: `GET /api/v4/projects/:id/releases/:tag`
//! - 資産は `assets.links[]` (`name` / `url` / `direct_asset_path`)。GitLab の `permalink/latest` は無い。
//!
//! GitLab は GitHub の `digest` に当たる値を返さないため、期待する SHA-256 は同じリリースの
//! `<asset>.sha256` 資産リンクから取る (無ければエラー)。
use crate::config::Source;
use crate::http::{Http, Ureq};
use crate::release::{Asset, Release};
use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

pub const DEFAULT_HOST: &str = "https://gitlab.com";

#[derive(Debug, Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    assets: ApiAssets,
}

#[derive(Debug, Default, Deserialize)]
struct ApiAssets {
    #[serde(default)]
    links: Vec<ApiLink>,
}

#[derive(Debug, Clone, Deserialize)]
struct ApiLink {
    #[serde(default)]
    id: Option<u64>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    direct_asset_path: Option<String>,
}

pub struct Gitlab {
    http: Box<dyn Http>,
    host: String,
    token: String,
}

impl Gitlab {
    pub fn new(token: &str, host: &str) -> Self {
        Gitlab::with_http(Box::new(Ureq::new()), token, host)
    }

    /// HTTP 層を差し替えて作る (テスト用)。
    pub fn with_http(http: Box<dyn Http>, token: &str, host: &str) -> Self {
        Gitlab {
            http,
            host: normalize_host(host),
            token: token.trim().to_string(),
        }
    }

    fn api(&self, path: &str) -> String {
        format!("{}/api/v4{}", self.host, path)
    }

    /// 認証ヘッダ。トークンがあれば `PRIVATE-TOKEN`、無ければ公開プロジェクトとして取得する。
    fn token_headers(&self) -> Vec<(&str, &str)> {
        if self.token.is_empty() {
            Vec::new()
        } else {
            vec![("PRIVATE-TOKEN", self.token.as_str())]
        }
    }

    fn get_json(&self, url: &str) -> Result<String> {
        let mut headers = vec![("Accept", "application/json")];
        headers.extend(self.token_headers());
        let resp = self
            .http
            .get(url, &headers)
            .with_context(|| format!("通信失敗: {url}"))?;
        match resp.status {
            200..=299 => Ok(resp.body),
            401 => bail!("401: 認証エラー (provider.gitlab.token を確認してください): {url}"),
            403 => bail!("403: アクセスが拒否されました (非公開ならトークンが必要): {url}"),
            404 => bail!(
                "404: プロジェクト/リリースが見つかりません (非公開ならトークンが必要): {url}"
            ),
            code => bail!("HTTP {code}: {url}"),
        }
    }

    /// 最新 (タグ省略時)、または `tag` のリリース。
    pub fn release(&self, src: &Source) -> Result<Release> {
        let project = project(src)?;
        let api: ApiRelease = match src.tag() {
            Some(tag) => {
                let url = self.api(&format!(
                    "/projects/{}/releases/{}",
                    encode(project),
                    encode(tag)
                ));
                serde_json::from_str(&self.get_json(&url)?).context("リリース情報の解析に失敗")?
            }
            None => {
                let url = self.api(&format!(
                    "/projects/{}/releases?order_by=released_at&sort=desc&per_page=1",
                    encode(project)
                ));
                let list: Vec<ApiRelease> = serde_json::from_str(&self.get_json(&url)?)
                    .context("リリース情報の解析に失敗")?;
                match list.into_iter().next() {
                    Some(r) => r,
                    None => bail!("最新のリリースがありません: プロジェクト {project}"),
                }
            }
        };
        Ok(self.to_release(project, api))
    }

    fn to_release(&self, project: &str, api: ApiRelease) -> Release {
        let assets = api
            .assets
            .links
            .iter()
            .map(|l| Asset {
                id: l.id,
                name: l.name.clone(),
                size: 0, // GitLab の資産リンクはサイズを返さない
                digest: None,
                url: Some(self.link_url(project, &api.tag_name, l)),
                direct_asset_path: l.direct_asset_path.clone(),
            })
            .collect();
        Release {
            tag_name: api.tag_name,
            assets,
        }
    }

    /// ダウンロードに使う URL。`url` はそのまま使う。無い場合だけ `direct_asset_path` から
    /// `/releases/<tag>/downloads/<path>` を組み立てる。
    fn link_url(&self, project: &str, tag: &str, link: &ApiLink) -> String {
        let url = link.url.trim();
        if !url.is_empty() {
            return url.to_string();
        }
        let path = link
            .direct_asset_path
            .as_deref()
            .unwrap_or("")
            .trim_start_matches('/');
        self.api(&format!(
            "/projects/{}/releases/{}/downloads/{}",
            encode(project),
            encode(tag),
            encode(path)
        ))
    }

    /// 設定した GitLab と同じ scheme / ホスト / ポートか。資産リンクは外部 URL を指せるので、
    /// トークンを付けてよい相手をここで判定する。
    fn is_same_origin(&self, url: &str) -> bool {
        let (Ok(base), Ok(u)) = (url::Url::parse(&self.host), url::Url::parse(url)) else {
            return false;
        };
        u.scheme() == base.scheme()
            && u.host_str() == base.host_str()
            && u.port_or_known_default() == base.port_or_known_default()
    }

    pub fn expected_sha256(&self, rel: &Release, asset: &Asset) -> Result<String> {
        let sum_name = format!("{}.sha256", asset.name);
        let link = self.select_asset(rel, &sum_name).map_err(|_| {
            anyhow!("{} の SHA-256 が取得できません (GitLab は digest を返さないため、同じリリースに {sum_name} の資産リンクが必要です)", asset.name)
        })?;
        let url = link
            .url
            .as_deref()
            .with_context(|| format!("{sum_name} の URL がありません"))?;
        let text = self.get_small(url)?;
        let h = text
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("{sum_name} の形式が不正です");
        }
        Ok(h)
    }

    /// 小さなテキスト (`.sha256` など) を取り、先頭 4096 文字だけ見る。
    fn get_small(&self, url: &str) -> Result<String> {
        let mut headers = vec![("Accept", "text/plain")];
        // 資産リンクの URL は外部ホストを指せる。トークンは設定した GitLab にだけ送る。
        if self.is_same_origin(url) {
            headers.extend(self.token_headers());
        }
        let resp = self
            .http
            .get(url, &headers)
            .with_context(|| format!("通信失敗: {url}"))?;
        if !(200..=299).contains(&resp.status) {
            bail!("HTTP {}: {url}", resp.status);
        }
        Ok(resp.body.chars().take(4096).collect())
    }

    fn open(&self, url: &str) -> Result<Box<dyn Read + Send + Sync>> {
        let agent = ureq::AgentBuilder::new()
            .redirects(0) // 署名付き URL (S3 等) へ認証ヘッダを送らない
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(120))
            .user_agent("gh-updater")
            .build();
        let mut req = agent.get(url).set("Accept", "application/octet-stream");
        if !self.token.is_empty() && self.is_same_origin(url) {
            req = req.set("PRIVATE-TOKEN", &self.token);
        }
        let resp = match req.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(code, r)) => {
                let body = r.into_string().unwrap_or_default();
                match code {
                    404 => bail!("404: 資産が見つかりません (非公開ならトークンが必要): {url}"),
                    401 | 403 => bail!(
                        "{code}: 認証のエラー: {}",
                        body.chars().take(200).collect::<String>()
                    ),
                    _ => bail!("HTTP {code}: {url}"),
                }
            }
            Err(e) => return Err(anyhow!(e)).with_context(|| format!("通信失敗: {url}")),
        };
        if (300..400).contains(&resp.status()) {
            let loc = resp
                .header("Location")
                .ok_or_else(|| anyhow!("リダイレクト先がありません"))?
                .to_string();
            let r = agent.get(&loc).call().map_err(|e| {
                anyhow!(
                    "ダウンロード失敗: {}",
                    e.to_string().split('?').next().unwrap_or("")
                )
            })?;
            return Ok(r.into_reader());
        }
        Ok(resp.into_reader())
    }

    /// ディスクへストリーミングしつつ SHA-256 を計算し、期待値と照合する。
    pub fn download(&self, asset: &Asset, dest: &Path, expected_sha256: &str) -> Result<()> {
        let url = asset.url.as_deref().context("資産の URL がありません")?;
        if let Some(p) = dest.parent() {
            std::fs::create_dir_all(p)?;
        }
        let mut reader = self.open(url)?;
        let mut file = std::fs::File::create(dest)
            .with_context(|| format!("作成できません: {}", dest.display()))?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            file.write_all(&buf[..n])?;
            total += n as u64;
        }
        file.flush()?;
        let got = crate::github::hex(&hasher.finalize());
        if got != expected_sha256 {
            let _ = std::fs::remove_file(dest);
            bail!(
                "SHA-256 が一致しません ({}): 期待 {expected_sha256} / 実際 {got}",
                asset.name
            );
        }
        if asset.size != 0 && total != asset.size {
            let _ = std::fs::remove_file(dest);
            bail!(
                "サイズが一致しません ({}): 期待 {} / 実際 {total}",
                asset.name,
                asset.size
            );
        }
        Ok(())
    }

    /// `name` → `direct_asset_path` → `url` の順に一致する資産リンクを選ぶ。
    pub fn select<'a>(&self, rel: &'a Release, want: &str) -> Option<&'a Asset> {
        let want_path = want.trim_start_matches('/');
        rel.assets
            .iter()
            .find(|a| a.name == want)
            .or_else(|| {
                rel.assets.iter().find(|a| {
                    a.direct_asset_path
                        .as_deref()
                        .is_some_and(|p| p.trim_start_matches('/') == want_path)
                })
            })
            .or_else(|| {
                rel.assets.iter().find(|a| {
                    a.url.as_deref().is_some_and(|u| {
                        u == want
                            || (!want_path.is_empty() && u.ends_with(&format!("/{want_path}")))
                    })
                })
            })
    }

    pub fn select_asset<'a>(&self, rel: &'a Release, want: &str) -> Result<&'a Asset> {
        self.select(rel, want).with_context(|| {
            format!("リリース {} に {} がありません (資産リンクの name / direct_asset_path / url のどれにも一致しません)", rel.tag_name, want)
        })
    }
}

fn project(src: &Source) -> Result<&str> {
    src.project
        .as_deref()
        .context("kind = \"gitlab\" には project (group/project) が必要です")
}

/// `https://gitlab.com/` → `https://gitlab.com` (空なら既定のホスト)。
pub fn normalize_host(host: &str) -> String {
    let h = host.trim().trim_end_matches('/');
    if h.is_empty() {
        DEFAULT_HOST.to_string()
    } else {
        h.to_string()
    }
}

/// プロジェクト (`group/project`)・タグ・direct_asset_path を 1 つのパス片としてエンコードする
/// (`/` も `%2F` にする。GitLab の API はそう期待する)。
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Kind;
    use std::sync::{Arc, Mutex};

    type Seen = Arc<Mutex<Vec<(String, Vec<(String, String)>)>>>;

    /// 固定の応答を返し、送られた (URL, ヘッダ) を記録する HTTP 実装。
    struct Fake {
        status: u16,
        body: String,
        seen: Seen,
    }

    impl Fake {
        fn new(status: u16, body: &str) -> (Box<Fake>, Seen) {
            let seen: Seen = Arc::new(Mutex::new(Vec::new()));
            let fake = Box::new(Fake {
                status,
                body: body.to_string(),
                seen: seen.clone(),
            });
            (fake, seen)
        }
    }

    impl Http for Fake {
        fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<crate::http::Response> {
            self.seen.lock().unwrap().push((
                url.to_string(),
                headers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            ));
            Ok(crate::http::Response {
                status: self.status,
                body: self.body.clone(),
            })
        }
    }

    fn source(project: &str, asset: &str, tag: Option<&str>) -> Source {
        Source {
            kind: Some(Kind::Gitlab),
            provider: None,
            repo: None,
            project: Some(project.to_string()),
            asset: asset.to_string(),
            release: None,
            tag: tag.map(ToString::to_string),
        }
    }

    const RELEASES: &str = r#"[
      {
        "tag_name": "v1.4.2",
        "name": "v1.4.2",
        "assets": {
          "count": 3,
          "links": [
            {"id": 11, "name": "app-linux", "url": "https://gitlab.com/mendevil/avatar-uploader/-/releases/v1.4.2/downloads/app-linux", "direct_asset_path": "/app-linux", "link_type": "other"},
            {"id": 12, "name": "app-linux.sha256", "url": "https://gitlab.com/mendevil/avatar-uploader/-/releases/v1.4.2/downloads/app-linux.sha256", "link_type": "other"},
            {"id": 13, "name": "avatar-uploader-windows-x64", "url": "https://example.invalid/win.zip", "link_type": "package"}
          ]
        }
      },
      {"tag_name": "v1.4.1", "assets": {"links": []}}
    ]"#;

    #[test]
    fn picks_latest_release_and_asset_by_name() {
        let (http, seen) = Fake::new(200, RELEASES);
        let gl = Gitlab::with_http(http, "", "https://gitlab.com/");
        let rel = gl
            .release(&source("mendevil/avatar-uploader", "app-linux", None))
            .unwrap();
        assert_eq!(rel.tag_name, "v1.4.2");
        let a = gl.select_asset(&rel, "app-linux").unwrap();
        assert_eq!(a.name, "app-linux");
        assert_eq!(
            a.url.as_deref(),
            Some(
                "https://gitlab.com/mendevil/avatar-uploader/-/releases/v1.4.2/downloads/app-linux"
            )
        );
        // 最新は released_at の降順で 1 件だけを取りに行く (プロジェクトはエンコードされる)
        let (url, headers) = &seen.lock().unwrap()[0];
        assert_eq!(
            url,
            "https://gitlab.com/api/v4/projects/mendevil%2Favatar-uploader/releases?order_by=released_at&sort=desc&per_page=1"
        );
        assert!(headers.iter().all(|(k, _)| k != "PRIVATE-TOKEN"));
    }

    #[test]
    fn tag_lookup_is_url_encoded() {
        let (http, seen) = Fake::new(
            200,
            r#"{"tag_name": "release/1.0", "assets": {"links": []}}"#,
        );
        let gl = Gitlab::with_http(http, "", "https://gitlab.example.com");
        let rel = gl
            .release(&source("group/sub/proj", "x", Some("release/1.0")))
            .unwrap();
        assert_eq!(rel.tag_name, "release/1.0");
        assert_eq!(
            seen.lock().unwrap()[0].0,
            "https://gitlab.example.com/api/v4/projects/group%2Fsub%2Fproj/releases/release%2F1.0"
        );
    }

    #[test]
    fn direct_asset_path_builds_download_url() {
        let (http, _) = Fake::new(
            200,
            r#"{"tag_name":"v2.0","assets":{"links":[{"name":"pkg","url":"","direct_asset_path":"/bin/app"}]}}"#,
        );
        let gl = Gitlab::with_http(http, "", "https://gitlab.com/");
        let rel = gl
            .release(&source("group/proj", "bin/app", Some("v2.0")))
            .unwrap();
        let a = gl.select_asset(&rel, "bin/app").unwrap();
        assert_eq!(
            a.url.as_deref(),
            Some(
                "https://gitlab.com/api/v4/projects/group%2Fproj/releases/v2.0/downloads/bin%2Fapp"
            )
        );
    }

    #[test]
    fn url_is_used_as_is_when_present() {
        let (http, _) = Fake::new(
            200,
            r#"{"tag_name":"v2.0","assets":{"links":[{"name":"pkg","url":"https://example.com/x/y.zip","direct_asset_path":"/bin/app"}]}}"#,
        );
        let gl = Gitlab::with_http(http, "", "https://gitlab.com");
        let rel = gl
            .release(&source("group/proj", "bin/app", Some("v2.0")))
            .unwrap();
        // direct_asset_path で選んでも、ダウンロードは url をそのまま使う
        let a = gl.select_asset(&rel, "bin/app").unwrap();
        assert_eq!(a.url.as_deref(), Some("https://example.com/x/y.zip"));
    }

    #[test]
    fn select_falls_back_to_direct_path_then_url() {
        let (http, _) = Fake::new(
            200,
            r#"{"tag_name":"v2.0","assets":{"links":[
                {"name":"other","url":"https://gitlab.com/a/b/-/releases/v2.0/downloads/x/app"},
                {"name":"pkg","url":"https://gitlab.com/a/b/-/releases/v2.0/downloads/d/x"}
            ]}}"#,
        );
        let gl = Gitlab::with_http(http, "", "https://gitlab.com");
        let rel = gl.release(&source("a/b", "x", Some("v2.0"))).unwrap();
        // name に一致しないので、url の末尾で一致させる
        assert_eq!(gl.select_asset(&rel, "x/app").unwrap().name, "other");
    }

    #[test]
    fn missing_asset_error_names_release_and_asset() {
        let (http, _) = Fake::new(200, RELEASES);
        let gl = Gitlab::with_http(http, "", "https://gitlab.com");
        let rel = gl
            .release(&source("mendevil/avatar-uploader", "app-linux", None))
            .unwrap();
        let e = gl.select_asset(&rel, "nope").unwrap_err().to_string();
        assert!(e.contains("v1.4.2"), "{e}");
        assert!(e.contains("nope"), "{e}");
    }

    #[test]
    fn token_header_only_when_set() {
        let (http, seen) = Fake::new(200, RELEASES);
        let gl = Gitlab::with_http(http, " s3cr3t ", "https://gitlab.com");
        gl.release(&source("mendevil/avatar-uploader", "app-linux", None))
            .unwrap();
        let headers = &seen.lock().unwrap()[0].1;
        assert!(
            headers
                .iter()
                .any(|(k, v)| k == "PRIVATE-TOKEN" && v == "s3cr3t"),
            "{headers:?}"
        );
    }

    #[test]
    fn sha256_comes_from_asset_link() {
        struct Two(String, String);
        impl Http for Two {
            fn get(&self, url: &str, _h: &[(&str, &str)]) -> Result<crate::http::Response> {
                let body = if url.ends_with(".sha256") {
                    self.1.clone()
                } else {
                    self.0.clone()
                };
                Ok(crate::http::Response { status: 200, body })
            }
        }
        let release_json = r#"{"tag_name":"v1","assets":{"links":[
            {"name":"app","url":"https://example.com/app"},
            {"name":"app.sha256","url":"https://example.com/app.sha256"}]}}"#;
        let sum = "a".repeat(64);
        let gl = Gitlab::with_http(
            Box::new(Two(release_json.to_string(), format!("{sum}  app\n"))),
            "",
            "https://gitlab.com",
        );
        let rel = gl.release(&source("a/b", "app", Some("v1"))).unwrap();
        let a = gl.select_asset(&rel, "app").unwrap();
        assert_eq!(gl.expected_sha256(&rel, a).unwrap(), sum);
    }

    #[test]
    fn token_is_not_sent_to_external_asset_links() {
        let (http, seen) = Fake::new(200, &format!("{}  app\n", "a".repeat(64)));
        let gl = Gitlab::with_http(http, "s3cr3t", "https://gitlab.com");
        gl.get_small("https://downloads.example.com/app.sha256")
            .unwrap();
        let headers = seen.lock().unwrap()[0].1.clone();
        assert!(
            headers.iter().all(|(k, _)| k != "PRIVATE-TOKEN"),
            "{headers:?}"
        );
        // ホストに見せかけた userinfo でも外部ホストへは送らない
        gl.get_small("https://gitlab.com@evil.example/app.sha256")
            .unwrap();
        let headers = seen.lock().unwrap()[1].1.clone();
        assert!(
            headers.iter().all(|(k, _)| k != "PRIVATE-TOKEN"),
            "{headers:?}"
        );
    }

    #[test]
    fn token_is_sent_to_same_host_asset_links() {
        let (http, seen) = Fake::new(200, &format!("{}  app\n", "a".repeat(64)));
        let gl = Gitlab::with_http(http, "s3cr3t", "https://gitlab.com");
        gl.get_small("https://gitlab.com/group/proj/-/releases/v1/downloads/app.sha256")
            .unwrap();
        let headers = &seen.lock().unwrap()[0].1;
        assert!(
            headers
                .iter()
                .any(|(k, v)| k == "PRIVATE-TOKEN" && v == "s3cr3t"),
            "{headers:?}"
        );
    }

    #[test]
    fn not_found_mentions_token() {
        let (http, _) = Fake::new(404, r#"{"message":"404 Project Not Found"}"#);
        let gl = Gitlab::with_http(http, "", "https://gitlab.com");
        let e = gl
            .release(&source("group/missing", "x", None))
            .unwrap_err()
            .to_string();
        assert!(e.contains("404"), "{e}");
        assert!(e.contains("トークン"), "{e}");
    }

    #[test]
    fn host_is_normalized() {
        assert_eq!(normalize_host("https://gitlab.com/"), "https://gitlab.com");
        assert_eq!(
            normalize_host(" https://gitlab.example.com// "),
            "https://gitlab.example.com"
        );
        assert_eq!(normalize_host(""), DEFAULT_HOST);
    }
}
