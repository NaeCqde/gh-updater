//! 配布元の共通の口。`source.<名前>` の `kind` で GitHub / GitLab を選ぶ。
use crate::config::{Config, Kind, Source};
use crate::github::Github;
use crate::gitlab::Gitlab;
use crate::release::{Asset, Release};
use anyhow::{Context, Result};
use std::path::Path;

pub trait Provider {
    /// リリース (最新、または source のタグ) を取る。
    fn release(&self, src: &Source) -> Result<Release>;

    /// 設定の `asset` に合う資産を選ぶ。既定は名前の完全一致。
    fn select_asset<'a>(&self, rel: &'a Release, want: &str) -> Result<&'a Asset> {
        rel.assets
            .iter()
            .find(|a| a.name == want)
            .with_context(|| format!("リリース {} に {} がありません", rel.tag_name, want))
    }

    /// 期待する SHA-256 (16進、小文字)。
    fn expected_sha256(&self, src: &Source, rel: &Release, asset: &Asset) -> Result<String>;

    /// ディスクへストリーミングしつつ SHA-256 を検証する。
    fn download(
        &self,
        src: &Source,
        asset: &Asset,
        dest: &Path,
        expected_sha256: &str,
    ) -> Result<()>;
}

fn repo(src: &Source) -> Result<&str> {
    src.repo
        .as_deref()
        .context("kind = \"github\" には repo (owner/repo) が必要です")
}

impl Provider for Github {
    fn release(&self, src: &Source) -> Result<Release> {
        Github::release(self, repo(src)?, src.tag())
    }

    fn expected_sha256(&self, src: &Source, rel: &Release, asset: &Asset) -> Result<String> {
        Github::expected_sha256(self, repo(src)?, rel, asset)
    }

    fn download(
        &self,
        src: &Source,
        asset: &Asset,
        dest: &Path,
        expected_sha256: &str,
    ) -> Result<()> {
        Github::download(self, repo(src)?, asset, dest, expected_sha256)
    }
}

impl Provider for Gitlab {
    fn release(&self, src: &Source) -> Result<Release> {
        Gitlab::release(self, src)
    }

    fn select_asset<'a>(&self, rel: &'a Release, want: &str) -> Result<&'a Asset> {
        Gitlab::select_asset(self, rel, want)
    }

    fn expected_sha256(&self, _src: &Source, rel: &Release, asset: &Asset) -> Result<String> {
        Gitlab::expected_sha256(self, rel, asset)
    }

    fn download(
        &self,
        _src: &Source,
        asset: &Asset,
        dest: &Path,
        expected_sha256: &str,
    ) -> Result<()> {
        Gitlab::download(self, asset, dest, expected_sha256)
    }
}

/// 設定にある両方のプロバイダーを持ち、source ごとに振り分ける。
pub struct Providers {
    github: Github,
    gitlab: Gitlab,
}

impl Providers {
    pub fn new(cfg: &Config) -> Self {
        Providers {
            github: Github::new(&cfg.provider.github.token),
            gitlab: Gitlab::new(&cfg.provider.gitlab.token, &cfg.provider.gitlab.host),
        }
    }

    pub fn get(&self, src: &Source) -> &dyn Provider {
        match src.kind() {
            Kind::Github => &self.github,
            Kind::Gitlab => &self.gitlab,
        }
    }
}
