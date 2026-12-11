# gh-updater

[English](README.en.md) | 日本語

GitHub Releases に上がった実行ファイル(や `.app.dmg`)を監視し、SHA-256 を検証して指定フォルダへ配置し、サービスの停止・起動までを 1 プロセスで行う常駐アップデーターです。設定は TOML。

- 対応: Windows x64 / macOS arm64 / Linux x64・arm64・riscv64 (musl)
- 1 つのファイルを複数フォルダへコピー可能、対象(target)を複数まとめて監視
- 再起動方式: `exec` / `docker-compose` / `launchd` / `terminal-command` / `windows-process` / `reboot`
- 変更検出はアセットの `digest`(sha256)を状態ファイルと比較(タグが固定でも検知可能)

- 自己更新: `[self_update]` を書くと gh-updater 自身も更新(全対象の更新後に実行、`--version` で動作確認してから置換し再起動)。更新が途中で中断されても、次の起動時にサービスを起動し直す

## 使い方

```bash
gh-updater --config updater.toml          # 常駐(interval ごとに確認)
gh-updater --config updater.toml --once   # 1 回だけ確認・更新
gh-updater --config updater.toml --check  # 確認のみ(更新しない)
```

設定例は `updater.*.toml`(冒頭のコメントに構造の説明あり)。常駐化のひな形は `service/`(systemd / launchd / タスクスケジューラ / NanoKVM)。

### 配布元(GitHub / GitLab)

`source.<名前>.kind` で配布元を選ぶ(省略時は `github`)。GitHub は `repo`、GitLab は `project` を使う。

```toml
[provider.github]
token = ""                                  # 公開リポジトリのみなら空でよい

[source.example-github]
repo  = "NaeCqde/vermouth"                  # owner/repo
asset = "vermouth-server-macOS-aarch64"
# release = "v1.2.3"                        # 省略時は最新リリース

[provider.gitlab]
token = ""                                  # 公開プロジェクトのみなら空でよい
host  = "https://gitlab.com"                # 自己ホストなら https://git.example.com(末尾 / は無視)

[source.example-gitlab]
kind    = "gitlab"
project = "mendevil/avatar-uploader"        # group/project
asset   = "avatar-uploader-macOS-aarch64"   # リリースの資産リンク名(name / direct_asset_path / url の順で一致)
# tag   = "v1.2.3"                          # 省略時は最新リリース(/releases を新しい順で 1 件)
```

GitLab の資産は `assets.links[]` から選ぶ。ダウンロードは `url` をそのまま使い、`url` が無ければ `direct_asset_path` から `/releases/<tag>/downloads/<path>` を組み立てる。`provider.gitlab.token` があれば設定した GitLab ホストへのリクエストにだけ `PRIVATE-TOKEN` ヘッダを付ける(別ホストの資産リンクや署名付き URL には付けない)。

## ビルド

```bash
cargo build --release   # ホスト用
./build-cross.sh        # 5 プラットフォーム(cross + Docker)。成果物は dist/
```

`updater.minecraft.example.toml` は将来のマイクラ jar 自動更新の設計メモで、現行版では読み込めません。
