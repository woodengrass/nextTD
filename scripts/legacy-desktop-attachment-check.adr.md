# 舊版桌面清理以 Unix socket 連線判斷是否有人使用

Date: 2026-12-06
Source: agent

## Need
更新時結束舊版留下的桌面；只要還有客戶端連線就保留。

## Tried
macOS 上的 v0.2.0 `list-sessions` 只列出工作階段，`action list-clients` 用窗格焦點產生清單，未涵蓋唯讀觀看者。即使清單為空，後續 `kill-session` 也不會再次判斷連線。

## Decision
辨識既有 tdnext 桌面伺服器，先確認沒有已接受的 Unix socket 連線，再暫停伺服器並重新確認，避免在檢查與結束之間接受新連線。無法確認則保留。

## Revisit when
需清理的伺服器都支援在伺服器端原子判斷連線並結束。
