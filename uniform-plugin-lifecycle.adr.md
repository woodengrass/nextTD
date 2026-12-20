# 所有插件共用同一個生命週期

Date: 2026-12-20
Source: user

隨發行包提供的插件和其他插件地位相同，不按 ID 特判。CLI 只保留 add、remove、enable、disable 四個生命週期操作；Settings 使用 Add、Remove、Enable、Disable。
add 安裝或更新並啟用；remove 停用、解除安裝並刪除已安裝的插件檔案，保留使用者設定與來源。enable、disable 只改啟用狀態；尚未加入時提示先用 tdnext add。
