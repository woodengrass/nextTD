# 安裝時保留無法安全清理的舊版桌面

Date: 2026-12-06
Source: agent

## Need
更新時結束舊版留下的桌面；只要還有客戶端連線就保留。
使用者已接受安裝程式搬走 socket 後遭強制結束時，仍在執行的舊桌面可失去原路徑（「losing that doesn't matter at all ... just clean them up」）。這項決定不包含結束已連線或已排入佇列的客戶端。

## Tried
macOS 上的 v0.2.0 `list-sessions` 只列出工作階段，`action list-clients` 用窗格焦點產生清單，未涵蓋唯讀觀看者。即使清單為空，後續 `kill-session` 也不會再次判斷連線。
Linux 上，暫停 v0.2.0 伺服器後，客戶端的 `connect()` 仍可成功並在監聽佇列內等待；此時伺服器尚未持有已接受的描述符。暫停伺服器的程序若被強制結束，伺服器也不會自行恢復。
以發行版 v0.2.0 在 macOS arm64 及 amd64 的 Debian 12、Fedora 43、Ubuntu 20.04 各試兩次：移走 socket 後立刻以 `SIGKILL` 結束執行搬移的程序，既有桌面仍能執行鍵入的指令，原路徑仍不存在。由測試程序移回 socket 後才又能從原路徑列出及結束該工作階段。伺服器只在進入 accept 迴圈前 bind 一次。
Linux 6.1 的 [`unix_find_bsd` 與 `unix_stream_connect`](https://github.com/torvalds/linux/blob/v6.1/net/unix/af_unix.c) 先按路徑取得監聽 socket 的參照，再鎖定 socket 並排入佇列；成功路徑不會再次查詢檔名。兩步之間若執行緒被排程出去，重新命名後即使佇列暫時為空，該連線仍能成功。

## Decision
不能用重新命名後的空佇列作為結束 v0.2.0 桌面的依據：在最後一次檢查與結束之間，先前查得監聽 socket 的客戶端仍可能完成 `connect()` 並排入佇列。等候固定時間或等伺服器回應探測連線，都無法證明這種尚未入列的連線不存在。

## Revisit when
需清理的伺服器支援先停止接受新連線，再確認沒有已連線或等待接受的客戶端。
