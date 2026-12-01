# Goals

## Goals
- 建立插件導向的終端機桌面，由核心和多個插件組成，具體功能由插件提供。
- host 與 view 宣告介面相容性，讓不同架構的 host 可透過相容介面或 adapter 支援插件。
- 使用對象暫不限定。

## Non-goals
- 不強制啟用 Desktop host 以外的插件作為啟動條件。
- 不提供插件沙箱；插件是以使用者權限執行的可信任程式。
- 不考慮使用未修改的 stock Zellij。

## Constraints
- 保留既有使用者設定與工作階段；VM 是獨立副本，也不得刪除或覆寫其中的設定與 session。
- 插件提供的外部工具自動安裝須先取得使用者確認；允許使用者自行安裝。
- 正式支援 Linux x86-64 與 macOS Apple Silicon（arm64）。
