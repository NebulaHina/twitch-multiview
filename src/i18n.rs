use crate::config::normalize_lang;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tracing::{info, warn};

const EMBEDDED_ZH_TW: &str = include_str!("../assets/i18n/zh-TW.json");
const EMBEDDED_JA: &str = include_str!("../assets/i18n/ja.json");
const EMBEDDED_EN: &str = include_str!("../assets/i18n/en.json");

pub const SUPPORTED_LOCALES: [&str; 3] = ["zh-TW", "ja", "en"];

/// 多語系字串管理員（優先讀取磁碟 assets/i18n/*.json，缺檔退回內嵌 zh-TW，缺 key 記錄 warn 並回傳 key 本身）
pub struct I18n {
    lang: String,
    tables: HashMap<String, HashMap<String, String>>,
    warned_missing: Mutex<HashSet<String>>,
    source_dir: Option<PathBuf>,
}

impl I18n {
    /// 載入三語系語言檔、驗證 key 一致性並切換至指定語系
    pub fn load(initial_lang: &str) -> Self {
        let source_dir = locate_i18n_dir();
        let mut tables = HashMap::new();

        for locale in SUPPORTED_LOCALES {
            let map = load_locale_table(source_dir.as_deref(), locale);
            tables.insert(locale.to_string(), map);
        }

        verify_locale_key_parity(&tables);

        let lang = normalize_lang(initial_lang);
        let active = if tables.contains_key(&lang) {
            lang
        } else {
            warn!("找不到語系 '{lang}'，退回預設 zh-TW");
            "zh-TW".to_string()
        };

        info!(
            "i18n 載入完成：語系={}，來源={}",
            active,
            source_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "內嵌預設資源".to_string())
        );

        Self {
            lang: active,
            tables,
            warned_missing: Mutex::new(HashSet::new()),
            source_dir,
        }
    }

    pub fn lang(&self) -> &str {
        &self.lang
    }

    pub fn set_lang(&mut self, next_lang: &str) {
        let normalized = normalize_lang(next_lang);
        if self.tables.contains_key(&normalized) {
            self.lang = normalized;
        } else {
            warn!("嘗試切換至未載入語系 '{next_lang}'，維持 zh-TW");
            self.lang = "zh-TW".to_string();
        }
    }

    #[allow(dead_code)]
    pub fn key_count(&self, locale: &str) -> usize {
        self.tables.get(locale).map(HashMap::len).unwrap_or(0)
    }

    #[allow(dead_code)]
    pub fn source_dir(&self) -> Option<&Path> {
        self.source_dir.as_deref()
    }

    /// 取得目前語系的翻譯字串；若缺 key 則記 warn 一次並回傳 key 本身（不 panic）
    pub fn t(&self, key: &str) -> String {
        if let Some(table) = self.tables.get(&self.lang) {
            if let Some(val) = table.get(key) {
                return val.clone();
            }
        }

        let warn_id = format!("{}:{key}", self.lang);
        if let Ok(mut set) = self.warned_missing.lock() {
            if set.insert(warn_id) {
                warn!("i18n 缺少語系 '{}' 的 key: '{}'", self.lang, key);
            }
        }
        key.to_string()
    }

    /// 取得指定語系的顯示標籤
    pub fn locale_display_name(locale: &str) -> &'static str {
        match locale {
            "ja" => "日本語 (ja)",
            "en" => "English (en)",
            _ => "繁體中文 (zh-TW)",
        }
    }
}

/// 依序在執行檔目錄、專案根目錄與目前工作目錄尋找 assets/i18n
fn locate_i18n_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.join("assets").join("i18n"));
            candidates.push(parent.join("..").join("..").join("assets").join("i18n"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("assets").join("i18n"));
    }
    candidates.push(PathBuf::from(
        r"C:\Users\NebulaHina\Documents\deepseek-harness\default-workspace\twitch-multiview-rs\assets\i18n",
    ));

    candidates
        .into_iter()
        .find(|dir| dir.join("zh-TW.json").is_file())
}

