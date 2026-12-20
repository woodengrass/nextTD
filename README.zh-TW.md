# Terminal Desktop Next

[English](README.md)

Terminal Desktop Next（`tdnext`）是以外掛為基礎的終端機桌面，內附修改版 Zellij 0.45.1 核心。
支援 Linux x86-64 和搭載 Apple Silicon（arm64）的 Mac。

## 安裝與更新

在終端機執行下列指令，即可為目前的使用者帳號安裝最新版本。不需要 root 權限或 Python。

```sh
curl -fsSLO https://github.com/woodengrass/nextTD/releases/latest/download/install.sh && bash install.sh
```

安裝程式會將執行檔放在 `~/.local/opt/tdnext`，並在 `~/.local/bin` 建立 `tdnext` 的符號連結。
如有需要，請將 `~/.local/bin` 加入 `PATH`。

執行 `tdnext version` 可查看目前版本。若使用上述指令安裝，執行 `tdnext update` 即可更新至最新版，
並保留安裝路徑和設定。正式發行版會在啟動桌面時於背景檢查更新，並將結果快取 24 小時。
如果快取顯示有新版，回到命令列時會看到通知。設定 `TDNEXT_NO_UPDATE_CHECK=1` 即可停用自動檢查與通知。

## 使用桌面

```sh
tdnext list
tdnext add desktop files settings
tdnext desktop
```

`add` 會安裝或更新並啟用，來源可以是發行包中的 ID、本機目錄、`.tar.gz` 或 HTTPS 網址。
`tdnext disable <id>` 和 `tdnext enable <id>` 只改變啟用狀態，`tdnext remove <id>`
會刪除已安裝的檔案，隨包提供的插件也一樣。Settings 提供相同的四個操作。
`tdnext update` 會同步從發行包加入的插件，保留啟用狀態。

請明確加入並啟用所需的插件、服務提供者及相容的桌面 host。停用或移除依賴時，
`tdnext list` 與 Settings 會列出缺少的項目；依賴者仍保持啟用，恢復依賴後下次啟動即會載入。

`tdnext desktop` 會從目前目錄啟動桌面，並開啟已啟用的檢視。若要從其他目錄啟動，請指定目錄，
例如 `tdnext desktop /path/to/directory`。請在既有的 Zellij 工作階段之外執行。

- `Alt+1` 到 `Alt+9`：選取側邊欄中的檢視。`F7`：收合或展開側邊欄。
- `Alt+o`：開啟 Settings（須先啟用）。選擇 **Back** 或按 `Esc` 即可返回。啟用或停用外掛後，請重新啟動桌面。
- 在 Files 中，以方向鍵和 `Enter` 瀏覽，按 `?` 查看檔案操作。刪除的檔案無法復原。
- `Ctrl+q`：結束桌面工作階段。

使用快捷鍵時，請切換到英文輸入法。在 macOS 上，請將終端機的 Option 鍵設為 Alt：
Ghostty 設定 `macos-option-as-alt = true`；Terminal.app 在 **描述檔 → 鍵盤** 中啟用 **將 Option 鍵當作 Meta 鍵**；
iTerm2 在 **Profiles → Keys** 中將 **Left Option key** 設為 **Esc+**。

選用的 Monitor 檢視需要 `btop`。如果在 Settings 選用 Codicons，請在終端機選用相容的 Nerd Font；
文字圖示不需要特殊字型。

若要在 Files 使用自行安裝的 [OpenCode CLI](https://opencode.ai)，請確認 `opencode`
在 `PATH` 中，執行 `tdnext add opencode`，然後重新啟動桌面。在目錄上按 `o`
即可在該目錄啟動 OpenCode；在檔案上按 `o` 可選擇解說，或輸入一行指示編輯檔案。
每個動作都會開啟新的互動窗格。執行 `tdnext disable opencode` 即可停用。

## 設定與移除

設定預設儲存在 `~/.local/share/tdnext`。若 `XDG_DATA_HOME` 設為絕對路徑，則儲存在
`$XDG_DATA_HOME/tdnext`。若要使用其他目錄，請設定 `TDNEXT_STATE_DIR`。

若使用預設路徑安裝，刪除 `~/.local/bin/tdnext` 及 `~/.local/opt/tdnext` 即可移除程式。
設定仍會保留在原本的設定目錄。

開發與發行包驗收方式請見 [AGENTS.md](AGENTS.md)。
想開發自己的插件，請見[插件作者指南](docs/plugin-guide.md)。

## 授權

Terminal Desktop Next 採用 [MIT 授權條款](LICENSE)。內附的核心保留
[Zellij 授權條款](patches/LICENSE.zellij-0.45.1)。
Microsoft Codicons 採用 [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) 授權，並透過
[Nerd Fonts 的字元對應表](https://github.com/ryanoasis/nerd-fonts/tree/v3.5.1)使用。
