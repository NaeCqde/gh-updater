//! 適用済みの版 (アセットの SHA-256) を記録する。タグが固定名 "latest" でも更新を検出できる。
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub targets: BTreeMap<String, Applied>,
    /// 「停止 → 配置 → 起動」の途中にあるターゲット名。プロセスが途中で落ちても、
    /// 次の起動時にサービスを必ず起動し直すための印。
    #[serde(default)]
    pub in_progress: Vec<String>,
    #[serde(skip)]
    path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Applied {
    pub sha256: String,
    pub tag: String,
    /// 更新(配置)は済んでいるが、サービスの起動に失敗して保留中。macOS のセキュリティの
    /// 許可待ちなど、人が許可するまで通らない失敗でも、許可後に起動だけを再試行できる。
    #[serde(default)]
    pub start_pending: bool,
}

impl State {
    pub fn has_pending(&self) -> bool {
        self.targets.values().any(|a| a.start_pending)
    }

    pub fn mark_in_progress(&mut self, name: &str) -> Result<()> {
        if !self.in_progress.iter().any(|n| n == name) {
            self.in_progress.push(name.to_string());
            self.save()?;
        }
        Ok(())
    }

    pub fn clear_in_progress(&mut self, name: &str) -> Result<()> {
        if self.in_progress.iter().any(|n| n == name) {
            self.in_progress.retain(|n| n != name);
            self.save()?;
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<State> {
        let mut s: State = match std::fs::read_to_string(path) {
            Ok(t) => serde_json::from_str(&t).with_context(|| format!("状態ファイルが壊れています: {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(e).with_context(|| format!("状態ファイルを読めません: {}", path.display())),
        };
        s.path = path.to_path_buf();
        Ok(s)
    }

    pub fn save(&self) -> Result<()> {
        if let Some(p) = self.path.parent() {
            std::fs::create_dir_all(p)?;
        }
        let tmp = self.path.with_extension("tmp");
        // 一時ファイルは O_EXCL で作る (置かれていたシンボリックリンクの先のファイルを壊さない)
        let mut f = crate::install::create_new_file(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(self)?)?;
        f.flush()?;
        drop(f);
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

/// 状態の置き場所 (設定で state_file を指定しなければ OS 標準)。
pub fn default_state_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into())).join("gh-updater")
    }
    #[cfg(target_os = "macos")]
    {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join("Library/Application Support/gh-updater")
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if std::env::var("USER").map(|u| u == "root").unwrap_or(false) {
            PathBuf::from("/var/lib/gh-updater")
        } else {
            PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".local/state/gh-updater")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_state_without_start_pending_still_loads() {
        let dir = std::env::temp_dir().join(format!("gh-updater-state-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        std::fs::write(&path, r#"{"targets":{"a":{"sha256":"x","tag":"latest"}}}"#).unwrap();
        let mut s = State::load(&path).unwrap();
        assert!(!s.targets["a"].start_pending);
        assert!(!s.has_pending());
        s.targets.get_mut("a").unwrap().start_pending = true;
        s.save().unwrap();
        assert!(State::load(&path).unwrap().has_pending());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn save_does_not_write_through_a_symlink() {
        let dir = std::env::temp_dir().join(format!("gh-updater-state-symlink-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let victim = dir.join("victim");
        std::fs::write(&victim, b"original").unwrap();
        std::os::unix::fs::symlink(&victim, dir.join("state.tmp")).unwrap();

        let mut s = State::load(&path).unwrap();
        s.targets.insert("a".into(), Applied { sha256: "x".into(), tag: "latest".into(), start_pending: false });
        s.save().unwrap();

        assert_eq!(std::fs::read(&victim).unwrap(), b"original");
        assert!(State::load(&path).unwrap().targets.contains_key("a"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
