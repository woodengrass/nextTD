# 從 Files 開啟目錄

在專案根目錄執行，`TDNEXT_STATE_DIR` 請指向要試用的桌面狀態目錄：

```sh
export TDNEXT_STATE_DIR="${TDNEXT_STATE_DIR:?}"
cargo build --release --manifest-path examples/directory-list/Cargo.toml
(
    dest="$(mktemp -d)" || exit
    trap 'rm -rf -- "$dest"' EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    cp examples/directory-list/plugin.toml examples/directory-list/target/release/directory-list "$dest/" &&
        tdnext plugin add "$dest"
) &&
tdnext enable files &&
tdnext desktop .
```

在 Files 選目錄，按 `o`，用上下鍵選 **Directory listing** 後按 Enter。
Shell 也啟用時，兩者都會出現在同一個選單。
看完浮動窗格內的 `ls -la` 輸出後，在該窗格按 `Ctrl+p` 再按 `x` 關閉窗格，回到 Files。

`companion` 是不佔用窗格的程式；`./` 相對於 manifest 所在目錄。
`open_with::serve` 連到目前工作階段，註冊 `tdnext.open-with.v1` 並宣告就緒。
回呼收到所選目錄的 `&Path`；成功啟動後回 `Ok(())`，失敗回 `io::Error`。
每次選擇只派給所選實例一次；逾時不重試，提供者離線就撤銷註冊。

從獨立的 Rust 專案開始，可參考[插件作者指南](../../docs/plugin-guide.md)。
