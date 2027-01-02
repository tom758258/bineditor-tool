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

在 HEX 或 ASCII 格右鍵選**位元編輯…**，以目前位址單位修改一組資料，一次復原。另存可直接按儲存，預覽可選。先點兩個文件分頁再按 Ctrl+M 可預填 A、B，紅底標示已確認的差異。

按 **Ctrl+Shift+S** 另存後，分頁會改用新檔。可明選 BIN 或 Intel HEX，預覽洞的填值或新起點後確認。實際轉格式或改址會重設此頁位置與歷史。「檔案 → 本次儲存選項」提供一代備份與寫入後驗證。關閉時逐份選擇儲存、捨棄或取消。

回到視窗、文件或比較頁時，程式會在背景檢查具名來源的身分與檔案資訊。比較頁會檢查兩側。
發現不同時，狀態區列出路徑及未存狀態。保留原頁可繼續編輯，儲存時會再核對原檔。

## Option Table 製作視窗

未開啟 BIN 也能由 **工具 → Option Table…** 建立或編輯 `.bopt.json` 定義。可從 XLSX 或 ODS 選區提取新定義，並使用可重複使用的 JSON 模板。可設定位元配對、選項名稱及自訂欄位。可離線校對來源證據、採用提案，並手動試查功能值與位址資料。製作視窗有獨立的復原紀錄、儲存和檔案復原功能。可從 **檢視 → Option 面板** 載入已存 Table 並核對 BIN 排列，或在製作視窗選 **在目前 BIN 檢視**。右欄只讀取目前 BIN 資料，不修改檔案或儲存 Table。詳見[建立與復原 Table](docs/desktop/USER_GUIDE.zh-TW.md#option-table)。

## 全檔與選區校驗

在來源分頁選擇**工具 → CRC／Checksum**，唯讀或未命名文件也可使用。各頁預選**全檔**與 CRC-32/ISO-HDLC。選好方法再按**計算**。**固定選區**會記住選區兩端的 Byte 位址，移動游標不改範圍。按**重新取得選區**才改用目前選區。更換方法或範圍會清除結果並撤回等候中的校驗，請再按計算。編輯、復原或重做後須重新取得固定選區。

BIN 從偏移 0 起算，Intel HEX 全檔從最低至最高已定義位址。依位址由低至高計入每個已定義 Byte 一次，含未存修改。略過空缺，包括固定選區兩端的空缺，排除記錄文字及中繼資料。實算量加略過量等於跨度。空檔或全洞無可計算資料，單個真實 00 的 Checksum8 則是有效的 `0x00`。

| 方法 | 位數 | Poly | Init | RefIn／RefOut | XorOut | ASCII `123456789` |
|---|---:|---|---|---|---|---|
| CRC-16/MODBUS | 16 | 0x8005 | 0xFFFF | true / true | 0x0000 | `0x4B37` |
| CRC-32/ISO-HDLC | 32 | 0x04C11DB7 | 0xFFFFFFFF | true / true | 0xFFFFFFFF | `0xCBF43926` |

範例共 9 B，不含換行。MODBUS 顯示數值，不交換位元組。Checksum8、Checksum16、Checksum32 將無號 Byte 逐一加總，取低 8、16、32 位。`FF 02` 的結果依序是 `0x01`、`0x0101`、`0x00000101`。按**複製結果**只送出畫面上的十六進位值，保留前導零。計算本身不更改文件或剪貼簿。

Esc 或關閉浮窗只會收起視窗。可在狀態列撤回等候或取消執行中的校驗，等工作停止再改參數。回到來源頁可重開查看結果。磁碟另有變更時，記憶體文件仍算本頁內容。分頁來源查驗失敗時，請重新檢查或重載。

## 一般模式與獨立設定模式

「說明 → 關於 BinEditor Tool → 設定模式」會顯示啟動時選定的模式。預設為**一般模式**，使用系統使用者目錄。要採用**獨立設定模式**，請在執行檔旁放置空白的 `local-config.flag` 檔案後啟動。Linux AppImage 請放在 `$APPIMAGE` 指向的外部檔案旁。移除新旗標並重新啟動即可切回一般模式。變更工作目錄不影響選址。

獨立設定模式在主選單列右端空間足夠時顯示**獨立設定**。滑鼠停留可看說明，不提供模式切換。兩種模式都可從關於查詢。

只有新旗標可啟用獨立設定模式。舊 `portable.flag` 或已存在的 `config/` 資料夾不會自行啟用。原有檔案不移動、不刪除；使用同一個 `config/` 資料夾時直接讀取原有設定。旗標是目錄或無法確認時，程式會顯示設定位置問題，關於顯示僅本次有效，不會自行改用其他位置。

兩個位置分別保存 `settings.json`、`state.json` 與 `bookmarks.json` 及各自的備份。同一位置開啟的多個程式仍會共用設定。

| 模式 | 狀態檔 |
| --- | --- |
| Windows 一般模式 | `%APPDATA%\bineditor-tool\state.json` |
| Linux 一般模式 | `$XDG_CONFIG_HOME/bineditor-tool/state.json`。若 XDG_CONFIG_HOME 未設、空白或為相對路徑，使用 `$HOME/.config/bineditor-tool/state.json` |
| 獨立設定模式 | 執行檔或外部映像檔旁的 `config/state.json` |

**檢視 → 重設視窗配置**會還原一般視窗（空間足夠時為 1920 × 1080 邏輯點），收合檢視器、將寬度設回 230，並恢復差異清單的自動初始高度。四類目錄、當次端序、文件與修改都會保留。啟動時會恢復正常尺寸、可取得的外框位置（實體像素）、最大化狀態、檢視器開關及兩個面板的尺寸。螢幕移除或縮放改變時可能調整位置。Wayland 下可能由視窗管理員決定位置。

開啟、另存（含初次儲存）、檔案匯入、選區匯出各記最後成功的目錄。選擇器先用當次草稿明選的目錄，再用同類可用紀錄，最後回到原有起點。原生對話框可能自行決定起點。原地儲存或取消不更新紀錄。重啟不重開文件。狀態檔不記錄文件內容、分頁、剪貼簿、語言、主題或工具選項。

視窗異動停止約一秒後合併保存，最近清單變更儘早保存，退出前補存。可從 `state.json.bak` 恢復上一份有效狀態，與文件備份選項無關。重建前會將損壞原件保留為 `state.json.damaged-…`。版本過新、外部換檔或位置不安全時可能停寫。請查看提示與目錄權限，程式不會自動改存其他位置。

其他程式已更新狀態主檔或備份時，程式會保護該版本，不覆寫。自動紀錄在本次仍可使用，狀態列只顯示一次提示受影響的最近開啟紀錄或視窗配置。此類狀態衝突不會阻擋正常開檔。主動移除單筆或確認清空全部後若無法保存，會提示只更新本次清單，重新啟動後可能再次顯示舊紀錄。

退出時如仍有未保存的狀態，須選擇後續處理。可重試時選擇重試，或不保存受影響的視窗狀態及最近清單並結束。兩者都不會重送文件儲存。

## 資料檢視器與複製為 C 陣列

在一般、唯讀或比較分頁選擇**檢視 → 資料檢視器**。右側面板從游標讀取無號 8、16、32 位元值，同時顯示十進位和十六進位。首次使用時收合，每次啟動皆從低位元組在前開始。切換位元組順序只改變解讀，本次開啟的分頁共用面板設定。

選擇**工具 → 複製為 C 陣列**或使用資料格右鍵選單。核對來源、範圍與總量，按**複製**送出完整內容。上限為 1 MiB 原始資料。含空缺或超限時整筆拒絕，可改用匯出（Ctrl+E）。Ctrl+C 仍複製 HEX，HEX 複製與貼上各限 4 MiB。

```c
const unsigned char data[] = {0x00, 0x35, 0x46, 0xF7};
```

## 介面語言

啟動時預設跟隨系統。Windows 使用首選介面語言，Linux 依序查詢
`LANGUAGE`、`LC_ALL`、`LC_MESSAGES`、`LANG`。中文語系一律顯示繁體中文，
其餘或無法判斷時顯示英文。個別訊息缺譯時，整則訊息會以英文顯示。

從 **檢視 → 設定** 選擇介面外觀、編輯區、檔案比較及檔案預設。`Ctrl+,` 開啟最後瀏覽分類。
語言與主題在介面外觀設定；顯示選項仍使用同一設定窗。「跟隨系統」採用啟動時語言；
明選語言或主題並保存後，重新啟動仍生效。介面字級、資料字級及手冊字級可分別調整。手冊可選 14／16／18／20，預設 16。
「套用」保存完整偏好，「確定」保存後關窗，「取消」或 Esc 回到最後套用值。
還原本頁與全部還原先修改草稿，確認套用才保存。新文件及新比較採用已套用預設，
原有文件與目前比較的位址單位、排列仍可各自調整。

工具列採線條圖示，滑鼠懸停顯示雙語介面指定語言的功能名稱與快捷鍵。
從 **檢視 → 工具列** 顯示或隱藏，重新啟動後保留上次選擇。
隱藏後主選單與快捷鍵依然可用，包括 **檢視 → 位址單位** 操作作用文件。
偏好與視窗狀態分別保存於當次一般或獨立設定模式的 `settings.json` 及 `state.json`。
無法保存時顯示錯誤；適用情形可明選「僅本次套用」，不代表已永久保存。
原生選檔控制項與 OS 診斷可能沿用作業系統語言。

說明選單提供內建離線手冊（F1）、快捷鍵一覽及關於。關於顯示 Cargo 程式版本及生效語言偏好，不顯示 Git 提交或工作樹狀態。

## 手動建置桌面版

在 GitHub Actions 選 **Build Windows Desktop** 或 **Build Linux Desktop**，按 **Run workflow** 並選分支。全程使用該次選定的提交。日常 CI 不產生下載檔。

| 模式 | 執行內容 |
| --- | --- |
| `build`（預設） | 原生 Release 建置一次，再封裝與驗包。 |
| `release-acceptance` | 先檢查說明、封裝測試、格式、Clippy、測試和開發建置，再建置及封裝一次 Release。隔離視窗檢查前後核對同一成品，直接選這個模式即可。 |

Windows 工作成功後，下載 `bineditor-tool-windows-x64-<短提交碼>` 或 `bineditor-tool-release-acceptance-windows-x64-<短提交碼>`。先解開 GitHub 外層壓縮檔，在 PowerShell 依同層校驗檔核對**內層產品 ZIP**，確認相符才解壓。

```powershell
$zip = 'bineditor-tool-0.1.0-windows-x64.zip'
$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLowerInvariant()
if ((Get-Content -Raw checksums.txt) -cne "$hash  $zip`n") { throw 'Checksum mismatch' }
```

請依實際版本調整檔名。開啟產品資料夾內的 `BinEditor Tool.exe`，保留該 ZIP、完整提交、執行編號與 SHA-256 供實機驗收。缺少桌面時可能只完成驗包，啟動失敗或原因不明的退出會停止交付。下載前請確認整次執行成功。

Linux 為選配。兩種模式都在建置主機驗包，**本次不提供 AppImage 下載**。一般建置只留摘要。個人自用可依下方指令在本機封裝。

兩平台正式模式另存 `bineditor-tool-acceptance-evidence-<平台>-<短提交碼>-<執行編號>-<嘗試次數>`，包含 `report.json` 及 `summary.md`。儲存庫公開，登入且有讀取權者可下載上傳的成品及報告，保留 30 天。自動檢查成功仍需在同一檔案實測編輯、選檔、設定及圖形相容性，請另記結果，勿重建替換。

## Linux x86_64 AppImage

將 AppImage 和同版的 `checksums.txt` 放在同一資料夾，與 Windows ZIP 的校驗檔分開。先在該處核對 SHA-256，成功後才允許執行。也可在檔案管理員設定執行權限後開啟。

```sh
sha256sum -c checksums.txt
chmod +x ./bineditor-tool-0.1.0-linux-x86_64.AppImage
./bineditor-tool-0.1.0-linux-x86_64.AppImage
```

需要相容的 glibc、libgcc、X11 或 Wayland 桌面與圖形驅動。系統提供 Fontconfig、桌面入口服務或 Zenity 選檔。一般掛載需要 FUSE，若缺少可暫時解壓執行：
`APPIMAGE_EXTRACT_AND_RUN=1 ./bineditor-tool-0.1.0-linux-x86_64.AppImage`。
無須 Python 或 Rust。程式不安裝系統選單或關聯檔案。圖示呈現由桌面決定。獨立設定的 `local-config.flag` 和 `config/` 位於下載檔旁，兩種啟動方式相同。

### 自行建置 Linux 版

在乾淨的已提交版本使用 x86_64 Linux、Rust stable、下列原生建置相依、Python 3.11 以上、binutils、ImageMagick（convert）及 PATH 上的 linuxdeploy（07333c6，含 AppImage 外掛）。外掛會下載 Type 2 runtime，核對版本為 fedfad5。若建置機缺少 FUSE，可在封裝指令前加上 `APPIMAGE_EXTRACT_AND_RUN=1`。相容的 glibc 最低版本取決於建置主機。

```sh
python3 scripts/build_desktop.py
python3 scripts/release_package.py
python3 scripts/release_package.py --verify
```

保留 `dist/linux-x86_64/` 和 `dist/linux-appimage.json` 供原機驗證。只交付 `release/` 內的 AppImage 與校驗檔。再次建置前請移走原產物及紀錄。

## Windows 免安裝版

在有可用桌面及相容顯示驅動程式的 Windows 10／11 x64 上，完整解壓縮 ZIP，雙擊 `bineditor-tool-<版本>/BinEditor Tool.exe`。保留同層的 LICENSE、THIRD_PARTY_NOTICES.txt 和 licenses/。不需另裝 Visual C++ 執行階段、WebView2 或開發工具。

正式版不開啟主控台。程式收到圖示、視窗、圖形或編輯器初始化錯誤時，會以 Windows 對話框說明失敗環節與建議操作。若 Windows 在載入前阻擋程式或程序直接崩潰，可能沒有提示。

**自行建置**需要 Windows x64、MSVC、Windows SDK、Rust stable 和 Python 3.11 以上。從 x64 開發人員命令提示字元，在乾淨的已提交版本執行下列指令。建置會靜態連結 VCRuntime，使用系統 UCRT。若 `dumpbin /DEPENDENTS` 無法列出 EXE 的相依項目或仍列出需另裝的 VC 執行階段，建置會停止。Debug 保留主控台。

```powershell
python scripts/build_desktop.py
python scripts/release_package.py
python scripts/release_package.py --verify
```

建置產物位於 `dist/windows-x64/`；封裝後的 `release/bineditor-tool-<版本>-windows-x64.zip` 及同層 `checksums.txt` 分別是免安裝包與 SHA-256。

一般模式為預設。在 EXE 旁自行添加空白 `local-config.flag` 並重新啟動即可使用獨立設定模式。免安裝 ZIP 不包含新舊旗標或使用者設定。請先保留既有建置／封裝輸出，再執行下一次建置。日常 CI 成功不代表 Windows 原生桌面已驗收。

## 開發

| 元件 | 職責 |
| --- | --- |
| [Core](crates/bineditor-tool-core) | 獨立 Rust 位址運算、BIN／Intel HEX 讀取、記憶體編輯、歷史及唯讀比較，不依賴 GUI。 |
| [Option Table](crates/bineditor-tool-option-table/README.zh-TW.md) | 建議 XLSX 與 ODS 選區、核對欄位及提取可校對的定義。驗證手動編輯，透過 Core 儲存及復原定義表與解析模板 JSON。 |
| [Desktop](apps/desktop) | 以 WGPU 渲染的 egui／eframe 原生視窗，呼叫 Core 及 Option Table 函式庫。 |

三套件共用一個 Cargo 工作區、版本與根鎖檔。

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
cargo test --locked -p bineditor-tool-option-table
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

尚未提供資料格剪下。重啟不恢復分頁。
原生選檔依平台而異，部分標籤與路徑字元需要相符的系統字型。背景取消無法中斷已進入系統的 I/O。

一件大型工作可與一次可見區讀取同時進行，另可等候一件請求。等候儲存須再次確認才寫入。
「取消等候」只移除等候項目。其他分頁仍可進行不衝突的小修改。
遭阻擋的修改須等工作結束後重新核對並送出。

## 授權

[MIT](LICENSE)。內嵌字型另依[個別授權與來源](licenses/README.md)。

可編輯 BIN 與 Intel HEX 支援 Ctrl+H 等長 HEX 取代，依指定搜尋範圍預覽全部取代並確認一次，整批可一次復原及重做。

### 檔案與格線預設

「檢視 → 設定」含介面外觀、編輯區、檔案比較、檔案預設四個分類。檔案預設可調整新增填值（出廠 20）、空缺填值（FF）、備份原檔及寫入後驗證（出廠皆關）；填值必須為完整兩位 HEX。本次儲存選項只影響當次。另存不備份原件，選回原檔並接受一般儲存後恢復當次原本選擇。編輯區支援一般每列 16／32 Bytes 及格線跟隨位址單位或逐 Byte，深色資料採白字。序列寫入優先置於下方，空間不足時沿用草稿浮動。


## 最近開啟及拖放

「檔案 → 最近開啟」與空白工作區共用最多十筆成功開啟的完整路徑，最新在前。重新啟動不自動開檔。重開最近項目沿用上次成功格式及明選唯讀，重新判定容量。記憶格式解析失敗可明選重新選擇格式或返回；其他錯誤保留清單及目前工作。

「檢視 → 設定 → 檔案預設 → 記錄最近開啟的檔案」預設開啟，停用保留清單但不更新，重新開啟不補登。管理清單可直接移除單筆，清空全部須確認。完整路徑保存在目前模式的 `state.json`，清空不是安全抹除備份或先前選檔目錄。從備份恢復視窗狀態時最近清單留空。狀態檔已在磁碟上變更而無法自動保存紀錄時，狀態列只顯示一次提示，不影響正常開檔。主動移除單筆或清空全部後若無法保存，會提示重新啟動後可能再次顯示舊紀錄。

拖一份檔案至主視窗即可開啟，不改寫目前文件或比較側。`.bin`／`.hex` 不分大小寫直接判讀，其他或無副檔名先詢問格式。需要指定格式或唯讀時使用原開啟入口。拒絕資料夾和可辨識的同批多檔。Windows 與 Linux X11 有檔案事件來源，原生 Wayland 支援尚未確認。不能拖放時保留一般開啟及最近清單。需備份時，在原件同一資料夾保留一代 `.bak`。

「搜尋 → 書籤」提供固定位址書籤。Ctrl+F2 新增／移除書籤，F2／Shift+F2 循環跳轉有效項。書籤依已接納的完整檔案路徑獨立保存，不寫入韌體。管理清單同時顯示目前位址單位和實際 Byte 位址，格線及底部資訊欄可辨認書籤名稱。

維護雙語內嵌手冊時執行 `python3 scripts/check_help.py`。
