mod profiles;
#[cfg(test)]
mod tests;

use crate::capture::video::VideoCaptureHints;
use crate::config::{AppConfig, VideoPlatformConfig};

pub const GENERIC_PLATFORM_KEY: &str = "generic";
pub const UNKNOWN_PLATFORM_KEY: &str = "unknown";

#[derive(Debug, Clone)]
pub struct PlatformRegistry {
    entries: Vec<PlatformEntry>,
}

#[derive(Debug, Clone)]
struct PlatformEntry {
    key: String,
    keywords: Vec<String>,
    hints: VideoCaptureHints,
}

impl PlatformRegistry {
    pub fn from_platforms(platforms: &[VideoPlatformConfig]) -> Self {
        let mut entries: Vec<PlatformEntry> = Vec::new();
        for platform in platforms {
            let key = normalize_platform_key(&platform.name);
            if key.is_empty()
                || key == UNKNOWN_PLATFORM_KEY
                || entries.iter().any(|entry| entry.key == key)
            {
                continue;
            }
            let keywords = normalize_keywords(&platform.url_keywords);
            if keywords.is_empty() {
                continue;
            }
            let mut hints = profiles::builtin_hints(&key).unwrap_or_default();
            hints.platform_key = key.clone();
            hints.detect_only = platform.is_detect_only();
            entries.push(PlatformEntry {
                key,
                keywords,
                hints,
            });
        }
        Self { entries }
    }

    pub fn from_app_config(config: &AppConfig) -> Self {
        Self::from_platforms(&config.video_platforms)
    }

    pub fn platform_key_for(&self, url: &str) -> Option<String> {
        self.match_entry(url)
            .map(|entry| entry.key.clone())
            .or_else(|| is_generic_media_url(url).then(|| GENERIC_PLATFORM_KEY.to_string()))
    }

    pub fn platform_key_or_unknown(&self, url: &str) -> String {
        self.platform_key_for(url)
            .unwrap_or_else(|| UNKNOWN_PLATFORM_KEY.to_string())
    }

    pub fn has_platform(&self, key: &str) -> bool {
        self.entries.iter().any(|entry| entry.key == key)
    }

    pub fn hints_for(&self, url: &str) -> VideoCaptureHints {
        if let Some(entry) = self.match_entry(url) {
            return entry.hints.clone();
        }
        let platform_key = if is_generic_media_url(url) {
            GENERIC_PLATFORM_KEY
        } else {
            UNKNOWN_PLATFORM_KEY
        };
        VideoCaptureHints {
            platform_key: platform_key.to_string(),
            ..Default::default()
        }
    }

    fn match_entry(&self, url: &str) -> Option<&PlatformEntry> {
        let url = url.to_lowercase();
        self.entries
            .iter()
            .find(|entry| entry.keywords.iter().any(|keyword| url.contains(keyword)))
    }
}

fn normalize_platform_key(name: &str) -> String {
    name.trim().to_lowercase()
}

fn normalize_keywords(keywords: &[String]) -> Vec<String> {
    let mut normalized = Vec::new();
    for keyword in keywords {
        let keyword = keyword.trim().to_lowercase();
        if keyword.is_empty() || normalized.contains(&keyword) {
            continue;
        }
        normalized.push(keyword);
    }
    normalized
}

fn is_generic_media_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let path = parsed.path().to_ascii_lowercase();
    [".mp4", ".m3u8", ".mpd"]
        .iter()
        .any(|extension| path.ends_with(extension))
}
