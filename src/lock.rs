//! 多重実行の防止。状態ファイルの隣のロックファイルに OS の排他ロック (flock / LockFileEx) を取る。
//!
//! ロックはプロセスが終了すれば (異常終了でも) OS が解放するので、「ロックファイルは残っているが
//! gh-updater のプロセスはいない」場合は取得に成功し、そのまま実行できる。ロックが取れないときは
//! 生きているプロセスが更新の最中ということなので、実行をやめる (常駐側は少し待ってやり直す)。

use anyhow::{Context, Result};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, Write};
use std::path::Path;

/// 取得したロック。破棄 (drop) すると解放される。
pub struct Lock {
    _file: File,
}

/// ロックファイルを開く。Unix では O_NOFOLLOW を付け、置かれていたシンボリックリンクの先の
/// ファイルを `set_len(0)` で切り詰めないようにする (ロックファイル自身を開けなくなる)。
fn open_lock_file(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    opts.open(path)
}

/// ロックを取る。取れたら `Some`、別のプロセスが持っていれば `None` (そのプロセスの PID を中に入れて返す)。
pub fn try_acquire(path: &Path) -> Result<std::result::Result<Lock, Option<u32>>> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).ok();
    }
    let mut file = open_lock_file(path).with_context(|| format!("ロックファイル {} を開けません", path.display()))?;
    match file.try_lock() {
        Ok(()) => {
            file.set_len(0).ok();
            file.rewind().ok();
            write!(file, "{}", std::process::id()).ok();
            file.flush().ok();
            Ok(Ok(Lock { _file: file }))
        }
        Err(TryLockError::WouldBlock) => {
            let mut s = String::new();
            file.read_to_string(&mut s).ok();
            Ok(Err(s.trim().parse().ok()))
        }
        Err(TryLockError::Error(e)) => Err(e).with_context(|| format!("ロックファイル {} をロックできません", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_symlinked_lock_file_is_not_followed() {
        let dir = std::env::temp_dir().join(format!("gh-updater-lock-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let victim = dir.join("victim");
        std::fs::write(&victim, b"original").unwrap();
        let path = dir.join("state.lock");
        std::os::unix::fs::symlink(&victim, &path).unwrap();

        assert!(try_acquire(&path).is_err());
        assert_eq!(std::fs::read(&victim).unwrap(), b"original");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
