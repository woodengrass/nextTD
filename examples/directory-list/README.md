# 從 Files 開啟目錄

在專案根目錄執行，`TDNEXT_STATE_DIR` 請指向要試用的桌面狀態目錄：

```sh
cargo build --release --manifest-path examples/directory-list/Cargo.toml
dest="${TDNEXT_STATE_DIR:?}/plugins/directory-list"
mkdir -p "$dest"
cp examples/directory-list/plugin.toml examples/directory-list/target/release/directory-list "$dest/"
tdnext install directory-list
tdnext enable directory-list
tdnext enable files
tdnext desktop .
```

在 Files 選目錄，按 `o`，用上下鍵選 **Directory listing** 後按 Enter。
Shell 也啟用時，兩者都會出現在同一個選單。

`companion` 是不佔用窗格的程式；`./` 相對於 manifest 所在目錄。
`open_with::serve` 連到目前工作階段，註冊 `tdnext.open-with.v1` 並宣告就緒。
回呼收到所選目錄的 `&Path`；成功啟動後回 `Ok(())`，失敗回 `io::Error`。
每次選擇只派給所選實例一次；逾時不重試，提供者離線就撤銷註冊。
