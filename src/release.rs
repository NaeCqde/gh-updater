//! 配布元 (GitHub / GitLab) の違いを吸収したリリースと資産。
//! 取得方法 (HTTP ヘッダ、URL の組み立て) は各プロバイダーが知っている。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag_name: String,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    /// GitHub のアセット id (GitLab の資産リンクでは None)
    pub id: Option<u64>,
    /// 表示名 (GitHub: アセット名、GitLab: 資産リンクの name)
    pub name: String,
    /// 分かっているバイト数。GitLab の資産リンクはサイズを返さないので 0 (検証しない)。
    pub size: u64,
    /// "sha256:<hex>" (GitHub が付与)
    pub digest: Option<String>,
    /// ダウンロードに使う URL (GitLab)
    pub url: Option<String>,
    /// GitLab の direct_asset_path (`/releases/<tag>/downloads/<path>` の <path> 部分)
    pub direct_asset_path: Option<String>,
}
