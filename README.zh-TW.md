# BinEditor Tool

[English](README.md)

開發中的 Windows 與 Linux 原生二進位／Intel HEX 編輯器。目前版本（0.1.0）
只提供階段 0 的位址換算示範，尚不能編輯檔案。十個合成 Byte 放在記憶體中；
切換每位址 1、2、4 Bytes 只改變分組與顯示位址。視窗也示範繁體中文、等寬 HEX
資料及跟隨系統／淺色／深色主題。結束時不儲存設定。

## 開發

| 元件 | 職責 |
| --- | --- |
| [Core](crates/bineditor-tool-core) | 獨立 Rust 位址運算，不依賴 GUI。 |
| [Desktop](apps/desktop) | 以 WGPU 渲染的 egui／eframe 原生視窗，呼叫 Core。 |

兩套件共用一個 Cargo 工作區、版本與根鎖檔。

### 環境需求

- Rust stable、Cargo、rustfmt、Clippy（Edition 2024）。eframe 0.38.1
  要求 Rust 1.95 以上，請使用當前 stable 工具鏈。
- Windows x64：MSVC C++ 建置工具及 Windows SDK；Linux x86_64：
  C 編譯器／連結器與基本開發環境（如 Ubuntu 24.04 的
  `build-essential` 及 `pkg-config`）。
- 原生執行需要可用的 Windows 桌面或 Linux X11／Wayland 工作階段及相容
  WGPU 圖形驅動（包含適用的軟體 Vulkan 實作）。Linux 需具備 X11／Wayland
  用戶端與合成函式庫、XKB 執行環境；無頭建置不能證明 GUI 可用。
- 執行已建置程式不需要 Node.js、Python 執行環境、瀏覽器、WebView 或背景服務。

由專案根目錄執行：

```sh
cargo build --workspace --locked
cargo run --locked -p bineditor-tool-desktop
```

執行檔為 `target/debug/bineditor-tool-desktop`（Windows 加上 `.exe`）。
也可從專案以外的工作目錄執行。以終端啟動可看到顯示／WGPU 初始化錯誤與實際
選用的圖形後端。內嵌字型不需在執行時安裝。

### 驗證

```sh
cargo test --locked -p bineditor-tool-core
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --locked
```

日常 CI 的兩個作業分別在 Ubuntu 24.04 與 Windows 2025 執行，格式檢查只在
Linux 執行。原生桌面、字型可讀性、圖形後端、DPI 及正常關閉須分平台實測，
不可單靠 CI 判定通過。

## 目前限制

BIN／Intel HEX 讀取、編輯、復原／重做、比較、設定、說明、封裝及發布驗收
留後續階段。本示範不讀寫實際檔案。內嵌繁體中文字型僅是示範子集，尚未支援
未來完整介面及任意檔名的字元覆蓋。

## 授權

[MIT](LICENSE)。內嵌字型另依[個別授權與來源](licenses/README.md)。
