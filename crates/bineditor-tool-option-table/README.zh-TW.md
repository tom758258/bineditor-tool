# Option Table JSON

[English](README.md)

這個內部 Rust 函式庫接收 UTF-8 位元組，回傳已驗證的定義或編碼結果。也可透過 Core 安全讀寫檔案，尚未接入試算表、韌體或 Desktop。在工作區根目錄執行 `cargo test --locked -p bineditor-tool-option-table`。

| 種類 | 建議副檔名 | Draft 2020-12 | 合成範例 |
| --- | --- | --- | --- |
| `option_table` | `.bopt.json` | [定義表](schema/table.json) | [Routes](samples/routes.bopt.json)、[缺少 reviews](samples/invalid-table.json) |
| `parse_template` | `.bopt-template.json` | [模板](schema/template.json) | [Stage](samples/stage.bopt-template.json)、[多出 sheet](samples/invalid-template.json) |

兩種格式的 `format_version` 各自從整數 1 起算。呼叫端指定預期種類。請用 `Codec::read` 與 `Codec::write` 交換資料，直接用 Serde 轉換會略過檢查。本地 Schema 定義結構，Rust 另查整數寫法、各層重複鍵、引用、一致性及資源上限。遇到不支援的正整數版本只回報種類與版號。失敗或取消不交付部分結果。

```rust
use bineditor_tool_option_table::{Codec, Document, Kind, Table};

let codec = Codec::default();
let draft = Document::Table(Box::new(Table::new("Stage")));
let bytes = codec.write(&draft, &|| false).unwrap();
let copy = codec.read(&bytes, Kind::OptionTable, &|| false).unwrap();
assert_eq!(draft, copy);
```

## 定義表規則

- 呼叫端提供全表唯一、長度 1～128 UTF-8 位元組的穩定 ID，重新命名或排序時保留。名稱、列號及檔名不能決定身分。除 `layouts` 外，空集合仍須列出。自訂欄分功能或選項層級，`extra` 以欄位 ID 為鍵，缺鍵和空字串意義不同。
- 空間定義邏輯位址單位及每址 1～32 個有效位元。位址與檔案起點採不帶多餘前導零的 64 位元無號十六進位字串，如 `0x0`、`0x8CE7`。來源與目的依索引逐位配對，Bit 0 為最低位。來源位元只能屬於一個生效映射。目的位元須完整覆蓋功能位寬且不重複。規則保留原文及固定位寬字串，只有模式允許小寫 `x`。生效規則不得重疊。
- 有待確認的映射問題和證據時，未知位址、目的順序或位寬可明列 null。解讀位置前先在已驗證資料上檢查 `Feature::mapping_complete`。位寬未知時沒有生效選項。位址未決時可保留已知位寬的獨立規則。文字疑義不影響無關規則。
- 生效選項在 `options`。校對指明欄位、批次及同批證據。新增候選及其內嵌選項只能帶入該批已選的自訂欄。既有現值可由使用者手動填寫。新增功能尚無目標。沒有可靠值時可只記疑義。`Table::resolve` 回傳已驗證副本，採用新增候選會保留證據，僅留原文則移除提案並保留原始證據。既有欄位與基準請在草稿分別修改，驗證通過後才替換目前物件。
- 每個目標欄位只有一個已核對來源，經批次連到來源區。實際欄位保存現值。來源數字用附型別的字串保留寫法。缺值、空字串、未選欄及無基準可區分。證據保存顯示文字、儲存值、快取狀態、顏色及選用的文字片段，片段須能拼回顯示文字。移除鍵保留舊映射，移除選項時另保留規則及仍存在的父項。定義表可含來源文字，分享時請當作敏感資料。
- 每個空間可提供一段含尾的建議排列。位址差須可整除步進。間距須能容納 1～4 個儲存位元組，多位元組須指定 LE 或 BE。有效位元加最低位偏移不得超出容量。建議排列不綁定檔案。

## 模板及限額

相對位置從選區首欄 0 起算，隱藏欄仍占位置。位址、位元、名稱、值及選項各指定一次，說明欄可省略。自訂欄保存標題、層級及選取狀態。每欄可指定進位、顯示值或儲存值及空白處理。只有位址能在同區塊延用。

預設 JSON 上限 8 MiB，含容器共 250,000 個值，根節點算第 1 層，最多 32 層，每個解碼字串或鍵最多 128 KiB。分別限制輸入量、大量小配置、遞迴與長文字。萬用位元比對另以規則位寬累計，最多 33,554,432 次位元比較，限制成對比較的成本，不列舉所有可能值。這些限額不代表程序記憶體用量。呼叫端可提供取消條件，在掃描、輸出與語意檢查時檢查。

## 儲存及復原

每份文件使用一個 `storage::Binding`，整個工作區共用 Core 的 `safe_output::Session`。用 `Reservations` 預留其他已開啟、讀取中及受保護的路徑。任一預留失敗就停止，操作完成前持續保護。每次編輯給予唯一修訂號，保持送出的快照不變。完成後將目前修訂號傳給 `modified` 判斷是否仍有未存修改。

- 從 `Binding::new` 或 `Binding::open` 開始，依序呼叫 `prepare` 和 `run`。檔案讀取沿用預設編碼器限額。`Destination::New` 要求目標不存在，`Current` 須符合載入版本，`Replace` 要求明確同意覆寫相容的目標。每次覆寫模板時，在確認回呼內比較原有與擬寫入的欄位和規則。拒絕或丟棄要求不會寫檔。
- 使用該次要求的取消控制來停止失效工作。開始提交後須等待結果。Core 在目的目錄建立暫存檔並核對位元組。函式庫解碼比對暫存內容，提交後重開正式路徑。最後檢查與系統替換之間仍可能有外部寫入。
- 以 `Outcome.status` 判斷儲存狀態，透過 `disk` 查明細。只有 `Saved` 和 `SavedWithCleanupWarning` 更新已存修訂。失敗時也要檢查清理結果及保留路徑。若為 `Unknown` 或 `WrittenPending`，保留報告和編輯，使用唯讀 `recheck` 或另存新名稱。重新核對相符也不會消除目錄同步錯誤或移除復原紀錄。
- 用 `Session::inspect_bounded` 和 `storage::Candidate::inspect` 只檢查指定目標。只有完整、身分已確認且通過驗證的輸出可複製到未使用的名稱。原件及識別紀錄保留。轉換預覽的 `copy_preview` 須帶入同一次讀取取得的來源版本，提交前會再次核對。正式讀取器僅接受第 1 版。