fn load_locale_table(dir: Option<&Path>, locale: &str) -> HashMap<String, String> {
    if let Some(base) = dir {
        let file = base.join(format!("{locale}.json"));
        if file.is_file() {
            match fs::read_to_string(&file) {
                Ok(raw) => match serde_json::from_str::<HashMap<String, String>>(&raw) {
                    Ok(map) => return map,
                    Err(e) => {
                        warn!("解析語系檔 {} 失敗，退回內嵌資源: {e}", file.display());
                    }
                },
                Err(e) => {
                    warn!("讀取語系檔 {} 失敗，退回內嵌資源: {e}", file.display());
                }
            }
        } else {
            warn!("找不到外部語系檔 {}，退回內嵌資源", file.display());
        }
    }

    let embedded = match locale {
        "ja" => EMBEDDED_JA,
        "en" => EMBEDDED_EN,
        _ => EMBEDDED_ZH_TW,
    };

    serde_json::from_str::<HashMap<String, String>>(embedded)
        .or_else(|_| serde_json::from_str::<HashMap<String, String>>(EMBEDDED_ZH_TW))
        .unwrap_or_default()
}

/// 啟動時比對 zh-TW / ja / en 三份語言檔的 key 集合並記錄差異
pub fn verify_locale_key_parity(tables: &HashMap<String, HashMap<String, String>>) -> Vec<String> {
    let mut union_keys: HashSet<&str> = HashSet::new();
    for map in tables.values() {
        for k in map.keys() {
            union_keys.insert(k.as_str());
        }
    }

    let mut diffs = Vec::new();
    for locale in SUPPORTED_LOCALES {
        let Some(map) = tables.get(locale) else {
            let msg = format!("i18n 缺少整份語系表: {locale}");
            warn!("{msg}");
            diffs.push(msg);
            continue;
        };
        let mut missing: Vec<&str> = union_keys
            .iter()
            .copied()
            .filter(|k| !map.contains_key(*k))
            .collect();
        missing.sort_unstable();
        if !missing.is_empty() {
            let msg = format!(
                "i18n 語系 '{}' 缺少 {} 個 key: {}",
                locale,
                missing.len(),
                missing.join(", ")
            );
            warn!("{msg}");
            diffs.push(msg);
        }
    }

    if diffs.is_empty() {
        info!(
            "i18n 語系鍵值一致性檢查通過：zh-TW / ja / en 皆完整包含 {} 個 key",
            union_keys.len()
        );
    }
    diffs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_locales_have_identical_keys() {
        let mut tables = HashMap::new();
        tables.insert(
            "zh-TW".to_string(),
            serde_json::from_str::<HashMap<String, String>>(EMBEDDED_ZH_TW)
                .expect("valid zh-TW.json"),
        );
        tables.insert(
            "ja".to_string(),
            serde_json::from_str::<HashMap<String, String>>(EMBEDDED_JA).expect("valid ja.json"),
        );
        tables.insert(
            "en".to_string(),
            serde_json::from_str::<HashMap<String, String>>(EMBEDDED_EN).expect("valid en.json"),
        );
        let diffs = verify_locale_key_parity(&tables);
        assert!(diffs.is_empty(), "key mismatch: {diffs:?}");
        assert!(tables["zh-TW"].len() >= 80);
    }

    #[test]
    fn missing_key_returns_key_without_panic() {
        let mut tables = HashMap::new();
        let mut ja = HashMap::new();
        ja.insert("app.title".to_string(), "マルチ視聴ツール".to_string());
        tables.insert("ja".to_string(), ja);
        let i18n = I18n {
            lang: "ja".to_string(),
            tables,
            warned_missing: Mutex::new(HashSet::new()),
            source_dir: None,
        };
        assert_eq!(i18n.t("app.title"), "マルチ視聴ツール");
        assert_eq!(i18n.t("nonexistent.key"), "nonexistent.key");
    }
}
