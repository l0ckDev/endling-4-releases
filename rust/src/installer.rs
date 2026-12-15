use crate::{
    Cancellation,
    release::{
        PackFile, Release, bundled_core, copy_atomic, matches_file, pack_target, read_text,
        reject_links, write_json,
    },
};
use anyhow::{Result, ensure};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

const IRIS_OPTIONS: &str = "config/iris.properties";
const LEGACY_IRIS_DEFAULTS: &str = "config/defaultoptions/extra/config/iris.properties";

#[derive(Clone, Copy)]
pub enum Progress {
    Checking { done: usize, total: usize },
    Applying,
    Recovered,
}

pub struct Installer {
    root: PathBuf,
    pub game: PathBuf,
}

impl Installer {
    pub fn new(root: PathBuf) -> Self {
        let mut legacy = root.clone();
        legacy.extend(["prism", "instances", "endling-4", "minecraft"]);
        let mut game = root.join("game");
        if legacy.is_dir() && !game.is_dir() {
            game = legacy;
        }
        Self { root, game }
    }

    pub fn installed(&self) -> Result<Option<Release>> {
        read_text(&self.root.join("installed.json"))?
            .map(|json| Release::parse(&json))
            .transpose()
    }

    pub fn has_pending(&self) -> bool {
        self.root.join("pending.json").exists()
    }

    pub fn pending(&self) -> Result<Option<Release>> {
        read_text(&self.root.join("pending.json"))?
            .map(|json| Release::parse(&json))
            .transpose()
    }

    pub fn apply(
        &self,
        next: Release,
        mut download: impl FnMut(&PackFile, &Path) -> Result<()>,
        mut game_running: impl FnMut() -> bool,
        mut report: impl FnMut(Progress),
        cancel: &Cancellation,
    ) -> Result<Release> {
        cancel.check()?;
        ensure!(!game_running(), "Close Minecraft before updating Endling.");
        reject_links(&self.root)?;
        reject_links(&self.game)?;
        reject_links(&self.root.join("downloads"))?;
        let mut work = InstallWork {
            download: &mut download,
            game_running: &mut game_running,
            report: &mut report,
            cancel,
        };
        if let Some(pending) = self.pending()? {
            self.install(&pending, &mut work)?;
            (work.report)(Progress::Recovered);
        }
        if let Some(current) = self.installed()? {
            if current.version == next.version {
                ensure!(
                    current == next,
                    "A published release changed without a new version."
                );
                let mut complete = true;
                for file in &current.files {
                    if file.path.eq_ignore_ascii_case(IRIS_OPTIONS) {
                        continue;
                    }
                    let present = pack_target(&self.game, &file.path)?.is_file();
                    if present == file.path.eq_ignore_ascii_case(LEGACY_IRIS_DEFAULTS) {
                        complete = false;
                        break;
                    }
                }
                if complete {
                    self.seed_iris_options(&current)?;
                    return Ok(current);
                }
            }
        }
        self.install(&next, &mut work)?;
        Ok(next)
    }

