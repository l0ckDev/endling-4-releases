use crate::{installer::Installer, release::Release};
use anyhow::Result;

/// The panel needs only these two strings, not a second copy of the pack's file list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Version {
    pub pack: String,
    pub minecraft: String,
}

impl From<&Release> for Version {
    fn from(release: &Release) -> Self {
        Self {
            pack: release.version.clone(),
            minecraft: release.minecraft.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum Local {
    #[default]
    Missing,
    Installed(Version),
    // Files may already have changed. The previous installed.json is no longer reliable.
    Incomplete(Version),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum Feed {
    #[default]
    Checking,
    Published(Version),
    Unavailable,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Versions {
    pub local: Local,
    pub feed: Feed,
}

impl Versions {
    pub fn read_local(installer: &Installer) -> Result<Self> {
        let local = if let Some(pending) = installer.pending()? {
            Local::Incomplete(Version::from(&pending))
        } else if let Some(installed) = installer.installed()? {
            Local::Installed(Version::from(&installed))
        } else {
            Local::Missing
        };
        Ok(Self {
            local,
            feed: Feed::Checking,
        })
    }

    pub fn ready(release: &Release, cached: bool) -> Self {
        Self {
            local: Local::Installed(release.into()),
            feed: if cached {
                Feed::Unavailable
            } else {
                Feed::Published(release.into())
            },
        }
    }

    pub fn minecraft(&self) -> &str {
        match (&self.local, &self.feed) {
            (Local::Installed(v) | Local::Incomplete(v), _) | (_, Feed::Published(v)) => {
                &v.minecraft
            }
            _ => "1.21.1",
        }
    }

    pub fn up_to_date(&self) -> bool {
        matches!((&self.local, &self.feed),
            (Local::Installed(local), Feed::Published(latest)) if local == latest)
    }

    pub fn target(&self, failed: bool) -> Option<(&'static str, &str)> {
        if let Local::Incomplete(target) = &self.local {
            return Some(("Update target", &target.pack));
        }
        let Feed::Published(latest) = &self.feed else {
            return None;
        };
        if self.up_to_date() {
            return None;
        }
        let label = match self.local {
            Local::Missing if !failed => "Installing",
            Local::Missing => "Installation target",
            _ => "Latest available",
        };
        Some((label, &latest.pack))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::{PackFile, write_json};

    fn release(version: &str) -> Release {
        Release {
            schema: 1,
            version: version.into(),
            minecraft: "1.21.1".into(),
            neoforge: "21.1.268".into(),
            server: None,
            files: vec![PackFile {
                path: "mods/example.jar".into(),
                url: "https://example.org/mod".into(),
                sha256: "a".repeat(64),
                size: 1,
            }],
        }
    }

    #[test]
    fn display_does_not_confuse_a_download_with_an_installation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let installer = Installer::new(dir.path().into());
        let (old, next) = (release("4.0-beta.9"), release("4.0-beta.10"));
        let mut versions = Versions::read_local(&installer)?;
        assert_eq!(versions.local, Local::Missing);
        assert_eq!(versions.target(false), None);
        versions.feed = Feed::Published((&next).into());
        assert_eq!(versions.target(false), Some(("Installing", "4.0-beta.10")));
        assert_eq!(
            versions.target(true),
            Some(("Installation target", "4.0-beta.10"))
        );
        write_json(&dir.path().join("installed.json"), &old)?;
        versions = Versions::read_local(&installer)?;
        assert_eq!(versions.local, Local::Installed((&old).into()));
        assert!(!versions.up_to_date());
        versions.feed = Feed::Published((&next).into());
        assert_eq!(
            versions.target(false),
            Some(("Latest available", "4.0-beta.10"))
        );
        assert!(!versions.up_to_date());
        write_json(&dir.path().join("pending.json"), &next)?;
        let incomplete = Versions::read_local(&installer)?;
        assert_eq!(incomplete.local, Local::Incomplete((&next).into()));
        assert_eq!(
            incomplete.target(true),
            Some(("Update target", "4.0-beta.10"))
        );
        assert!(!incomplete.up_to_date());
        let installed = Versions::ready(&next, false);
        assert_eq!(installed.local, Local::Installed((&next).into()));
        assert!(installed.up_to_date());
        assert_eq!(installed.target(false), None);
        Ok(())
    }

    #[test]
    fn only_a_successful_check_can_confirm_the_installed_version() {
        let local = release("4.0-beta.9");
        let cached = Versions::ready(&local, true);
        assert_eq!(cached.local, Local::Installed((&local).into()));
        assert_eq!(cached.feed, Feed::Unavailable);
        assert!(!cached.up_to_date());
        assert!(cached.target(false).is_none());
        let checked = Versions::ready(&local, false);
        assert_eq!(checked.local, cached.local);
        assert!(checked.up_to_date());
        assert!(checked.target(false).is_none());
    }
}
