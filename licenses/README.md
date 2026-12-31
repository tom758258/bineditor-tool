# Embedded fonts

The application code is MIT-licensed; the two embedded font subsets are licensed
under SIL Open Font License 1.1. Their upstream license texts are in this directory
(trailing whitespace normalized; wording unchanged). The modified font families are renamed so they are not presented
as the original fonts. No system-font installation or runtime file access is required.

| File in `apps/desktop/assets/` | Original font and pinned source | License |
| --- | --- | --- |
| `BinEditorDemoSansTC-Regular.ttf` | [Noto Sans TC, version 2.004-H2](https://github.com/google/fonts/blob/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/notosanstc/NotoSansTC%5Bwght%5D.ttf) | [OFL](NotoSansTC-OFL.txt) |
| `BinEditorDemoMono-Regular.ttf` | [JetBrains Mono Regular, version 2.304](https://github.com/JetBrains/JetBrainsMono/blob/cd5227bd1f61dff3bbd6c814ceaf7ffd95e947d9/fonts/ttf/JetBrainsMono-Regular.ttf) | [OFL](JetBrainsMono-OFL.txt) |

The Noto Sans TC variable font is instantiated at weight 400 and subset with
FontTools 4.61.1 to printable ASCII, English and Traditional Chinese UI text, language selection, file import, search, comparison and clipboard labels, punctuation (including
the gap/pending markers, preview and range/error labels), and representative Traditional Chinese filenames.
The family is renamed `BinEditor UI Sans TC`. JetBrains Mono Regular retains
its original renamed printable ASCII subset, `BinEditor Demo Mono`. Fixed-width
ASCII data uses this font first; symbols and additional path characters use the
UI subset and eframe's native system-font fallback. Arbitrary characters need
an appropriate system font; there is no guarantee every Unicode glyph is installed.

上述兩份內嵌字型為依 SIL OFL 1.1 授權修改、重新命名的子集，固定來源及授權見表。
Noto Sans TC 採 400 字重，涵蓋可列印 ASCII、中英文介面、語言選項、檔案匯入、搜尋、比較與剪貼簿標籤、空缺與等待標記、預覽及範圍／錯誤提示與
代表性繁中檔名。JetBrains Mono 保留 ASCII 等寬子集。其他路徑字元由 eframe
原生系統字型回退，須在系統安裝適當字型，不保證所有 Unicode 字元皆可呈現。

The inspector, array and checksum labels add 具, 端, 陣, 低, 就, 緒, 載 and 逐 from Noto Sans CJK TC Regular
2.004 (Adobe 2014–2021, same [OFL](NotoSansTC-OFL.txt)), converted to quadratic
outlines with FontTools in the renamed UI subset.
檢視器、陣列和校驗標籤所需的「具、端、陣、低、就、緒、載、逐」取自同授權的 Noto Sans CJK TC Regular 2.004，
經 FontTools 轉為二次曲線，加入已重新命名的介面字型。

Window state labels add 主人但判受壞安態損攜旗暫替步狀被護 from the same Noto Sans CJK TC Regular 2.004 source and conversion.
視窗狀態標籤沿用上列字型來源、授權及轉換方式。

## Desktop JSON

The desktop uses serde_json 1.0.157 with itoa 1.0.19 and zmij 1.0.23 under the
[MIT terms](JSON-MIT.txt) distributed with all three crates.
桌面程式的 JSON 讀寫使用上述三個套件，均採 MIT 授權。

Appearance and editor preference labels add 介偏右各否好密寬左所操是級緊觀距面題鬆警？ from Noto Sans CJK TC Regular 2.004, using the same quadratic outline conversion and OFL terms. Toolbar icons are original vector paths in application code and are covered by the project MIT license.
外觀與編輯偏好新增字元取自同一 Noto Sans CJK TC Regular 2.004，沿用既有轉換與 OFL 授權；工具列圖示為程式內原創向量圖形，採專案 MIT 授權。

File defaults and grid preference labels add 兩只止證間隔業洞白 from the same Noto Sans CJK TC Regular 2.004 source with the existing quadratic outline conversion and OFL terms.
檔案預設及格線標籤沿用同一字型來源、轉換與 OFL 授權。

Recent-file and drag-and-drop labels add 多從恢拖接放斷書管紀納能近 from the same Noto Sans CJK TC Regular 2.004 source and conversion under OFL terms.
最近清單及拖放新增字元沿用同一字型來源、轉換與 OFL 授權。

Bookmark labels add 循早植環轉階 from the same Noto Sans CJK TC Regular 2.004 source and conversion under OFL terms.
書籤標籤沿用同一字型來源、轉換與 OFL 授權。

## Offline manual

The manual renderer uses pulldown-cmark 0.13.6 ([MIT](PulldownCmark-MIT.txt))
and the existing image decoder's PNG feature (image 0.25.10, [MIT](Image-MIT.txt)).
Canonical guide text, synthetic diagrams and the About PNG are included as
local project assets. The UI font additionally covers the guide's Traditional
Chinese characters from [Noto Sans CJK TC Regular 2.004](https://github.com/notofonts/noto-cjk/blob/Sans2.004/Sans/OTF/TraditionalChinese/NotoSansCJKtc-Regular.otf),
with the same OFL and quadratic conversion as the existing subset.

離線手冊使用上述 Markdown 與 PNG 套件，授權同上。說明文字、示意圖及關於圖示
內嵌於程式。手冊繁中字元沿用原有字型來源、授權及轉換方式。
Desktop directly links [egui/eframe](Egui-MIT.txt) and the additional direct
[desktop component notices](Desktop-direct.txt); actual component versions
are available from the offline About window.
桌面程式直接使用的 egui／eframe 與其他元件授權聲明可在上列檔案及離線關於視窗查閱。

Menu wording and the updated manual add 忽、性、勿、產、練、習 from the same
Noto Sans CJK TC Regular 2.004 source and quadratic conversion under OFL.
選單及手冊補入上述字元，沿用既有字型來源與授權。
