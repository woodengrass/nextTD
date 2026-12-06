# v1.0 插件桌面：設計審閱用暫時交接

**草案，尚待使用者審閱；審閱前不寫程式。** 本文件是暫時的。使用者審閱設計並決定待決問題後，請依 `adr` skill 把符合兩問判準的長期決定寫在適用範圍的 ADR 或 [GOALS.md](../GOALS.md)，不要重複既有紀錄。將核准的實作與驗收工作拆成 issues，再於**同一次變更刪除本文件及 [AGENTS.md](../AGENTS.md) 的暫時指引行**。之後才開功能分支做 v0.3。

## 接手時先分清楚

交接時正式版是 v0.2.1；方向在 `docs/v1-plugin-desktop-goal`（當時 PR #24 尚未合併），本文件在其上的 `docs/v1-architecture`。若換機，先取得含本文件的 commit（僅在本機的分支可用 Git bundle 移交）。建置與執行見 [README](../README.md) 與 AGENTS.md。

使用者定的是 GOALS.md 的目標與支援範圍。**「全部由插件組成」也包括 sidebar、header 等桌面外框**；驗收重點是外部插件是否能讓現有桌面多一種能力，例如新工具一經註冊，Files 就能用它開檔。不要把「像桌面」解讀為要優先做[視窗移動與疊放](../v1-integration-over-window-stacking.adr.md)。也不要把隨附插件等同[首次安裝就全部啟用](../native-manager/src/do-not-enable-all-builtins-on-first-install.adr.md)。下列設計是 agent 提案；使用者認可里程碑的方向，不代表已選定 IPC、資源預算或相容期限。

## v0.2.1：哪些路徑要接起來

- [catalog.rs](../native-manager/src/catalog.rs) 嚴格解析 `manifest_version = 1`、`api_version = 1`；[manager](../native-manager/src/lib.rs) 合併六份內嵌 manifest 與 `<state>/plugins/*/plugin.toml`。隨附 host 只實作 `tdnext.terminal-view.v1`，解析器可接受其他介面名稱。`requires_plugins` 指定插件 ID；`files.browse` 等標籤沒有可呼叫的方法。
- [desktop.rs](../native-manager/src/desktop.rs) 產生 `desktop.json`，依[既有決策](../defer-custom-desktop-host-launch.adr.md)啟動隨附 host；[run.rs](../native-manager/src/run.rs) 在窗格驗證 view 後 `exec` 其程式，保留 Shell 的使用者環境與 Monitor 的獨立 XDG 設定。沒有原生 SDK、第三方開發指南、URL／套件匯入、相容承諾或跨介面 adapter；帶[舊 Python API](../src/tdnext/api.py) 入口的 manifest 會被拒絕。
- [render.rs](../native-desktop/src/render.rs) 產生每個 view 一個 tab 的 layout、快捷鍵與外框項目；[main.rs](../native-desktop/src/main.rs) 探測 `--tdnext-chrome-version`，把 `chrome.json` 經 `TDNEXT_CHROME_FILE` 交給核心。這是啟動快照。[外框 patch](../patches/zellij-0.45.1-native-chrome.patch) 在 server 計算內容區、合成外框、判斷點擊。[Settings](../native-panes/settings/src/back.rs) 已能呼叫 `tdnext-core action return-to-origin`；缺少的是通用的插件服務通道。

## 待審設計：從開檔走一次

