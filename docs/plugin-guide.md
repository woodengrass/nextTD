# Terminal Desktop Next 插件作者指南

這份指南用一個 Rust 服務插件，在 Files 選取目錄後的 `o` 選單加入「Show directory」。插件以你的帳號權限執行。請用與桌面版本相符的 SDK revision；目前 SDK、manifest、IPC 和插件成品的跨版本相容性都還沒定案。

## 1. 建立獨立專案

準備可執行的 `tdnext`（須有 `add`，以及隨桌面提供的 patched Zellij）與 Rust 1.95。在任意工作目錄建立一個專案，不必 clone 桌面程式碼：

```sh
cargo new show-directory
cd show-directory
```

在 `Cargo.toml` 的 `[dependencies]` 加上：

```toml
tdnext-sdk = { git = "https://github.com/woodengrass/nextTD" }
```

Cargo 會從 Git repo 找到 `native-sdk/` 裡的 `tdnext-sdk` 套件。可以再加 `rev = "<桌面對應的 commit>"` 固定版本；SDK 沒有發布到 crates.io。

將 `src/main.rs` 換成：

```rust
use std::{io, path::Path};
use tdnext_sdk::open_with::{new_pane, serve};

fn main() -> io::Result<()> {
    serve("Show directory", |directory| {
        new_pane(
            directory,
            Path::new("/bin/sh"),
            &["-c", "pwd; printf '\\nPress Enter to close.\\n'; read -r reply"],
        )
    })
}
```

`serve` 會註冊一個目錄 handler，再宣告就緒並等待呼叫。`new_pane` 在選取的目錄開啟浮動窗格；窗格中的 shell 結束後會關閉。

## 2. 加入 manifest 並安裝

```sh
mkdir -p package
```

建立 `package/plugin.toml`：

```toml
id = "show-directory"
name = "Show directory"
description = "Show the directory selected in Files"
version = "0.1.0"
manifest_version = 2
api_version = 1
capabilities = ["desktop.service"]

[ipc]
companion = ["./show-directory"]
provides = ["tdnext.open-with.v1"]
```

```sh
cargo build --release
cp target/release/show-directory package/
tdnext add package
tdnext list
tdnext add desktop files settings
tdnext desktop .
```

`list` 應顯示 `show-directory` 為 `enabled`。從既有 Zellij 工作階段以外啟動桌面。用方向鍵選取 `package` 目錄並按 `o`，應能選到 **Show directory**；按 Enter 會在浮動窗格顯示剛選取的路徑。若桌面已在執行，先用 `Ctrl+q` 結束，再重新開啟，讓桌面重讀插件清單。Shell 也啟用時，兩個目錄 handler 會並列。

同一 ID 同時出現在兩個插件目錄會報錯。`tdnext add` 可一次指定多個來源，例如 `tdnext add desktop files`，也可用新的版本網址替換同 ID 的插件；變更來源會提示並重新啟用。`tdnext update` 只自動更新從發行目錄加入的插件，保留啟用狀態。

用 `tdnext disable show-directory` 暫停、`tdnext enable show-directory` 恢復，或 `tdnext remove show-directory` 刪除已安裝的套件。`enable` 不會安裝插件。`requires_plugins = ["files"]` 要求指定 ID；`[ipc]` 下的 `requires = ["tdnext.open-with.v1"]` 要求至少一個已啟用的提供者。兩者皆不自動啟用。依賴停用或移除時，依賴者保持啟用但桌面會略過它，直到依賴恢復。Settings、`tdnext list` 和啟動訊息會列出缺少的項目。

`add` 先暫存並檢查整個套件，再安裝及啟用；相同 ID 再加一次會換成新的套件內容並保留桌面設定。套件目錄會被整體替換：插件自己的持久資料應放在套件目錄以外，例如使用獨立的 XDG 資料目錄。目錄或封存檔只能包含一般檔案與目錄；封存檔的 `plugin.toml` 必須在根目錄。套件內的執行檔以 `./程式` 或 `bin/程式` 表示，必須有執行權限；路徑不可是絕對路徑，也不可含 `..`。不含 `/` 的名稱由桌面在 state 的 `bin/`、桌面執行檔旁及 `PATH` 查找。缺少的外部程式請先自行安裝。

