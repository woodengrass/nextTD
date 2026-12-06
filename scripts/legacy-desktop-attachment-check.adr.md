# 舊版斷線桌面：移走 socket 後確認無連線再清理

Date: 2026-12-06
Source: agent

## Need
安裝或更新時清理該安裝留下的斷線舊版桌面；仍有連線（包括唯讀觀看者）的不清。使用者決定要清理，並表示移走的 socket 路徑遺失「不會怎麼樣，清理就對了」。

## Tried
- v0.2.0（macOS）：`list-sessions` 只列工作階段；`action list-clients` 不含唯讀觀看者；`kill-session` 不再判斷連線。
- `SIGSTOP` 後再檢查（Linux）：客戶端 `connect()` 仍成功並在佇列等待；暫停者被強制結束時伺服器停在 `T`。
- 移走 socket 後立刻 `SIGKILL` 執行搬移的程序（macOS arm64、Debian 12、Fedora 43、Ubuntu 20.04 各兩次）：桌面仍可操作，原路徑不再出現；伺服器只在 accept 迴圈前 bind 一次。
- Linux 6.1 `unix_stream_connect` 先依路徑取得監聽 socket 再排入佇列（未實測）：移走路徑後仍可能有同時進行中的連線成功。

## Decision
不用 `SIGSTOP`。先移走 socket，再確認身分與已接受的連線，有連線或收到 `SIGINT`／`SIGTERM` 就放回。被 `SIGKILL` 時路徑可能遺失，同一瞬間連入的客戶端可能被斷開；依使用者「清理就對了」的決定接受。

## Revisit when
需清理的伺服器能自行在拒絕新連線後判斷有無客戶端並結束。