    fn install(&self, next: &Release, work: &mut InstallWork<'_>) -> Result<()> {
        let previous = self.installed()?;
        let previous_files: HashMap<_, _> = previous
            .iter()
            .flat_map(|release| &release.files)
            .map(|file| (file.path.to_lowercase(), file))
            .collect();
        let paths: HashSet<_> = next
            .files
            .iter()
            .filter(|file| !legacy_shader_defaults(&file.path))
            .map(|file| file.path.to_lowercase())
            .collect();
        let total = next.files.len();
        for (done, file) in next.files.iter().enumerate() {
            work.cancel.check()?;
            if done % 16 == 0 {
                work.ensure_idle()?;
            }
            (work.report)(Progress::Checking { done, total });
            if legacy_shader_defaults(&file.path) {
                continue;
            }
            let target = pack_target(&self.game, &file.path)?;
            if player_shader_edit(
                &target, &file.path, previous_files.get(&file.path.to_lowercase()).copied(),
            )? {
                continue;
            }
            if !matches_file(&target, file)? {
                let staged = self.cache_path(file);
                if !matches_file(&staged, file)? {
                    (work.download)(file, &staged)?;
                }
                ensure!(
                    matches_file(&staged, file)?,
                    "A staged file did not verify: {}",
                    file.path
                );
            }
        }

        work.ensure_idle()?;
        let pending = self.root.join("pending.json");
        write_json(&pending, next)?;
        (work.report)(Progress::Applying);

        for (index, file) in next.files.iter().enumerate() {
            work.cancel.check()?;
            if index % 16 == 0 {
                work.ensure_idle()?;
            }
            if legacy_shader_defaults(&file.path) {
                continue;
            }
            let target = pack_target(&self.game, &file.path)?;
            if player_shader_edit(
                &target, &file.path, previous_files.get(&file.path.to_lowercase()).copied(),
            )? {
                continue;
            }
            if matches_file(&target, file)? {
                continue;
            }
            let staged = self.cache_path(file);
            ensure!(
                matches_file(&staged, file)?,
                "A staged file changed: {}",
                file.path
            );
            if target.is_file() {
                copy_atomic(&target, &self.backup_path(&file.path)?)?;
            }
            copy_atomic(&staged, &target)?;
        }
        if let Some(previous) = previous {
            let core_manages_resources = bundled_core(&self.game, next)?.is_some();
            for file in previous
                .files
                .iter()
                .filter(|file| !paths.contains(&file.path.to_lowercase()))
            {
                work.ensure_idle()?;
                if file.path.eq_ignore_ascii_case(IRIS_OPTIONS) {
                    continue;
                }
                // Core hides stock packs and preserves an entire pack if the player edited any entry.
                if core_manages_resources && legacy_resource(&file.path) {
                    continue;
                }
                let target = pack_target(&self.game, &file.path)?;
                if !target.is_file() {
                    continue;
                }
                if player_shader_edit(&target, &file.path, Some(file))? {
                    continue;
                }
                if matches_file(&target, file)? {
                    fs::remove_file(&target)?;
                } else {
                    let backup = self.backup_path(&file.path)?;
                    fs::create_dir_all(backup.parent().unwrap())?;
                    fs::rename(&target, backup)?;
                }
            }
        }
        work.ensure_idle()?;
        self.seed_iris_options(next)?;
        write_json(&self.root.join("installed.json"), next)?;
        fs::remove_file(pending)?;
        for file in &next.files {
            let staged = self.cache_path(file);
            if reject_links(&staged).is_ok() {
                let _ = fs::remove_file(staged);
            }
        }
        Ok(())
    }

    fn seed_iris_options(&self, release: &Release) -> Result<()> {
        if !release.files.iter().any(|file| file.path.to_lowercase().starts_with("mods/iris-")) {
            return Ok(());
        }
        let target = pack_target(&self.game, IRIS_OPTIONS)?;
        if target.is_file() {
            return Ok(());
        }
        let directory = target.parent().unwrap();
        fs::create_dir_all(directory)?;
        let mut defaults = tempfile::NamedTempFile::new_in(directory)?;
        defaults.write_all(b"enableShaders=false\n")?;
        match defaults.persist_noclobber(target) {
            Ok(_) => Ok(()),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error.error.into()),
        }
    }

    fn cache_path(&self, file: &PackFile) -> PathBuf {
        self.root
            .join("downloads")
            .join(format!("{}.bin", file.sha256))
    }

    fn backup_path(&self, path: &str) -> Result<PathBuf> {
        let parent = self.root.join("previous-files");
        reject_links(&parent)?;
        fs::create_dir_all(&parent)?;
        let batch = tempfile::tempdir_in(parent)?.keep();
        pack_target(&batch, path)
    }
}

fn legacy_shader_defaults(path: &str) -> bool {
    path.eq_ignore_ascii_case(IRIS_OPTIONS) || path.eq_ignore_ascii_case(LEGACY_IRIS_DEFAULTS)
}

fn player_shader_edit(target: &Path, path: &str, previous: Option<&PackFile>) -> Result<bool> {
    let path = path.to_lowercase();
    if !(path.starts_with("shaderpacks/") && path.ends_with(".txt")
        || path == "config/euphoria_patcher/settings.toml") || !target.is_file() {
        return Ok(false);
    }
    Ok(match previous {
        Some(file) => !matches_file(target, file)?,
        None => true,
    })
}

fn legacy_resource(path: &str) -> bool {
    path == "config/fml.toml"
        || include_str!("../../tools/bundled-resources.txt")
            .lines()
            .any(|rule| {
                if rule.ends_with('/') {
                    path.starts_with(rule)
                } else {
                    path == rule
                }
            })
}