### 發行封存檔與 HTTPS 網址

要打包供他人安裝，在 `plugin.toml` 的頂層（`[ipc]` 之前）加入 `platform = "linux-x86_64"` 或 `platform = "macos-arm64"`，使用該平台建置的執行檔。封存檔一定要宣告 `platform`；本機目錄可以省略，若有填也會檢查是否符合本機。

```sh
COPYFILE_DISABLE=1 tar -czf show-directory-linux-x86_64.tar.gz -C package .
tdnext add ./show-directory-linux-x86_64.tar.gz
```

也可以從 HTTPS 下載同一種封存檔（需要 `curl`）。例如：

```sh
tdnext add https://example.org/releases/show-directory-linux-x86_64.tar.gz
tdnext add --yes https://example.org/releases/show-directory-linux-x86_64.tar.gz
```

發布者可以把 `sha256sum show-directory-linux-x86_64.tar.gz`（macOS 用 `shasum -a 256`）的單行輸出存為同名的 `.tar.gz.sha256` 並一起發布。有摘要時會下載並比對，不符就拒絕；沒有時會印出提示並繼續。CLI 會列出來源網址、插件 ID、名稱與 manifest 中的 view／companion 命令，輸入 `y` 才安裝；`--yes` 仍列出資訊，但略過提示。請自行判斷下載來源是否可信。

## 3. Manifest 與 IPC 欄位

| 欄位 | 用途 |
| --- | --- |
| `id`、`name`、`description`、`version` | 都是必填字串；ID 格式為 `[a-z][a-z0-9_-]*`，不可和內建插件重名。`name` 是插件名稱，選單標籤由服務註冊時另外指定。 |
| `manifest_version`、`api_version` | 有 `[ipc]` 用 `2`，無 `[ipc]` 用 `1`；目前 `api_version = 1`。 |
| `capabilities` | 必須有且只有一個角色：`desktop.service`（背景服務）、`desktop.view`（窗格）、`desktop.host`（桌面外框）、`icons.provider`（圖示提供者）。host 必須指定 `command`，桌面會執行已啟用的相容 host，傳入 `args` 後再附加 `--core PATH --config PATH -- DIR`。 |
| `command`、`args`、`placement`、`icon`、`icon_key` | View 可用 `shortcuts` 指定頁尾提示、`environment` 選擇 `inherit`（預設）、`interactive-shell` 或 `isolated-xdg`。用 `command` 指定執行檔、`args` 傳參數，`placement` 可用 `sidebar`（預設）或 `header`；`icon` 為 1–4 個簡單的終端機字形，`icon_key` 為圖示查詢鍵。 |
| `view_interfaces`、`host_interfaces` | View 宣告需要的介面，如 `tdnext.terminal-view.v1`；host 宣告提供的介面，啟用時要相容。 |
| `requires_plugins`、`requires_executables` | 依賴的插件 ID 與執行檔清單。`add` 和 `enable` 要求依賴已啟用；缺少的執行檔須事先準備。 |
| `platform` | 發行封存檔的目標平台；本機目錄選填。 |

### 註冊桌面快捷鍵

`shortcuts` 只顯示工具的頁尾說明。要讓使用者從其他窗格切換到你的 `desktop.view`，在 `plugin.toml` 加入獨立的表格：

```toml
[bindings]
open = "Alt+a"
```

每個 view 可註冊一個 `open`。`sidebar` 會切換到該 view；`header` 會記住原窗格，插件可用 `$TDNEXT_ZELLIJ action return-to-origin` 返回。沒有註冊的 header 仍可點選。Settings 自己註冊 `Alt+o`，和 header 排序無關。

單鍵格式為 `Alt+` 或 `Ctrl+` 加一個小寫英文字母或數字，或 `F1` 到 `F12`。以英文輸入法為準，Zellij 鎖定模式下不攔截。請選用終端機能傳送的組合。

`desktop.host` 以同一個表格註冊外框操作。以下是隨包 host 的宣告；`views` 可用 `Alt+1..9` 或 `Ctrl+1..9`，保留九個位置，只綁定實際存在的側邊欄項目：

