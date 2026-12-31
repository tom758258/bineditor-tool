//! A frame uses one language. Only retained messages need both renderings.
//! The formatter runs on metadata, never on a document or clipboard buffer.
use bineditor_tool_core::{Error, HexErrorKind};
// Select the entire format string before interpolation. Arguments may
// themselves depend on the frame language (units, labels, error details).
macro_rules! tr {
    ($lang:expr, $zh:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $lang == crate::i18n::Lang::Zh && !$zh.is_empty() {
            format!($zh $(, $arg)*)
        } else {
            format!($en $(, $arg)*)
        }
    };
}

macro_rules! msg {
    ($lang:ident, $($tokens:tt)*) => {
        crate::i18n::Message::new(|$lang| tr!($lang, $($tokens)*))
    };
    ($zh:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        crate::i18n::Message::new(|language| tr!(language, $zh, $en $(, $arg)*))
    };
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Default)]
pub(crate) enum Lang {
    Zh,
    #[default]
    En,
}
#[derive(Debug, Copy, Clone, PartialEq, Eq, Default)]
pub(crate) enum Preference {
    #[default]
    System,
    Fixed(Lang),
}
impl Preference {
    pub fn resolve(self, system: Lang) -> Lang {
        match self {
            Self::System => system,
            Self::Fixed(lang) => lang,
        }
    }
}
impl Lang {
    pub fn detect(locale: Option<&str>) -> Self {
        let tag = locale
            .unwrap_or_default()
            .split(['.', '@'])
            .next()
            .unwrap_or_default();
        let mut parts = tag.split(['-', '_']);
        if parts.next().is_some_and(|s| s.eq_ignore_ascii_case("zh"))
            && parts
                .all(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            Self::Zh
        } else {
            Self::En
        }
    }
    pub const fn text(self, zh: &'static str, en: &'static str) -> &'static str {
        match self {
            Self::Zh if !zh.is_empty() => zh,
            _ => en,
        }
    }
    pub fn match_unit(self, n: u64) -> &'static str {
        self.text("筆", if n == 1 { "match" } else { "matches" })
    }
    pub fn bytes(self, n: u64) -> &'static str {
        match self {
            Self::Zh => "位元組",
            Self::En if n == 1 => "Byte",
            Self::En => "Bytes",
        }
    }
    pub fn error(self, e: &Error) -> String {
        use Error::*;
        match e {
            Hex { line, reason } => {
                let why = match reason {
                    HexErrorKind::MissingColon => "缺少冒號",
                    HexErrorKind::InvalidRecordLength => "記錄長度無效",
                    HexErrorKind::NonHexDigit => "含非十六進位字元",
                    HexErrorKind::LengthMismatch => "宣告長度不符",
                    HexErrorKind::ChecksumMismatch => "校驗碼錯誤",
                    HexErrorKind::RecordTooLong => "記錄過長",
                    HexErrorKind::EmptyDataRecord => "資料記錄為空",
                    HexErrorKind::AddressOutOfRange => "資料位址超過 32 位元範圍",
                    HexErrorKind::InvalidRecordFields => "記錄欄位無效",
                    HexErrorKind::UnknownRecordType => "未知記錄類型",
                    HexErrorKind::RecordAfterEof => "EOF 後仍有記錄",
                    HexErrorKind::MissingEof => "缺少 EOF",
                };
                if self == Self::Zh {
                    format!("第 {line} 行的 Intel HEX {why}")
                } else {
                    format!("Intel HEX line {line}: {reason}")
                }
            }
            Conflict {
                address,
                first_line,
                second_line,
            } => tr!(
                self,
                "Intel HEX 位址 0x{address:X} 衝突，行號 {first_line}、{second_line}",
                "Intel HEX conflict at 0x{address:X}: lines {first_line} and {second_line}"
            ),
            SourceChanged => self
                .text("來源已變更，請重新選取", "Source changed. Select it again.")
                .into(),
            SourceCheck(_) if e.is_non_regular_source() => self
                .text(
                    "來源並非一般檔案，請重新選取後再查驗",
                    "Cannot verify source: not a regular file. Select another file.",
                )
                .into(),
            SourceCheck(source) => tr!(
                self,
                "無法查驗來源，請重新選取（系統：{source}）",
                "Cannot verify source. Select it again. OS: {source}"
            ),
            StaleEdit => self
                .text(
                    "目標或歷史已變更，請重新預覽",
                    "Target or history changed. Preview again.",
                )
                .into(),
            HexShiftOverflow { last, shift } => tr!(
                self,
                "位移 {shift} 位元組後檔尾 0x{last:X} 超出 0xFFFFFFFF",
                "Shifted last address 0x{last:X} exceeds 0xFFFFFFFF (shift {shift} B)"
            ),
            OutOfBounds { requested, bounds } => {
                let range = |r: &bineditor_tool_core::ByteRange| {
                    if r.is_empty() {
                        format!("0x{:X} (0 B)", r.start())
                    } else {
                        format!("0x{:X}–0x{:X}", r.start(), r.end() - 1)
                    }
                };
                let missing = requested.end().saturating_sub(bounds.end())
                    + bounds.start().saturating_sub(requested.start());
                tr!(
                    self,
                    "要求 {} 超出範圍 {}，差 {missing} 位元組",
                    "Requested {} out of bounds {}, missing {missing} B",
                    range(requested),
                    range(bounds)
                )
            }
            Io { .. } if e.is_non_regular_source() => self
                .text(
                    "來源並非一般檔案，請重新選取",
                    "Source is not a regular file. Select another file.",
                )
                .into(),
            Io { operation, source } => {
                let zh = match *operation {
                    "resolve path" => "解析路徑",
                    "open source" => "開啟來源",
                    "identify source" => "辨識來源",
                    "resolve source" => "解析來源",
                    "read Intel HEX" => "讀取 Intel HEX",
                    "read bytes" => "讀取資料",
                    "seek page" => "定位分頁",
                    "seek sequential" => "定位資料",
                    "start preview" => "啟動預覽",
                    "start document creation" => "啟動文件建立",
                    "start edit preparation" => "啟動編輯準備",
                    "work in progress" => {
                        return self
                            .text(
                                "工作進行中，請稍後再試",
                                "Work in progress. Retry when complete.",
                            )
                            .into();
                    }
                    "edit worker ended unexpectedly" => {
                        return self
                            .text("編輯工作異常結束", "Edit worker ended unexpectedly")
                            .into();
                    }
                    "publish clipboard" => {
                        return self
                            .text(
                                "剪貼簿寫入結果不明",
                                "Clipboard write failed or outcome unknown",
                            )
                            .into();
                    }
                    _ => "輸入輸出",
                };
                tr!(self, "{zh}失敗（系統：{source}）", "{operation}: {source}")
            }
            IncompleteRead { expected, actual } => tr!(
                self,
                "讀取不完整，預期 {expected} 位元組，實際 {actual} 位元組",
                "Incomplete read: expected {expected} B, got {actual} B"
            ),
            ResourceLimit { requested, limit } => tr!(
                self,
                "超過容量上限：要求 {requested} 位元組，上限 {limit} 位元組",
                "Resource budget exceeded: {requested} > {limit} B"
            ),
            Allocation { requested } => tr!(
                self,
                "無法配置 {requested} 位元組記憶體",
                "Cannot allocate {requested} B"
            ),
            EmptySource => self.text("來源沒有資料", "Empty source").into(),
            UndefinedBytes => self.text("選區含未定義資料", "Cannot copy gaps").into(),
            FormatRequired => self
                .text("請指定來源格式", "Choose the source format")
                .into(),
            InvalidRange => self.text("位元組範圍無效", "Invalid byte range").into(),
            Overflow => self
                .text("位址或長度溢位", "Address or length overflow")
                .into(),
            Cancelled => self.text("已取消", "Operation cancelled").into(),
            EditUnavailable => self
                .text("無法編輯此文件", "Editing unavailable for this document")
                .into(),
            NoHistory => self
                .text("無可用歷史", "No matching history operation")
                .into(),
            InvalidPattern => self
                .text("請輸入完整 HEX 位元組", "Expected complete HEX bytes")
                .into(),
        }
    }
}
#[derive(Default, Clone, Debug, Eq, PartialEq)]
pub(crate) struct Message {
    pub zh: String,
    pub en: String,
}
impl Message {
    pub fn new(f: impl Fn(Lang) -> String) -> Self {
        Self {
            zh: f(Lang::Zh),
            en: f(Lang::En),
        }
    }
    pub fn get(&self, lang: Lang) -> &str {
        if lang == Lang::Zh && !self.zh.is_empty() {
            &self.zh
        } else {
            &self.en
        }
    }
    pub fn error(e: &Error) -> Self {
        Self::new(|lang| lang.error(e))
    }
}
impl From<&str> for Message {
    fn from(s: &str) -> Self {
        Self::new(|_| s.to_owned())
    }
}
impl From<(&str, &str)> for Message {
    fn from((zh, en): (&str, &str)) -> Self {
        Self {
            zh: zh.into(),
            en: en.into(),
        }
    }
}
impl From<String> for Message {
    fn from(en: String) -> Self {
        Self { zh: en.clone(), en }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn language_system_and_override() {
        for tag in [
            "zh",
            "zh-TW",
            "zh_Hant_TW",
            "zh-Hans-CN",
            "ZH_hk.UTF-8",
            "zh_CN@custom",
        ] {
            assert_eq!(Lang::detect(Some(tag)), Lang::Zh);
        }
        for tag in [
            "en-US", "ja_JP", "C", "POSIX", "", "zhx", "en-zh", "zh--HK", "zh/US",
        ] {
            assert_eq!(Lang::detect(Some(tag)), Lang::En);
        }
        assert_eq!(Lang::detect(None), Lang::En);
        for system in [Lang::Zh, Lang::En] {
            assert_eq!(Preference::System.resolve(system), system);
            for fixed in [Lang::Zh, Lang::En] {
                assert_eq!(Preference::Fixed(fixed).resolve(system), fixed);
            }
        }
    }
    #[test]
    fn language_missing_translation_falls_back_as_a_unit() {
        let a = 12;
        let b = 7;
        let missing = tr!(Lang::Zh, "", "Expected {a} B, got {b} B");
        assert_eq!(missing, "Expected 12 B, got 7 B");
        assert_eq!(
            Lang::Zh.error(&Error::Hex {
                line: 2,
                reason: HexErrorKind::ChecksumMismatch
            }),
            "第 2 行的 Intel HEX 校驗碼錯誤"
        );
    }
}
