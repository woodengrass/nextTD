# Darwin 複製原生 ACL，不以 POSIX 權限或 xattr 代替

Date: 2026-11-29
Source: agent

`copy-root-metadata.adr.md` 同樣適用於 macOS。Darwin 的 ACL 有順序、允許／拒絕與繼承旗標，且獨立於 xattr；整份 ACL 以檔案描述元複製，符號連結也只處理連結本身。其他 xattr 盡力保留。
暫存目錄建立時即禁止繼承 ACL：Darwin 的 `0700` 不能遮蔽繼承的允許規則。
磁碟區忽略擁有權、不能讀寫 ACL，或有 ACL 而不能保留群組時，拒絕複製，不猜測等價權限。

## Darwin 無法開啟描述元的刪除

`O_EVTONLY` 對 Unix socket 回傳 `EOPNOTSUPP`，對沒有讀權限的普通檔案可能回傳 `EACCES`。只在這兩種刪除情況改保留父目錄描述元；複製的支援範圍不變。
用不追蹤符號連結的查詢比對掛載與身分。把原名稱原子移到同目錄隨機名稱，對該名稱以同一父目錄描述元執行 `fstatat(AT_SYMLINK_NOFOLLOW)` 與緊接的 `unlinkat`。身分不符就嘗試無覆寫地復原名稱。
與 Linux 一樣，最後的身分檢查和刪除之間不是原子的；能在這段時間替換隨機名稱的程序仍可競爭。Linux 的 `O_PATH` 在確認期間保留 inode，Darwin 這條路徑只保留父目錄；若檔案系統重用 inode 且回報的出生時間和其他檢查欄位也相同，快照不能區分兩者。
