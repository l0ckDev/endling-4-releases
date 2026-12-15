use crate::release::{https, read_text, write_json};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

const LEGACY_FEED: &str = "https://l0ckdev.github.io/endling-4-releases/release.json";
const DEFAULT_FEED: &str = "https://l0ckdev.github.io/endling-4-releases/client-release.json";

#[derive(Default, Deserialize, Serialize)]
pub struct Settings {
    pub feed: Option<String>,
}

impl Settings {
    pub fn load(root: &Path, executable_directory: &Path) -> Result<Self> {
        let feed = if let Some(json) = read_text(&root.join("settings.json"))? {
            serde_json::from_str::<Self>(&json)?.feed
        } else {
            read_text(&executable_directory.join("release-url.txt"))?
        };
        let feed = match feed.as_deref().map(str::trim) {
            None | Some("" | LEGACY_FEED) => DEFAULT_FEED,
            Some(url) => url,
        };
        Ok(Self {
            feed: Some(feed.into()),
        })
    }

    pub fn save(root: &Path, feed: &str) -> Result<Self> {
        let feed = feed.trim();
        https(feed)?;
        let value = Self {
            feed: Some(feed.to_owned()),
        };
        write_json(&root.join("settings.json"), &value)?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn bundled_feed_allows_distribution_and_user_overrides() -> Result<()> {
        let distribution = tempfile::tempdir()?;
        let install = tempfile::tempdir()?;
        assert_eq!(
            Settings::load(install.path(), distribution.path())?
                .feed
                .as_deref(),
            Some(DEFAULT_FEED)
        );
        fs::write(
            distribution.path().join("release-url.txt"),
            " https://example.com/default.json\r\n",
        )?;
        assert_eq!(
            Settings::load(install.path(), distribution.path())?
                .feed
                .as_deref(),
            Some("https://example.com/default.json")
        );
        Settings::save(install.path(), LEGACY_FEED)?;
        assert_eq!(
            Settings::load(install.path(), distribution.path())?.feed.as_deref(),
            Some(DEFAULT_FEED)
        );
        Settings::save(install.path(), " https://example.com/local.json ")?;
        assert!(Settings::save(install.path(), "http://example.com/insecure.json").is_err());
        assert_eq!(
            Settings::load(install.path(), distribution.path())?
                .feed
                .as_deref(),
            Some("https://example.com/local.json")
        );
        Ok(())
    }
}