type Download<'a> = dyn FnMut(&PackFile, &Path) -> Result<()> + 'a;

struct InstallWork<'a> {
    download: &'a mut Download<'a>,
    game_running: &'a mut dyn FnMut() -> bool,
    report: &'a mut dyn FnMut(Progress),
    cancel: &'a Cancellation,
}

impl InstallWork<'_> {
    fn ensure_idle(&mut self) -> Result<()> {
        self.cancel.check()?;
        ensure!(
            !(self.game_running)(),
            "Endling will resume after Minecraft closes."
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::write_atomic;
    use sha2::{Digest, Sha256};
    use std::io::Write;

    fn fixture(version: &str, files: &[(&str, &[u8])]) -> Release {
        Release {
            schema: 1,
            version: version.into(),
            minecraft: "1.21.1".into(),
            neoforge: "21.1.268".into(),
            server: None,
            files: files
                .iter()
                .map(|(path, bytes)| PackFile {
                    path: (*path).into(),
                    url: "https://example.com/mod".into(),
                    sha256: format!("{:x}", Sha256::digest(bytes)),
                    size: bytes.len() as u64,
                })
                .collect(),
        }
    }

    fn put(path: &Path, bytes: &[u8]) -> Result<()> {
        write_atomic(path, |file| Ok(file.write_all(bytes)?))
    }

    #[test]
    fn shader_assets_update_without_overwriting_player_options() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let installer = Installer::new(temp.path().to_path_buf());
        let old_preset = "shaderpacks/Old.zip.txt";
        let edited_preset = "shaderpacks/Edited.zip.txt";
        let stock_preset = "shaderpacks/Stock.zip.txt";
        let iris = "mods/iris-neoforge.jar";
        let next = fixture("2", &[(iris, b"iris"), (edited_preset, b"new"), (stock_preset, b"new")]);
        let previous = fixture("1", &[
            (IRIS_OPTIONS, b"enableShaders=true\n"),
            (LEGACY_IRIS_DEFAULTS, b"enableShaders=true\n"),
            (old_preset, b"retired"),
            (edited_preset, b"old"),
            (stock_preset, b"old"),
        ]);
        write_json(&installer.root.join("installed.json"), &previous)?;
        for (file, value) in [
            (IRIS_OPTIONS, &b"enableShaders=true\nshaderPack=Personal.zip\n"[..]),
            (LEGACY_IRIS_DEFAULTS, &b"enableShaders=true\n"[..]),
            (old_preset, &b"retired"[..]),
            (edited_preset, &b"player settings"[..]),
            (stock_preset, &b"old"[..]),
        ] {
            put(&installer.game.join(file), value)?;
        }
        let install = |installer: &Installer, release: Release| installer.apply(
            release,
            |file, target| {
                assert_ne!(file.path, IRIS_OPTIONS);
                assert_ne!(file.path, LEGACY_IRIS_DEFAULTS);
                put(target, if file.path == iris { b"iris" } else { b"new" })
            },
            || false, |_| {}, &Cancellation::default(),
        );
        install(&installer, next.clone())?;
        assert_eq!(fs::read(installer.game.join(IRIS_OPTIONS))?, b"enableShaders=true\nshaderPack=Personal.zip\n");
        assert!(!installer.game.join(LEGACY_IRIS_DEFAULTS).exists());
        assert!(!installer.game.join(old_preset).exists());
        assert_eq!(fs::read(installer.game.join(edited_preset))?, b"player settings");
        assert_eq!(fs::read(installer.game.join(stock_preset))?, b"new");
        let fresh = Installer::new(temp.path().join("fresh"));
        let legacy = fixture("1", &[(iris, b"iris"), (IRIS_OPTIONS, b"enableShaders=true\n"),
            (LEGACY_IRIS_DEFAULTS, b"enableShaders=true\n")]);
        install(&fresh, legacy)?;
        assert_eq!(fs::read(fresh.game.join(IRIS_OPTIONS))?, b"enableShaders=false\n");
        assert!(!fresh.game.join(LEGACY_IRIS_DEFAULTS).exists());
        Ok(())
    }

    #[test]
    fn bundled_core_keeps_a_players_complete_loose_pack_during_upgrade() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let installer = Installer::new(temp.path().to_path_buf());
        let root = "config/paxi/datapacks/Endling 4 - Curva de botin";
        let meta = format!("{root}/pack.mcmeta");
        let table = format!("{root}/data/test.json");
        let previous = fixture("1", &[(&meta, b"meta"), (&table, b"original")]);
        write_json(&installer.root.join("installed.json"), &previous)?;
        put(&installer.game.join(&meta), b"meta")?;
        put(&installer.game.join(&table), b"edited")?;
        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        archive.start_file(
            "endling_client/files.txt",
            zip::write::SimpleFileOptions::default(),
        )?;
        let jar = archive.finish()?.into_inner();
        let next = fixture("2", &[("mods/endling-core-0.5.0.jar", &jar)]);
        installer.apply(
            next,
            |_, file| put(file, &jar),
            || false,
            |_| {},
            &Cancellation::default(),
        )?;
        assert_eq!(fs::read(installer.game.join(meta))?, b"meta");
        assert_eq!(fs::read(installer.game.join(table))?, b"edited");
        Ok(())
    }

    #[test]
    fn adopts_legacy_directory_and_recovers_partial_update() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let legacy = root.join("prism/instances/endling-4/minecraft");
        put(&legacy.join("options.txt"), b"player settings")?;
        put(&legacy.join("saves/Dalia/level.dat"), b"player world")?;
        let installer = Installer::new(root.to_path_buf());
        assert_eq!(installer.game, legacy);
        let first = fixture(
            "1",
            &[
                ("mods/replaced.jar", b"v1"),
                ("config/local.toml", b"original"),
            ],
        );
        let pending = fixture(
            "2",
            &[("mods/replaced.jar", b"v2"), ("mods/new.jar", b"verified")],
        );
        write_json(&root.join("installed.json"), &first)?;
        write_json(&root.join("pending.json"), &pending)?;
        put(&legacy.join("mods/replaced.jar"), b"v2")?;
        put(&legacy.join("config/local.toml"), b"player edit")?;
        put(&installer.cache_path(&pending.files[1]), b"verified")?;
        let mut recovered = false;
        let actual = installer.apply(
            pending.clone(),
            |_, _| anyhow::bail!("The file was already staged."),
            || false,
            |state| {
                if matches!(state, Progress::Recovered) {
                    assert!(!installer.has_pending());
                    assert_eq!(installer.installed().unwrap().as_ref(), Some(&pending));
                    recovered = true;
                }
            },
            &Cancellation::default(),
        )?;
        assert!(recovered);
        assert_eq!(actual, pending);
        assert_eq!(installer.installed()?, Some(pending));
        assert!(!installer.has_pending());
        assert_eq!(fs::read(legacy.join("mods/new.jar"))?, b"verified");
        assert_eq!(fs::read(legacy.join("options.txt"))?, b"player settings");
        assert_eq!(
            fs::read(legacy.join("saves/Dalia/level.dat"))?,
            b"player world"
        );
        let backup = fs::read_dir(root.join("previous-files"))?
            .next()
            .unwrap()?
            .path();
        assert_eq!(fs::read(backup.join("config/local.toml"))?, b"player edit");
        Ok(())
    }

    #[test]
    fn fresh_install_checks_staged_files_and_never_updates_while_playing() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let installer = Installer::new(temp.path().to_path_buf());
        let release = fixture("1", &[("mods/new.jar", b"verified")]);
        let cancel = Cancellation::default();
        assert!(
            installer
                .apply(
                    release.clone(),
                    |_, _| panic!("Download while playing"),
                    || true,
                    |_| {},
                    &cancel
                )
                .is_err()
        );
        assert!(
            installer
                .apply(
                    release.clone(),
                    |_, path| put(path, b"wrong"),
                    || false,
                    |_| {},
                    &cancel
                )
                .is_err()
        );
        assert!(!installer.game.exists() && !installer.has_pending());
        let actual = installer.apply(
            release.clone(),
            |_, path| put(path, b"verified"),
            || false,
            |_| {},
            &cancel,
        )?;
        assert_eq!(installer.game, temp.path().join("game"));
        assert_eq!(actual, release);
        assert_eq!(fs::read(installer.game.join("mods/new.jar"))?, b"verified");
        assert!(
            installer
                .apply(
                    fixture("1", &[("mods/new.jar", b"changed")]),
                    |_, _| panic!("Same release version changed"),
                    || false,
                    |_| {},
                    &cancel
                )
                .is_err()
        );
        Ok(())
    }
}
