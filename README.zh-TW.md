# BinEditor Tool

[English](README.md)

開發中的 Windows 與 Linux 原生二進位／Intel HEX 編輯器。目前版本（0.1.0）
可將真實 BIN 與 Intel HEX 開啟至工作區，具備獨立分頁、稀疏資料顯示、
精確 Byte 導覽與選取。每位址可顯示 1、2、4 Bytes。可編輯的連續記憶體 BIN
支援新增未命名文件、單 Byte HEX 覆寫／插入、序列寫入、重複寫入、填滿選區、範圍刪除、擴充與裁切（含清空）。具編輯資格的 Intel HEX 支援稀疏覆寫、插入、重複寫入、填滿選區及絕對範圍刪除（含清空），不支援擴充／裁切；
兩種格式皆能匯入磁碟上的 BIN 或 Intel HEX，指定新起點並保留或填補來源空缺。
資料格支援 HEX 複製與貼上預覽，每次上限為 4 MiB 原始資料。
各文件獨立復原／重做，共用全域額度。按 Ctrl+S 以原格式儲存。
參見 [Desktop 使用指南](docs/desktop/USER_GUIDE.zh-TW.md)。

## 儲存與磁碟檔案變更

按 **Ctrl+Shift+S** 另存後，分頁會改用新檔。可明選 BIN 或 Intel HEX，預覽洞的填值或新起點後確認。實際轉格式或改址會重設此頁位置與歷史。「檔案 → 本次儲存選項」提供一代備份與寫後驗證。關閉時逐份選擇儲存、捨棄或取消。

回到視窗、文件或比較頁時，程式會在背景檢查具名來源的身分與檔案資訊。比較頁會檢查兩側。
發現不同時，狀態區列出路徑及未存狀態。保留原頁可繼續編輯，儲存時會再核對原檔。

## 全檔與選區校驗

在來源分頁選擇**工具 → CRC／Checksum**，唯讀或未命名文件也可使用。各頁預選**全檔**與 CRC-32/ISO-HDLC。選好方法再按**計算**。**固定選區**會記住選區兩端的 Byte 位址，移動游標不改範圍。按**重新取得選區**才改用目前選區。更換方法或範圍會清除結果並撤回等候中的校驗，請再按計算。編輯、復原或重做後須重新取得固定選區。

BIN 從偏移 0 起算，Intel HEX 全檔從最低至最高已定義位址。依位址由低至高計入每個已定義 Byte 一次，含未存修改。略過空缺，包括固定選區兩端的空缺，排除記錄文字及中繼資料。實算量加略過量等於跨度。空檔或全洞無可計算資料，單個真實 00 的 Checksum8 則是有效的 `0x00`。

| 方法 | 位數 | Poly | Init | RefIn／RefOut | XorOut | ASCII `123456789` |
|---|---:|---|---|---|---|---|
| CRC-16/MODBUS | 16 | 0x8005 | 0xFFFF | true / true | 0x0000 | `0x4B37` |
| CRC-32/ISO-HDLC | 32 | 0x04C11DB7 | 0xFFFFFFFF | true / true | 0xFFFFFFFF | `0xCBF43926` |

範例共 9 B，不含換行。MODBUS 顯示數值，不交換位元組。Checksum8、Checksum16、Checksum32 將無號 Byte 逐一加總，取低 8、16、32 位。`FF 02` 的結果依序是 `0x01`、`0x0101`、`0x00000101`。按**複製結果**只送出畫面上的十六進位值，保留前導零。計算本身不更改文件或剪貼簿。

Esc 或關閉浮窗只會收起視窗。可在狀態列撤回等候或取消執行中的校驗，等工作停止再改參數。回到來源頁可重開查看結果。磁碟另有變更時，記憶體文件仍算本頁內容。分頁來源查驗失敗時，請重新檢查或重載。

## 個人與可攜模式

「檢視」會顯示啟動時選定的模式。要使用可攜模式，請在執行檔旁放置空白的 `portable.flag` 後啟動。Linux AppImage 請放在 `$APPIMAGE` 指向的外部檔案旁。移除旗標並重新啟動即可切回個人模式。兩處檔案各自保存，變更工作目錄不影響選址。

| 模式 | 狀態檔 |
| --- | --- |
| Windows 個人 | `%APPDATA%\bineditor-tool\state.json` |
| Linux 個人 | `$XDG_CONFIG_HOME/bineditor-tool/state.json`。若 XDG_CONFIG_HOME 未設、空白或為相對路徑，使用 `$HOME/.config/bineditor-tool/state.json` |
| 可攜 | 執行檔或外部映像檔旁的 `config/state.json` |

