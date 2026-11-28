# Darwin 複製原生 ACL，不以 POSIX 權限或 xattr 代替

Date: 2026-11-29
Source: agent

`copy-root-metadata.adr.md` 同樣適用於 macOS。Darwin 的 ACL 有順序、允許／拒絕與繼承旗標，且獨立於 xattr；整份 ACL 以檔案描述元複製，符號連結也只處理連結本身。其他 xattr 盡力保留。
暫存目錄建立時即禁止繼承 ACL：Darwin 的 `0700` 不能遮蔽繼承的允許規則。
磁碟區忽略擁有權、不能讀寫 ACL，或有 ACL 而不能保留群組時，拒絕複製，不猜測等價權限。