```toml
[bindings]
quit = "Ctrl+q"
panes = "Ctrl+p"
sidebar = "F7"
views = "Alt+1..9"
```

已啟用插件的快捷鍵不可重複。`add` 或 `enable` 衝突時會列出按鍵與兩個插件 ID，拒絕變更；先停用其中一個或修改宣告再重新加入。啟動時也會檢查要載入的插件，衝突就停止啟動。重新開啟桌面才會套用變更。自訂 host 從 `--config` 的 JSON 頂層 `bindings` 讀取自己的註冊，各 view 的註冊在 `views[].bindings`。

### IPC

`[ipc]` 可用於 view 與 service：

- `companion`：背景程式的 argv，第一項是執行檔。`desktop.service` 必須指定；view 省略時由 view 程式本身連線。
- `provides`：允許對外註冊的服務鍵。
- `requires`、`optional`：允許查詢及呼叫的服務鍵。Companion 會等所有 `requires` 都有就緒的提供者才啟動；`optional` 不會擋啟動，可能查到空清單。
- `publishes`、`subscribes`：允許發布或訂閱的事件鍵。使用 SDK 的 `Event<T>`、`emit`、`subscribe` 接收同一套資料格式；內建的 `SERVICES_CHANGED` 可用來重新查詢提供者。

服務鍵與事件鍵須用小寫 ASCII，格式為 `[a-z][a-z0-9_-]*(\.[a-z0-9][a-z0-9_-]*)+`，至少有兩段，以 `.` 分隔。例如 `mytool.summarize.v1` 合法，`MyTool.summarize.v1` 會被拒絕。

### 製作圖示提供者

建立 `acorn/plugin.toml` 即可，不需要執行檔或 IPC。隨附的 `plugins/icons/plugin.toml` 也使用同一種格式。

```toml
id = "acorn"
name = "Acorn"
description = "Tree and document icons"
version = "1.0.0"
manifest_version = 1
api_version = 1
capabilities = ["icons.provider"]

[icons]
files = ["[C]", "\uea83"]
folder = ["[D]", "\uea83"]
file = ["[T]", "\uea7b"]
"myapp.notes" = ["[N]", "\uea7b"]
```

執行 `tdnext add ./acorn`，在 Settings → General 的 Provider 選 Acorn，選好 Style 後重啟桌面。
每個鍵依序指定 Compatibility 與 Codicons 兩個短字串，不可包含控制字元。含點的鍵要加引號。
側邊欄依 view 的 `icon_key` 查詢（例如 `files`、`monitor`、`shell`）；沒有對應鍵或提供者未啟用、已移除時，使用 view 的 `icon`，再沒有才顯示 `[]`。
Files 清單的 `folder` 和 `file` 分別加在目錄和檔名之前；省略時不加圖示。

其他 view 可讀取環境變數 `TDNEXT_ICON_MAP` 指向的 JSON 檔。內容是本次啟動依樣式選出的鍵值對，例如 `{"files":"[C]","folder":"[D]","file":"[T]","myapp.notes":"[N]"}`。沒有提供者時是空物件；獨立執行時環境變數可能不存在。

## 4. Files 的服務鍵與派送

Files 使用 `tdnext_sdk::open_with::Request`。JSON 的 `path` 是 Unix 路徑的位元組陣列，例如 `{"path":[47,116,109,112]}` 是 `/tmp`，也能保留非 UTF-8 檔名；在 Rust 裡用 `Request::new` 及 `request.path()` 處理。三種請求的差別如下：

| 服務鍵 | Files 何時列出 | 請求 |
| --- | --- | --- |
| `tdnext.open-with.v1` | 選取目錄 | `path` 是目錄，不帶 `instruction`。 |
| `tdnext.explain-file.v1` | 選取檔案 | `path` 是檔案，不帶 `instruction`。 |
| `tdnext.edit-file.v1` | 選取檔案 | `path` 是檔案；選定 handler 後，Files 會提示輸入一行 `instruction` 字串。 |