1. **啟動與連線。** 建議沿用獨立 Rust 行程：終端 view 保留 PTY，無窗格服務／外框由 server 啟動，不用 PTY。Rust 沒有穩定的原生 ABI；用行程通訊可讓作者獨立編譯與替換插件，崩潰也不必關閉桌面。manager 將啟用清單與能力宣告傳給 server，由 `tdnext-core` 在每個 session 內中繼，不增設常駐 daemon。插件仍以使用者權限執行。
2. **握手。** server 在私有短目錄開 Unix stream socket，啟動時只向參與 IPC 的實例提供位址與一次性憑證。終端 stdin/stdout 不承載協定。建議四位元組大端序長度加 UTF-8 JSON，單包至多 1 MiB；`hello`／`welcome` 選共同 major 下最高共同 minor，不相容就明確拒絕。線上協定與 manifest、SDK 分開編版。v2 manifest 宣告 `provides`、`requires`、`optional` 與可發布／訂閱的事件；舊 manifest 仍經原 parser，只走 PTY，不改既有設定。
3. **提供與尋找能力。** 借用 [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness) 的 [Cordis](https://deepseek-harness.github.io/deepseek-harness/en/reference/cordis-primer) 做法：依穩定鍵尋找服務，像 `inject` 一樣等必要服務可用再啟動；初始化完成以 `ready` 公布註冊。缺少必要服務、循環或多個提供者衝突時列出涉及的鍵，不阻擋無關插件。Shell 向 `tdnext.open-with.v1` 註冊可開目錄的 handler；Files 查詢 handler，使用者選定後，以含路徑的 `call` 取得對應 `request_id` 的結果。Shell 用 `cwd` 和 argv 啟動互動工作階段，不向既有終端拼接命令。
4. **事件與卸載。** Cordis 把 `emit`、`parallel`、`serial`、`bail`、`waterfall` 的等待、順序與停止條件視為公開契約。建議初期只用型別化 `emit`（同一來源依序送出、不等回覆）；需結果時呼叫服務。不引入 Node.js、共享物件或跨行程 `next()`。每項服務、handler、訂閱、快捷鍵與外框區域由實例持有；卸載或斷線時撤銷並通知消費者，未完成的呼叫回 `provider_gone`。設期限與有界佇列，逾時不自動重試有副作用的操作，screen 執行緒不等回覆。
5. **作者入口。** Rust SDK 封裝 `connect`、`provide`、`call`、`subscribe`、`ready` 與可撤銷的 `Registration`；服務文件定義型別、錯誤與分派語意，不要求作者依賴 Zellij crate。v0.3 先以可建置範例示範兩插件互通；v0.6 的 `tdnext plugin add <path|url>` 才處理本機目錄／平台發行包及 HTTPS 下載。先暫存並驗證格式、平台、路徑、摘要與 ID，再安裝；失敗保留原包與設定。

## 外框如何離開核心

v0.3 先保留舊外框，擴充 session 描述、PTY 啟動與核心功能探測；不要將 `--tdnext-chrome-version` 當成插件握手。v0.4 從 `desktop_chrome.rs` 抽出固定外觀與 `hit_test` 分支：核心按 client 配給區域，插件回傳文字格、樣式、動作代號及所需寬高。核心負責裁切、合成、快取與依畫面修訂號轉送輸入；插件決定圖示、收合與按鍵動作。區域釋出時重算內容 viewport。保留[既有導覽](../patches/zellij-0.45.1-core-navigation.patch)的原 client／原窗格焦點與[隱藏 PTY 的重繪抑制](../patches/zellij-0.45.1-hidden-pty-output.patch)。日後 launcher 列舉註冊動作，taskbar 訂閱 view 與焦點，不再新增專用核心繪圖分支。

## 里程碑提案與驗收

| 版本 | 要看見的結果 |
| --- | --- |
| v0.3 | 依指南用 SDK 建立外部插件，從發行包完成服務呼叫；終止提供者後註冊消失。版本不合可診斷，舊 view 與空桌面仍能開。 |
| v0.4 | sidebar、header 改為插件；收合、縮放、開 Settings 再返回原窗格，通過[凍結畫面驗收](../frozen-release-verification.adr.md)。停用外框仍可操作內容。 |
| v0.5 | 在 Files 選目錄後用 Shell 開啟並核對 `pwd`；替換 handler 不改 Files。另一插件能讀回剪貼簿內容、收到通知、採用相同主題。 |
| v0.6 | 從路徑與 URL 裝包，從 launcher 啟動、以 taskbar 切換；兩個支援平台都驗證壞包不會破壞既有安裝。 |
| v0.7–0.9 | 外部作者只靠指南完成整合，依實際卡點修正協定與文件，再讓同一作品在候選版跨平台重跑。 |
| v1.0 | 凍結協定、服務鍵、事件與錯誤語意，公布相容期限及遷移方式，用先前 SDK 編譯的成品驗證升級。 |

比較成本時，使用者的 Mac 基線是 v0.2.1、六個插件閒置：自有行程 RSS 合計約 33 MB，含 btop、zsh 約 50 MB，CPU 接近零，每個 release 約 20 MB 磁碟。建議同機、同尺寸、同啟用項目量一分鐘閒置值，新增功能的成本另列；自有 RSS／安裝大小初估目標約 40／24 MB，不是已核准門檻。

## 請使用者決定

1. v0.3 是否採上述行程、核心中繼、Unix socket 與 SDK 設計，先只做服務呼叫及單向通知？
2. 是否承諾 1.x 期間舊插件成品免重編，並持續支援純終端 manifest？
3. 同鍵有多個服務提供者，是否由使用者選預設，而開檔 handler 可並列？
4. taskbar、launcher 預設顯示或先選用？若要改凍結畫面，需先定案。
5. URL 安裝要求獨立取得的預期摘要，或要求發布者簽章？
6. 是否接受初擬輕量預算？要另排 wasmtime 移除調查嗎？外框由原生 server 繪製，[內建 Zellij 插件已決議移除](../remove-zellij-built-in-plugins.adr.md)；尚未驗證整個核心可不連結 WASM runtime 或能省多少。
7. 是否另案追查 macOS 偶發的 [`test_core_quits_with_ctrl_q_as_soon_as_kitty_mode_is_enabled`](../tests/test_native_core_navigation.py)？交接觀察是未印出 `Bye from tdnext!`、重跑通過，原因未確認。
