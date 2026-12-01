# macOS 核心 IPC 測試使用短的暫存路徑

Date: 2026-11-29
Source: agent

## Need
在 macOS 執行釘選 Zellij 的 IPC 測試。

## Tried
在 Apple Silicon，Zellij 0.45.1 測試使用預設 `/var/folders/...` 時，socket 路徑超過 Darwin `sockaddr_un` 上限；改用 `/tmp` 下的短路徑則通過。

## Decision
核心測試使用 `/tmp` 下的獨立短目錄。

## Revisit when
釘選的 Zellij 已讓 IPC 測試自行使用短路徑。
