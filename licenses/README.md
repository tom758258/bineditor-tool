# Embedded demonstration fonts

The application code is MIT-licensed; the two embedded font subsets are licensed
under SIL Open Font License 1.1. Their upstream license texts are in this directory
(trailing whitespace normalized; wording unchanged). The modified font families are renamed so they are not presented
as the original fonts. No system-font installation or runtime file access is required.

| File in `apps/desktop/assets/` | Original font and pinned source | License |
| --- | --- | --- |
| `BinEditorDemoSansTC-Regular.ttf` | [Noto Sans TC, version 2.004-H2](https://github.com/google/fonts/blob/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/notosanstc/NotoSansTC%5Bwght%5D.ttf) | [OFL](NotoSansTC-OFL.txt) |
| `BinEditorDemoMono-Regular.ttf` | [JetBrains Mono Regular, version 2.304](https://github.com/JetBrains/JetBrainsMono/blob/cd5227bd1f61dff3bbd6c814ceaf7ffd95e947d9/fonts/ttf/JetBrainsMono-Regular.ttf) | [OFL](JetBrainsMono-OFL.txt) |

The Noto Sans TC variable font was instantiated at weight 400 and subset to
printable ASCII (U+0020–U+007E) plus the Traditional Chinese characters and
fullwidth punctuation used in the phase-0 UI. JetBrains Mono Regular was subset to printable ASCII. Both
subsets were made with FontTools 4.61.1 and given distinct family names
(`BinEditor Demo Sans TC` and `BinEditor Demo Mono`). The UI subset covers the
demonstration only, not arbitrary Chinese filenames or the future full
editor; later phases must extend the licensed coverage for their actual text.

上述兩份內嵌字型為依 SIL OFL 1.1 授權修改、重新命名的示範子集，原始授權
文字與固定來源見表。介面字型限階段 0 的繁體中文字、全形標點與可列印 ASCII；
資料字型限可列印 ASCII。後續加入檔案名稱或其他內容時，須擴充實際字元覆蓋，
不可將本示範子集當成完整中文字庫。