**檢視 → 重設視窗配置**會還原一般視窗（空間足夠時為 1060 × 640 邏輯點），收合檢視器、將寬度設回 230，並恢復差異清單的自動初始高度。四類目錄、當次端序、文件與修改都會保留。啟動時會恢復正常尺寸、可取得的外框位置（實體像素）、最大化狀態、檢視器開關及兩個面板的尺寸。螢幕移除或縮放改變時可能調整位置。Wayland 下可能由視窗管理員決定位置。

開啟、另存（含初次儲存）、檔案匯入、選區匯出各記最後成功的目錄。選擇器先用當次草稿明選的目錄，再用同類可用紀錄，最後回到原有起點。原生對話框可能自行決定起點。原地儲存或取消不更新紀錄。重啟不重開文件。狀態檔不記錄文件內容、分頁、剪貼簿、語言、主題或工具選項。

異動停止約一秒後合併保存，退出前補存。可從 `state.json.bak` 恢復上一份有效狀態，與文件備份選項無關。重建前會將損壞原件保留為 `state.json.damaged-…`。版本過新、外部換檔或位置不安全時可能停寫，變更僅當次有效。請查看提示與目錄權限，程式不會自動改存其他位置。退出時若寫入失敗，可重試或不保存視窗狀態並結束，兩者都不會重送文件儲存。

## 資料檢視器與複製為 C 陣列

在一般、唯讀或比較分頁選擇**檢視 → 資料檢視器**。右側面板從游標讀取無號 8、16、32 位元值，同時顯示十進位和十六進位。首次使用時收合，每次啟動皆從小端開始。切換大小端只改變解讀，本次開啟的分頁共用面板設定。

選擇**工具 → 複製為 C 陣列**或使用資料格右鍵選單。核對來源、範圍與總量，按**複製**送出完整內容。上限為 1 MiB 原始資料。含空缺或超限時整筆拒絕，可改用匯出（Ctrl+E）。Ctrl+C 仍複製 HEX，HEX 複製與貼上各限 4 MiB。

```c
const unsigned char data[] = {0x00, 0x35, 0x46, 0xF7};
```

## 介面語言

啟動時預設跟隨系統。Windows 使用首選介面語言，Linux 依序查詢
`LANGUAGE`、`LC_ALL`、`LC_MESSAGES`、`LANG`。中文語系一律顯示繁體中文，
其餘或無法判斷時顯示英文。個別訊息缺譯時，整則訊息會以英文顯示。

在 **檢視 → 語言**（View → Language）選擇「跟隨系統」、「繁體中文」或
「English」，所有分頁立即生效。單選標記表示目前的偏好。「跟隨系統」採用
啟動時的語言。僅本次使用，重新啟動後跟隨系統。原生選檔視窗的控制項與
系統錯誤細節可能沿用作業系統語言。請先關閉對話框再切換。

尚未提供偏好儲存、設定快捷鍵
`Ctrl+,` 或內建手冊。

## 開發

| 元件 | 職責 |
| --- | --- |
| [Core](crates/bineditor-tool-core) | 獨立 Rust 位址運算、BIN／Intel HEX 讀取、記憶體編輯、歷史及唯讀比較，不依賴 GUI。 |
| [Desktop](apps/desktop) | 以 WGPU 渲染的 egui／eframe 原生視窗，呼叫 Core。 |

兩套件共用一個 Cargo 工作區、版本與根鎖檔。

### 環境需求

- Rust stable、Cargo、rustfmt、Clippy（Edition 2024）。eframe 0.38.1
  要求 Rust 1.95 以上，請使用當前 stable 工具鏈。
- Windows x64 建置：MSVC C++ 建置工具及 Windows SDK。Linux x86_64
  建置（Ubuntu 24.04）：`build-essential`、`pkg-config` 及 `libfontconfig1-dev`。
- 原生執行需要可用的 Windows 桌面或 Linux X11／Wayland 工作階段及相容
  WGPU 圖形驅動，無頭建置不能證明 GUI 可用。Ubuntu 24.04 須安裝所用顯示
  後端的執行函式庫（與建置工具不同）：
  - X11：`libx11-6`、`libx11-xcb1`、`libxcb1`、`libxcursor1`、`libxi6`、
    `libxkbcommon0`、`libxkbcommon-x11-0`（最後一項即使已成功建置仍是必要依賴）。
  - Wayland：`libwayland-client0`、`libwayland-cursor0`、`libxkbcommon0`。
  - Vulkan：`libvulkan1` 與相容驅動，例如 Mesa／軟體 Vulkan 的
    `mesa-vulkan-drivers`；使用 EGL／OpenGL 驅動則需對應的 `libegl1`、
    `libgl1` 執行函式庫；Wayland 搭配 EGL 時另需安裝 `libwayland-egl1`。
