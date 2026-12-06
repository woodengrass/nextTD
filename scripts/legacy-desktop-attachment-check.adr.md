# 安裝時清理已斷線的舊版桌面

Date: 2026-12-06
Source: user

## Decision
安裝或更新後，清理該安裝目的地目前與過往版本（包括已刪除版本）留下的斷線桌面，並回報數量。先移走 socket，再確認伺服器身分與目前有無已接受的連線；只要仍有連線（包括唯讀觀看者），或安裝程式收到 `SIGINT`／`SIGTERM`，即復原路徑。不使用 `SIGSTOP`，清理失敗不影響安裝。
使用者接受與清理同時連入的客戶端可能被斷開，也接受安裝程式移走 socket 後若遭 `SIGKILL`，仍在執行的舊桌面可能失去原路徑。

## Tried
macOS 上的 v0.2.0 `list-sessions` 只列出工作階段，`action list-clients` 用窗格焦點產生清單，未涵蓋唯讀觀看者。即使清單為空，後續 `kill-session` 也不會再次判斷連線。
Linux 上，暫停 v0.2.0 伺服器後，客戶端的 `connect()` 仍可成功並在監聽佇列內等待；此時伺服器尚未持有已接受的描述符。暫停伺服器的程序若被強制結束，伺服器也不會自行恢復。
以發行版 v0.2.0 在 macOS arm64 及 amd64 的 Debian 12、Fedora 43、Ubuntu 20.04 各試兩次：移走 socket 後立刻以 `SIGKILL` 結束執行搬移的程序，既有桌面仍能執行鍵入的指令，原路徑仍不存在。由測試程序移回 socket 後才又能從原路徑列出及結束該工作階段。伺服器只在進入 accept 迴圈前 bind 一次。
Linux 6.1 的 [`unix_find_bsd` 與 `unix_stream_connect`](https://github.com/torvalds/linux/blob/v6.1/net/unix/af_unix.c) 先按路徑取得監聽 socket 的參照，再鎖定 socket 並排入佇列；成功路徑不會再次查詢檔名。兩步之間若執行緒被排程出去，重新命名後即使佇列暫時為空，該連線仍能成功。
