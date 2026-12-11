//! HTTP GET の最小抽象。テストでは固定の応答を返す実装に差し替える
//! (ネットワークに出ない)。大きなアセットのダウンロードは各プロバイダーが
//! ストリーミングで行うので、ここはメタデータ取得用。
use anyhow::{anyhow, Result};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

/// HTTP GET。4xx / 5xx も `Ok(Response)` で返し、扱いは呼び出し側が決める。
pub trait Http: Send + Sync {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response>;
}

/// ureq を使う実装。
pub struct Ureq {
    agent: ureq::Agent,
}

impl Ureq {
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .redirects(0) // 認証ヘッダを別ホスト (S3 等) へ送らないため、リダイレクトは手動で辿る
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(60))
            .user_agent("gh-updater")
            .build();
        Ureq { agent }
    }
}

impl Default for Ureq {
    fn default() -> Self {
        Ureq::new()
    }
}

impl Http for Ureq {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response> {
        let mut req = self.agent.get(url);
        for (k, v) in headers {
            req = req.set(k, v);
        }
        match req.call() {
            Ok(r) => {
                let status = r.status();
                Ok(Response {
                    status,
                    body: r.into_string()?,
                })
            }
            Err(ureq::Error::Status(code, r)) => Ok(Response {
                status: code,
                body: r.into_string().unwrap_or_default(),
            }),
            Err(e) => Err(anyhow!(e)),
        }
    }
}