三者的成功回覆都是 JSON `null`（Rust 的 `Ok(())`），失敗為錯誤字串，Files 會顯示錯誤。回覆成功可表示已啟動工作（例如已開啟工具窗格）而非等互動工具退出。只提供目錄功能可用 `open_with::serve`；提供多個動作用 `serve_actions` 搭配 `Action::{Directory, Explain, Edit}`。內建 OpenCode 插件同時示範這三個鍵。

`Client::handlers(key)` 會列出該鍵所有已就緒的註冊，附 `instance`、提供者的插件 ID 和標籤；Files 以動作、提供者和標籤列出所有可用 handler。每次呼叫只派給所選的 `instance` 一次，不自動更換提供者或重試。核心約 4 秒後回 `timeout`（不代表提供者的工作已取消）；提供者撤銷註冊或斷線時會移除該 handler，已在途或仍指向舊實例的呼叫可收到 `provider_gone`。SDK 等單次請求回覆的上限是 6 秒。不要重用上次工作階段的實例 ID。

註冊標籤不可為空，不可含控制字元，且上限是 128 個 UTF-8 位元組（不是 128 個字元）。標籤由執行中的插件提供，SDK 和核心會在註冊時以 `invalid label` 拒絕不合規的標籤。請為不同動作取簡短且不同的標籤，例如「用 MyTool 解說」與「用 MyTool 編輯」，避免窄畫面截斷重要資訊。

## 5. 定義新服務鍵

1. 選一個自己管理的命名空間，如 `mytool.summarize.v1`，把鍵名與 JSON 請求／回覆格式寫在提供者與呼叫者可共用的 Rust crate 中。用 Serde 定義雙方的型別。
2. 提供者在 manifest 的 `provides` 宣告鍵，程式以 `Client::connect()` 連線、呼叫 `provide(key, label)`，保留回傳的 `Registration`，再呼叫 `ready()`。從 `next_message()` 取得 `Message::Call { id, key, value }`，反序列化 `value` 並處理後，以 `client.reply(id, Ok(value))` 或 `client.reply::<Reply>(id, Err(error))` 回覆，其中 `Reply` 是成功回覆的型別，`error` 是 `String`。
3. 呼叫者在 `requires` 或 `optional` 宣告相同的鍵，透過 `handlers(key)` 列出實例，再以 `call::<_, Reply>(key, instance, request)` 呼叫。若呼叫者要保存預設提供者，讓使用者選擇；核心不會代選。新鍵可以由你自己的插件呼叫；Files 的 `o` 選單只查上一節的三個鍵。

## 6. 除錯

- `tdnext version` 確認桌面版本，`tdnext list` 確認 ID 已啟用並查看 manifest 診斷。測試時可把 `TDNEXT_STATE_DIR` 指到獨立的測試目錄；安裝、`list`、`enable` 和啟動桌面都用同一個設定。
- 選單空白時，確認 Files 已啟用、選取對應的檔案或目錄，並重新啟動桌面。檢查 `provides` 的鍵名、`companion` 的執行權限、所需服務，以及是否完成 `provide` 和 `ready`；`Registration` 被 drop 會撤銷註冊。以工作執行緒處理同步 IPC，避免卡住 UI。
- 用 `tdnext desktop --debug [DIR]` 啟動。進入桌面畫面前，終端會印出狀態目錄下的 `logs/` 路徑；可從另一個終端查看記錄，或按 `Ctrl+q` 回到原終端後再查看。
- `plugin-<id>.log` 收集各 companion 的 stdout、stderr 和結束狀態，每個檔案最多 4 MiB，超額輸出會捨棄。`services.log` 記錄服務註冊、撤銷（插件 ID、服務鍵和標籤）以及握手被拒的原因。若 `requires` 宣告的服務尚未就緒，companion 會先等待；約 4 秒後仍缺少的服務會記在 `services.log`，companion 啟動前不會有自己的記錄檔。
- 每次開始寫入除錯記錄時會取代上次的記錄；一般模式不寫入這些檔案。無法寫入記錄時會顯示提示，桌面及插件服務仍會啟動。同一狀態目錄一次只能有一個桌面寫入除錯記錄。
- 透過桌面啟動來測 IPC；直接執行 companion 會缺 `TDNEXT_PLUGIN_SOCKET`／`TDNEXT_PLUGIN_TOKEN`。不要把 token 寫進記錄。
