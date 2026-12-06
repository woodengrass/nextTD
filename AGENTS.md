# 開始工作

以目前的 Git 根目錄為準。先讀 `GOALS.md` 和改動範圍內適用的 `*.adr.md`；建置與執行方式見 `README.md`。
v1.0 插件桌面的設計、待決問題與跨機交接見 [架構草案](docs/v1-architecture.md)；使用者審閱前不寫程式。

## 開發流程

從 `main` 開功能分支。開發中先跑與改動相關的檢查，交付前在根目錄執行 `make check`。開 PR 後用 `gh pr checks <PR號碼> --watch --fail-fast` 查看結果，確認 `ci-required` 通過後再合併。

## 專案指令

- `make verify-dist ARCHIVE=<archive.tar.gz>`：只跑發行包驗收（`scripts/verify-dist.py`，有 venv 時用 venv 的 Python）。
- `make check` 需 Rust 1.95、rustfmt、clippy、uv（CI：0.9.5）與 Python 3.12；未指定 `ZELLIJ_SRC` 時會連網 shallow-fetch 釘選的 Zellij。
- `TMPDIR` 路徑過長時，測試中的 Zellij socket 會超過長度上限而間歇性啟動失敗；`make check` 請用預設的 `/tmp` 或其他短路徑。
- Linux：`make check` 與 `make dist` 需 `musl-gcc`（Ubuntu：`sudo apt install musl-tools`）；打包時若缺少 `x86_64-unknown-linux-musl`，會用 rustup 安裝；發行執行檔在各 crate 的 `target/x86_64-unknown-linux-musl/release/`。
- macOS（Apple Silicon）：`make dist` 需 Xcode Command Line Tools（`xcode-select --install`）；`make check` 另需 `brew install btop neovim openssl@3 pkg-config tmux`，再執行 `OPENSSL_DIR="$(brew --prefix openssl@3)" make check`；發行執行檔在各 crate 的 `target/aarch64-apple-darwin/release/`。
- `make check ARCHIVE_OUT=<絕對路徑>`：全數通過後才輸出受測壓縮包與 `<路徑>.sha256`（`sha256sum` 格式）。
- `tests/golden/**/*.screen`（含 `tests/golden/ansi16/`）與 `tests/golden.lock*` 預設凍結；首次加入或經使用者同意的修改需有 `Spec-change:` commit trailer，且畫面雜湊須與各自鎖定檔相符（`ansi16` 專用 `tests/golden.lock.ansi16.json`）。既有基準與鎖定檔不可刪除，`scripts/check-golden-lock.py` 首次加入也需 trailer，加入後不可改動。

## 使用 VM

一般開發與 CI 不需要 VM。只有任務明確需要 VM 或 `partner-test` 基準時，才讀根目錄的 `./VM-INFO.md`。這是本機檔案，不提交到 Git；若檔案不存在，請指出缺少本機設定，不要猜測連線方式。保留 VM 既有的設定與工作階段，不得刪除或覆寫。
