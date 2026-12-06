# tdnext v1.0：讓插件共同組成桌面

**草案，尚待使用者審閱；審閱前不寫程式**

## 目標與判準

使用者已定的方向見 [GOALS.md](../GOALS.md) 與[整合優先的決策](../v1-integration-over-window-stacking.adr.md)。判準是：第三方作者能否只安裝自己的插件，就讓既有插件多出一項有用的能力？例如在 Files 選一個目錄，選「用 Shell 開啟」，由 Shell 在該目錄建立互動工作階段；換一個開啟工具，Files 不必改版，也不需要知道對方的執行檔。光把兩個程式排在相鄰窗格裡辦不到這一點。視窗搬移、疊放不是目前的優先項目。

使用者要求桌面功能皆由插件組成，只保證第三方 **Rust** 插件；其他語言不保證能溝通。核心保留 PTY、工作階段、輸入、合成畫面和傳遞訊息的機制。側欄有哪些動作、誰能開檔、使用哪組配色，則應可更換。除 Desktop host 之外，不能把任何插件設為啟動桌面的必要條件。

## 接手基線：v0.2.1 已有什麼

| 入口 | 現行行為與界線 |
| --- | --- |
| [catalog.rs](../native-manager/src/catalog.rs)、[lib.rs](../native-manager/src/lib.rs) | 內嵌六份 manifest（Desktop、Files、Shell、Settings、Monitor、Icons），再探索 `<state>/plugins/*/plugin.toml`。嚴格拒收未知欄位，`manifest_version = 1`、`api_version = 1`；`capabilities` 恰有一個結構角色，只有 view 可以宣告 `command`。`requires_plugins` 依插件 ID 解相依，並非執行期服務注入。隨附 host 只實作 `tdnext.terminal-view.v1`；解析器容許其他合法介面名稱，manager 比對 host/view 的宣告。|
| [desktop.rs](../native-manager/src/desktop.rs)、[run.rs](../native-manager/src/run.rs) | manager 根據已啟用清單產生 `desktop.json`。即使啟用自訂 host，仍啟動隨包的 `tdnext-desktop`（[既有決策](../defer-custom-desktop-host-launch.adr.md)）。內容窗格透過 `tdnext run <id>` 驗證啟用狀態，再 `exec` 真正程式；Shell 恢復使用者環境，Monitor 有獨立 XDG 設定。 |
| [render.rs](../native-desktop/src/render.rs)、[main.rs](../native-desktop/src/main.rs) | 啟動器探測 `--tdnext-chrome-version` 是否回 `1`，寫出 `layout.kdl`（每個 view 一個 tab，空桌面用內部空窗格）、`config.kdl`（含 Alt 數字、Alt+o 綁定）、`chrome.json`（名稱、圖示、快捷鍵、位置、tab 名稱），以 `TDNEXT_CHROME_FILE` 將檔案交給核心。這是啟動快照。 |
| [native-chrome patch](../patches/zellij-0.45.1-native-chrome.patch)、[navigation patch](../patches/zellij-0.45.1-core-navigation.patch) | server 的 `desktop_chrome.rs` 讀取快照、決定內容區、繪圖及點擊命中；`screen.rs` 按 client 快取外框並處理切換、收合和開啟後返回。外框不是 WASM pane。已有特定控制路徑：[Settings 的返回動作](../native-panes/settings/src/back.rs) 呼叫 `tdnext-core action return-to-origin`；缺的是通用插件↔桌面／插件服務 IPC。 |

目前沒有原生插件 SDK、第三方開發指南、協定穩定承諾、跨介面 adapter 或從 URL／套件匯入的流程；對已發現的 ID 做安裝、啟用是另一回事。[舊 Python API](../src/tdnext/api.py) 不是 Rust runtime 的插件介面；帶 `entrypoint` 或 `dependency_hook` 的 manifest 會得到診斷，不會載入。

## 借用 Cordis 的契約，不引入它的執行環境

[DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness) 的可替換單位是服務實作。[Cordis primer](https://deepseek-harness.github.io/deepseek-harness/en/reference/cordis-primer) 有三個直接可用的觀念：

- 消費者依穩定的 service key 尋找能力；`inject` 表達必需服務，服務可用才啟動，作者不必協調載入順序。
- 事件有型別，也有分派語意：`emit` 通知、`parallel` 並行等待、`serial` 依序等待、`bail` 遇到結果即停、`waterfall` 讓中介處理器包住下一層。改變順序、等待或停止條件，就是改變公開契約。
- 註冊是可撤銷的作用：卸載時服務、訂閱和 UI 貢獻必須一起消失。真正應固定的是規則、名稱和資料形狀，不是某一個預設實作。

以下為 **agent 提案**。不搬用 Node.js、TypeScript 物件共享、Cordis 載入器或 Harness 的 agent/LLM 工具鏈。跨行程無法直接呼叫 `next()` 或修改共用物件；第一版也沒有必要移植全部五種事件模式。

## 行程、協定與生命週期

**一個桌面工作階段，一個中繼點。** 在 `tdnext-core` 的 server 內接收連線和管理註冊，不另開常駐 daemon。view 保留 PTY；純服務或外框插件由 server 啟動，不分配 PTY。每個啟動的插件實例是獨立原生行程，可同時提供多項服務。第三方與隨附插件走同一條路。Rust 沒有穩定的原生 Rust ABI；動態載入 `dylib` 會把編譯器、配置器與核心版本綁在一起，且一次崩潰就會帶走桌面。行程邊界方便替換與回收，但不是沙箱：插件仍是以使用者身分執行的可信任程式。

**控制通道與終端資料分開。** 建議另設每個 session 的 Unix domain stream socket，在使用者專屬 `0700` 短目錄中建立；不共用 Zellij CLI socket，也不在插件 stdin/stdout 插入控制字串。server 依 manager 提供的啟用清單，只把位址與一次性實例憑證交給該次啟動的插件，握手後將連線綁定 session、插件 ID 與實例；舊 view、一般 shell 不必收到。配合[工作階段 patch](../patches/zellij-0.45.1-desktop-session.patch) 的 server 存續時間，在結束時回收；注意 [macOS socket 路徑限制](../zellij-ipc-needs-short-macos-tmpdir.adr.md)。

| 契約 | 建議的第一版 |
| --- | --- |
| 封包 | 四位元組大端序長度，接 UTF-8 JSON；建議單包上限 1 MiB，讀滿一包才解析，過長或截斷只關閉該連線。PTY 位元組不經此通道。 |
| 握手 | `hello` 提供實例憑證與支援的 `protocol_major`、minor 範圍；`welcome` 選共同 major 下最高共同 minor，沒有交集就回 `incompatible_version`。manifest 格式版本、SDK crate 版本、線上協定版本分開。 |
| 宣告 | 先按 `manifest_version` 選嚴格的 parser。建議 v2 manifest 加入 `provides`、`requires`、`optional` 和可發布／訂閱的事件；保留 view 角色，新增可執行的無窗格角色。服務鍵帶契約主版號，例如 `tdnext.open-with.v1`。握手後只接受已宣告的註冊與呼叫；這是契約檢查，不是 OS 權限管理。 |
| 訊息 | `call`／`reply`／`error` 以連線內唯一 `request_id` 配對；中繼點映射兩端 ID。`event` 附名稱、版本及型別化 payload。服務規格逐項記載參數、結果、錯誤與事件模式；支援 minor 範圍內只能新增可忽略的選項。無法提供的能力明確回 `unavailable`。 |
| 壓力與失敗 | 每次呼叫有期限；逾時停止等待，遲到回覆丟棄，不自動重做有副作用的操作。佇列有界；滿載時拒收新呼叫並回 `busy`。畫面狀態可合併成最新快照，不能默默丟掉操作請求。screen 執行緒不等待插件回覆。 |

**從啟用到撤銷。** manager 負責持久的安裝／啟用狀態，server 負責本次 session 的實例。先比對已啟用 manifest 的服務圖：缺少必要服務或形成必要相依循環時，列出鍵與涉及的插件，其他無關插件照常運作。候選提供者就緒後才啟動依賴者；`optional` 不阻塞。每個鍵預設一個提供者，多個候選時依使用者選擇，未選就報衝突，不依程序啟動快慢決勝。允許多個開檔工具的方法是向單一 `open-with` 服務登記 handler，而非爭用同一服務鍵。

插件完成初始化後以 `ready` 一次公布該實例的服務與訂閱。第一版事件採 `emit`：依單一來源的發送順序送給各訂閱者，不等待處理，不收返回值；需要結果時呼叫服務。每個服務、handler、事件訂閱、快捷鍵、外框區域均有 owner 與註冊代號，可主動撤銷。停用、初始化失敗、EOF 或崩潰時，中繼點移除該實例的全部註冊，通知仍存活的服務清除其 handler，未完成呼叫回 `provider_gone`。先停止依賴者再拆除提供者；意外消失則將必要依賴者退回等待，選用依賴者繼續。重新啟動用新實例代號，不承接舊回覆。這些撤銷只涵蓋註冊，不會倒轉已寫入的檔案或已開啟的 shell。

## 哪些改在核心，哪些移給插件

1. **v0.3 先接通訊息。** 擴充 manager 交給 launcher 的 session 描述，使 server 知道實例、程式與宣告；沿用 `layout.kdl` 啟動終端 view，在 PTY spawn 處傳入該實例的連線資訊。server 另啟無窗格服務。啟動器與核心的功能探測應能辨認新契約，舊 `--tdnext-chrome-version` 不是插件版本協商。此時沿用現有外框。
2. **v0.4 拆出 sidebar、header。** 讓 server 提供按 client 的區域（slot）、尺寸、焦點、view 清單與導覽動作。外框插件在被分配的矩形內回傳「座標、文字、樣式、動作代號」及所需寬高；核心裁切文字格、保留內容 viewport、合成並快取各 client 上一幀，只將該區域的輸入送給 owner。點擊與畫面使用同一修訂號，避免視窗縮放後點錯項目。收合、選單順序、圖示與標籤由插件決定，不為每個 tab 複製外框 pane。
3. **保留核心的幾何與導覽。** 以 slot 配額取代 `content_viewport` 的側欄常數，以插件回傳的內容取代 `ChromeRenderCache` 內的固定外觀與 `hit_test` 分支。全域按鍵由 owner 註冊動作，取代 `render::settings` 按 view 列表寫死的動作對映。核心仍負責 tiled/floating pane 的裁切、滑鼠座標與焦點還原：header 開 Settings 後須能回到原 client 的原 pane。保留[隱藏 PTY 的重繪抑制](../patches/zellij-0.45.1-hidden-pty-output.patch)。外框退出就釋出區域並重算內容大小，不能吃掉內容窗格的按鍵；沒有 view 仍可進空桌面。
4. **後續服務與外框走同一協定。** Files 把選取項目的路徑與類型交給 `open-with`，由使用者選 handler。Shell 插件提供「在目錄啟動」動作，委託核心用 `cwd` 與 argv 開互動 PTY，不向現有 shell 鍵入拼接的命令。系統剪貼簿讀寫、通知投遞與主題查詢各有服務；主題變更是 `emit` 事件，晚加入者先取快照。launcher 列舉已註冊動作，taskbar 訂閱執行中 view 與焦點；兩者沒有私有的安裝清單，也不需要新增專用核心繪圖分支。

## 作者入口、安裝與相容

建議 `tdnext-sdk` 提供 `Context::connect`、型別化的 `provide`／`call`／`subscribe`、初始化完成的 `ready` 與可釋放的 `Registration`。SDK 處理 framing、協商、錯誤與結束通知；公開服務各自定義 Rust 請求／回覆型別及對應 wire 格式。作者不用依賴 Zellij crate。v0.3 指南從空白 Rust 專案走一遍：寫 manifest、提供一項服務、由另一插件呼叫、安裝到本機探索目錄、啟用、看見結果、停用後觀察能力消失。附可直接建置的最小範例與相容版本表。

既有 `plugin.toml` 不用改：v1 parser、`requires_plugins`、`requires_executables`、ID 與 `<state>/plugins.json` 狀態沿用；沒有 IPC 宣告就只提供原本的 PTY。`files.browse` 等舊標籤不能自動當成可呼叫的服務。舊版 runtime 會拒絕新格式，發行時要標示最低 host 版本；不默默降級、不把 Python API 接回來。若日後需要不同 host 的 adapter，應由顯式插件提供並驗證兩端介面，不當作已存在的功能。

v0.6 的 `tdnext plugin add <path|url>` 建議接受本機插件目錄或符合平台的發行包（遠端用 HTTPS）。包內含 manifest、可執行檔及平台資訊。先在暫存目錄驗證格式、平台、摘要、檔案路徑與 ID 衝突，再移入探索目錄並更新安裝狀態；失敗保留舊包與設定，不因下載成功就啟動。啟用沿用 manager 的相依檢查；代裝外部工具仍須先取得使用者確認。首版不預設需要中央市集、其他語言 SDK 或系統級安裝。

## 輕量預算與里程碑

使用者在 Mac 的 v0.2.1、六個插件閒置時量得：tdnext 自有行程 RSS 合計約 **33 MB**，含 btop、zsh 約 **50 MB**；閒置 CPU 接近 0，每個已安裝 release 約 **20 MB**。這是交接提供的一台機器的觀察值，未在此重測。建議初期預算：相同負載下，自有 RSS 與安裝大小分別以基線的 120%（約 40 MB、24 MB）為目標，閒置不定時輪詢。每個里程碑以同機、同一組啟用項目與終端尺寸，比較穩定閒置一分鐘的 CPU、各行程 RSS 與安裝大小；新功能額外開啟的成本分列。Linux 先量當地基準，不套用 Mac 的數值。數字待審，不是既有 CI 門檻。

下列順序是使用者認可的方向；介面名稱、實作拆分與驗收案例是提案。正式交付仍以[凍結畫面與同包驗收決策](../frozen-release-verification.adr.md)為準。

| 版本 | 交付與可觀察的完成條件 |
| --- | --- |
| v0.3 | 中繼點、第一版開發協定、Rust SDK、範例與指南。從發行包啟動，一個外部 Rust 插件呼叫另一插件並取得結果；拔掉提供者後不殘留註冊，版本不合有診斷，舊 view 與空桌面仍能開。 |
| v0.4 | sidebar、header 改走 slot；從發行包點選、收合、縮放、開 Settings 並返回原窗格。行為、字元與樣式通過既有 golden（含 ANSI16），不重錄基準；單獨停用外框仍能操作內容。 |
| v0.5 | open-with、clipboard、notifications、theme。從 Files 在選定目錄開 Shell，核對 `pwd`；由另一插件讀回複製文字、收到通知、套用同一主題。替換 handler 不改 Files。 |
| v0.6 | launcher、taskbar 與路徑／URL 安裝。於兩個支援平台各裝外部包，從 launcher 啟動，taskbar 切換與移除；壞包或不合平台不破壞原有安裝。新外觀若影響 golden，先由使用者決定。 |
| v0.7–0.9 | v0.7 找未參與核心開發的人只憑指南加入服務；v0.8 依試用中真正卡住的步驟修協定／文件；v0.9 用候選協定重跑外部作品，跨兩平台，記錄升級與相容結果。 |
| v1.0 | 凍結 wire 格式、服務鍵、事件語意、錯誤與生命週期；發布相容承諾、版本表與遷移規則。保留舊 SDK 編出的插件成品，在新版 host 上不重編即可完成同一整合流程。 |

## 使用者待決問題

1. 是否採用上述行程／核心分工、Unix socket 與 Rust SDK 作為 v0.3 的起點？建議先做一種通知模式與服務呼叫，再由案例決定是否增加其他模式。
2. v1.0 是否承諾整個 1.x 都能執行舊 1.x 插件成品，並持續支援現有純終端 manifest？建議都保留；跨 major 與自訂 host 啟動另議。
3. 多個提供者可用時，是否由使用者選預設？建議單一服務明選提供者，開檔工具則可並列，讓使用者按檔案類型選用。
4. taskbar 與 launcher 應預設顯示，還是先選用以保留原畫面？建議先選用，待核定新畫面再改預設。
5. URL 安裝的最低信任要求是指定摘要，還是必須驗證發布者簽章？建議首版使用獨立取得的預期摘要，不把套件自附摘要當作來源證明。
6. 是否接受上述輕量預算？是否另排 wasmtime 移除可行性調查？[已決定移除全部 12 個 Zellij 內建插件](../remove-zellij-built-in-plugins.adr.md)，也能從 patch 確認現行外框由 Rust server 繪製；尚未驗證整個核心可不連結 WASM runtime 或能省多少，不列入 v0.3 必要工作。
7. 是否另案追查 macOS 偶發的 [`test_core_quits_with_ctrl_q_as_soon_as_kitty_mode_is_enabled`](../tests/test_native_core_navigation.py)？交接紀錄是未印出 `Bye from tdnext!`、重跑通過；原因未確認，不據此改快捷鍵或放寬測試。

## 新工作階段／新機器交接

交接時正式版為 **v0.2.1**。目標分支 `docs/v1-plugin-desktop-goal`（PR #24，撰寫時尚未合併）；本草案位於以該分支為基礎的 `docs/v1-architecture`。若在另一台電腦，先確認取得的是含本文件的 commit；只取正式標籤或尚未合併的 `main` 不會有草案。本機分支不會自動出現在遠端，可由交接者提供 Git bundle 或經同意後分享分支。

接手順序：先讀 [AGENTS.md](../AGENTS.md)、[GOALS.md](../GOALS.md) 與適用 ADR；環境、建置與執行依 [README.md](../README.md) 和 AGENTS.md 的平台指令。**先請使用者審閱本草案並記錄取捨 → 將同意的里程碑拆成 issues 與各自的功能分支 → 才開始 v0.3。** 不把本文建議的封包、數值、安裝信任方式或兩個選做調查當成使用者已核准的要求。