- Linux 系統字型查詢需要 `libfontconfig1` 執行函式庫。
- Linux 的跟隨系統主題透過工作階段 D-Bus 讀取桌面的 XDG Settings portal
  （`xdg-desktop-portal` 搭配桌面適用的後端），選擇跟隨系統時會更新；無偏好、
  不支援值或查詢失敗／逾時則回退深色，手動淺色／深色不依賴 portal。原生選檔使用 XDG FileChooser portal 及桌面後端，
  portal 無法使用時可使用 Zenity（需安裝 `zenity`）。部分後端無法辨識取消或
  服務失敗，會顯示中性提示並允許重試。內嵌介面字型未涵蓋的檔名字元由系統
  字型回退（Ubuntu 的 CJK 檔名可安裝 `fonts-noto-cjk`）。執行時
  不需要 Node.js、Python 執行環境、瀏覽器、WebView 或本程式專用背景服務。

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
cargo test --locked -p bineditor-tool-desktop
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --locked
```

日常 CI 的兩個作業分別在 Ubuntu 24.04 與 Windows 2025 執行，格式檢查只在
Linux 執行。原生桌面、字型可讀性、圖形後端、DPI 及正常關閉須分平台實測，
不可單靠 CI 判定通過。

### Core 文件開啟

`Document::open` 及 `open_with_control` 以作業系統唯讀方式開啟一般檔案。
自動辨識格式為不區分大小寫的 `.bin`、`.hex`；明確指定格式優先於副檔名，
其他副檔名須明確選擇格式。Core 不更改來源，記錄原始路徑、正規路徑、
作業系統檔案識別、長度及修改時間。完整載入記憶體的文件另記錄來源原始
Bytes 的 SHA-256（包含 HEX 文字及換行）。`Permission` 代表記憶體編輯資格，不能寫入來源。

- 不超過 256 MiB 的 BIN 採連續記憶體；更大的 BIN 保持唯讀，以 1 MiB 分頁及
  真正的八頁 LRU 快取讀取。連續載入會確認 EOF，包含宣告長度為零的來源。
  循序讀取不經分頁快取；每次分頁讀取前後驗證開啟的 Handle 及兩個來源路徑
  （原生路徑字串完全相同時只需核對一次），發現變動或無法驗證會使文件失效。
- Intel HEX 保留稀疏 Byte 位址，合併相鄰已定義資料，空洞只記錄長度而不補值。
  支援 00–05 Record；02 記錄在段內回繞 16 位元偏移，04 記錄維持 32 位元
  位址範圍內的線性延伸。起始執行位址為獨立中繼資料；格式錯誤回傳實體
  行號及 `HexErrorKind`。相同重疊資料只計一次，
  不同重疊資料拒絕載入。超過 256 MiB 的唯一資料量若能成功載入則為唯讀；
  若超出 1 GiB 內部工作配置上限（含來源追蹤、索引及暫存配置），則明確拒絕。
- `ByteRange` 為經檢查的半開 Byte 範圍。顯示仍採每位址 1／2／4 Bytes，
  尾端不足一組不補值。單次請求最多回傳 8 MiB 的已定義資料，並有獨立的
  32 MiB 結果配置上限；大量掃描須分段。同步控制回呼提供進度，並於讀取及
  整理批次之間支援取消，無法中斷正在等待的作業系統讀取。

日常測試包含小檔案及資源上限故障注入。實際大型檔案驗收會建立可清除的
合成檔案（包含超過 4 GiB 的稀疏檔，以及短記錄門檻案例最多約 738 MB 的 HEX
文字）。在 64 位元 Linux 或 Windows 執行，不納入日常 CI。先確認測試實際使用的
暫存磁碟區、可用磁碟空間及 RAM，並保留建置及系統運作餘裕。Windows 的
4 GiB 案例須先確認稀疏檔屬性才擴檔；Linux 先檢查空洞配置。稀疏設定或資源
檢查失敗時停止該案，絕不改用一般 4 GiB 檔案。單案分程序量測較適合比較
程序峰值（Linux VmRSS/VmHWM 為 KiB，Windows 工作集及峰值為 Bytes，
檔案邏輯／實占大小為 Bytes）。量測失敗則測試失敗；缺少平台證據不得當成
通過。整組 ignored 測試於同一程序串行執行，峰值可能含先前案例及子案例：

```sh
cargo test --release --locked -p bineditor-tool-core --test large_files -- --ignored --test-threads=1 --nocapture
# 或逐一執行，例如超過 4 GiB 的稀疏 BIN：
cargo test --release --locked -p bineditor-tool-core --test large_files -- --ignored --exact actual_sparse_bin_32 --test-threads=1 --nocapture
```

另外的 ignored 案例 `actual_short_record_capacity_34` 驗證 16 Bytes 記錄的
128／192／256 MiB 與 128 Bytes 記錄的 192／256 MiB，維持原工作配置上限。

### 記憶體 BIN 與 Intel HEX 編輯

- 具編輯資格的連續記憶體 BIN 及新增未命名 BIN 文件上限為 256 MiB。
  Intel HEX 依去重後有效資料量（不超過 256 MiB）判定可編輯資格；指定唯讀及容量唯讀維持保護。
- Core 提交前驗證完整操作。覆寫不可延伸檔案；插入及擴充可使資料長度增加至上限。
  範圍刪除前移保留的尾段，裁切移除尾段。清空須額外確認，空 BIN 仍可編輯。
  擴充循環填入一個 Byte（預設 FF）。
  新文件以初始填值為比較基準，已開啟 BIN 使用原始讀入快照。以 4 KiB 區塊
  按需保留原值，依**相同 Byte 位址**判斷差異，不追蹤被搬移資料的身分。
  縮短後消失的基準 Byte 仍保留至原值恢復，不受歷史淘汰影響。
  Intel HEX 記憶體編輯保留已解析的不可變基準，與目前稀疏段共享未修改資料，
  依絕對同址的資料值及定義狀態判定修改。空缺與真 FF 不同；覆寫只在既有
  範圍內，插入／刪除依絕對 Byte 位址位移（包含空缺）。預覽列出位移量及有效
  資料影響。清空後明確追加保留清空前的起點，原 EOF-only 檔從 0 開始。
  禁止跨越 32-bit 位址上限；HEX 暫不支援擴充／裁切。
- 所有文件的復原及重做合計最多 200 筆、512 MiB。單筆超額時拒絕，必要時僅在
  準備成功後淘汰最遠且最早進入目前堆疊的整筆歷史。文件資料及原值區塊另計
  記憶體成本；大量操作可能暫時使用較多記憶體，歷史不轉存磁碟。

## 搜尋 HEX

按 **Ctrl+F**，或從「搜尋 → 搜尋 HEX」、工具列或資料格右鍵開啟可移動的搜尋窗。
輸入完整 HEX Bytes，例如 `35 46 F7` 或 `3546f7`。空格、Tab 和換行只能分隔完整 Bytes。
**F3** 從游標所在 Byte 起往後找，**Shift+F3** 往前找，兩端都不繞回。
按「固定目前選區」只找完整落在其中的序列。按「列出全部」後點一列即可定位。

搜尋包含尚未儲存的修改，也適用於唯讀文件。空缺不等於 FF。搜尋本身不修改內容、歷史、
磁碟或剪貼簿。關閉搜尋窗後，長工作仍可從狀態列取消。

### 唯讀文件比較

Core 可比較兩份不同文件的目前內容（包含未儲存修改）。BIN 各側獨立指定 Byte 基址，
Intel HEX 沿用絕對位址。未定義與實際 `FF` 視為不同。首次完整掃描精確計算連續差異區段，
只保留最多 200 段；後續依完整區段邊界雙向重掃取頁。獨立有界讀取不干擾可見快取，
回傳前查驗兩側分頁來源。失敗或取消不回傳部分頁面，結果不持有可編輯資料快照。
來源中繼資料查驗無法保證外部檔案的原子快照。Desktop 比較分頁可選擇兩份已開文件，左右／上下同步檢視、每頁 200 段差異清單、前後差異導覽，以及各側獨立 HEX 搜尋與複製。比較全程唯讀，返回編輯保留文件。詳見[使用指南](docs/desktop/USER_GUIDE.zh-TW.md#唯讀比較)。

在一般、唯讀或比較分頁選擇「檔案 → 匯出選區」（Ctrl+E），可將目前資料輸出為 BIN 或 Intel HEX。比較時先核對來源側。確認前先預覽位址與空缺。未存修改和歷史會保留。詳見[匯出及恢復](docs/desktop/USER_GUIDE.zh-TW.md#匯出及恢復)。

## 目前限制

尚未提供資料格剪下、說明及封裝。重啟不恢復分頁。
原生選檔依平台而異，部分標籤與路徑字元需要相符的系統字型。背景取消無法中斷已進入系統的 I/O。

一件大型工作可與一次可見區讀取同時進行，另可等候一件請求。等候儲存須再次確認才寫入。
「撤回」只移除等候項目。其他分頁仍可進行不衝突的小修改。
遭阻擋的修改須等工作結束後重新核對並送出。

## 授權

[MIT](LICENSE)。內嵌字型另依[個別授權與來源](licenses/README.md)。

可編輯 BIN 與 Intel HEX 支援 Ctrl+H 等長 HEX 取代，依指定搜尋範圍預覽全部取代並確認一次，整批可一次復原及重做。
