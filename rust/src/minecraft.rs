#[cfg(not(target_os = "macos"))]
use crate::release::safe_parts;
use crate::{
    Cancellation,
    release::{
        Downloads, Release, bundled_core, https, read_text, reject_links, write_atomic, write_json,
    },
};
use anyhow::{Context, Result, bail, ensure};
use mc_launcher_core::{
    account::Account,
    command::builder::LaunchOptions,
    core::classpath::classpath_entries,
    install::client::{fetch_vanilla_version, install_version_files, version_json_path},
    launcher::Launcher,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
#[cfg(not(target_os = "macos"))]
use std::{
    fs::OpenOptions,
    io::{self, Read},
};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[cfg(target_os = "macos")]
const JAVA_EXECUTABLE: &str = "bin/java";
#[cfg(not(target_os = "macos"))]
const JAVA_EXECUTABLE: &str = "bin/java.exe";
#[cfg(target_os = "macos")]
const JAVA_DOWNLOAD: (&str, &str) = ("mac", "tar.gz");
#[cfg(not(target_os = "macos"))]
const JAVA_DOWNLOAD: (&str, &str) = ("windows", "zip");

pub struct MinecraftClient {
    setup: PathBuf,
    java_home: PathBuf,
    game: PathBuf,
}

impl MinecraftClient {
    pub fn new(root: &Path, java_home: PathBuf, game: PathBuf) -> Self {
        Self {
            setup: if cfg!(target_os = "macos") {
                root.join(format!("client-setup-{}", env::consts::ARCH))
            } else {
                root.join("client-setup")
            },
            java_home,
            game,
        }
    }

    fn installation(&self, release: &Release) -> PathBuf {
        self.setup
            .join(format!("{}-{}", release.minecraft, release.neoforge))
    }

    pub fn cached_ready(&self, release: &Release) -> Result<bool> {
        let root = self.installation(release);
        let id = version_id(release);
        let client = root.join("launcher");
        if read_text(&root.join("direct-ready"))?.as_deref() != Some(&id)
            || !ready_version(
                &version_json_path(&client, &id),
                &id,
                Some(&release.minecraft),
            )?
            || !ready_version(
                &version_json_path(&client, &release.minecraft),
                &release.minecraft,
                None,
            )?
            || existing_java(&self.setup.join("java21"), &self.java_home)?.is_none()
        {
            return Ok(false);
        }
        let version = Launcher::new(&client).load_version(&id)?;
        Ok(version.asset_index.as_ref().is_some_and(|index| {
            client
                .join("assets/indexes")
                .join(format!("{}.json", index.id))
                .is_file()
        }) && classpath_entries(&version, &client)?
            .iter()
            .all(|path| path.is_file()))
    }

    pub fn prepare(
        &self,
        release: &Release,
        downloads: &Downloads,
        mut status: impl FnMut(&str),
        cancel: &Cancellation,
    ) -> Result<()> {
        cancel.check()?;
        if self.cached_ready(release)? {
            return Ok(());
        }
        let version = version_id(release);
        let installation = self.installation(release);
        let scratch = installation.join("launcher");
        let prepared = installation.join("prepared");
        let prepared_version = version_json_path(&scratch, &version);
        let java = self.java(downloads, &mut status, cancel)?;
        let vanilla = version_json_path(&scratch, &release.minecraft);
        if !ready_version(&vanilla, &release.minecraft, None)? {
            status("Preparing Minecraft version metadata");
            let metadata = fetch_vanilla_version(&release.minecraft)?;
            ensure!(
                metadata.id.as_deref() == Some(&release.minecraft)
                    && metadata.inherits_from.is_none(),
                "Minecraft did not return the expected base version."
            );
            write_json(&vanilla, &metadata)?;
        }

        reject_links(&prepared)?;
        if !prepared.is_file()
            || !ready_version(&prepared_version, &version, Some(&release.minecraft))?
        {
            status(&format!("Preparing NeoForge {}", release.neoforge));
            let seed = scratch.join("launcher_profiles.json");
            reject_links(&seed)?;
            if !seed.is_file() {
                write_json(&seed, &json!({"profiles": {}, "version": 3}))?;
            }
            let url = format!(
                "https://maven.neoforged.net/releases/net/neoforged/neoforge/{}/{}-installer.jar",
                release.neoforge, version
            );
            let checksum = downloads.text(https(&format!("{url}.sha256"))?, 1024, cancel)?;
            let hash = checksum
                .split_whitespace()
                .next()
                .context("NeoForge returned an empty checksum.")?;
            let installer = installation.join("installer.jar");
            downloads
                .artifact(
                    https(&url)?,
                    &installer,
                    hash,
                    32 * 1024 * 1024,
                    None,
                    cancel,
                )
                .context("Could not verify the official NeoForge installer.")?;
            status(&format!("Installing NeoForge {}", release.neoforge));
            run_installer(&java, &installer, &scratch, cancel)?;
            ensure!(
                ready_version(&prepared_version, &version, Some(&release.minecraft))?,
                "NeoForge did not install the expected Minecraft version."
            );
            write_atomic(&prepared, |file| Ok(file.write_all(version.as_bytes())?))?;
        }

        status("Preparing Minecraft game files");
        let metadata = Launcher::new(&scratch).load_version(&version)?;
        install_version_files(&metadata, &scratch, &mut |_| {})
            .context("Could not prepare the Minecraft libraries and assets.")?;
        cancel.check()?;
        write_atomic(&installation.join("direct-ready"), |file| {
            Ok(file.write_all(version.as_bytes())?)
        })?;
        ensure!(
            self.cached_ready(release)?,
            "The Minecraft installation is incomplete."
        );
        Ok(())
    }

    pub fn launch(&self, release: &Release, account: Account, cancel: &Cancellation) -> Result<()> {
        cancel.check()?;
        ensure!(
            self.cached_ready(release)?,
            "Minecraft setup is incomplete. Check for updates and try again."
        );
        let java = existing_java(&self.setup.join("java21"), &self.java_home)?
            .context("Java 21 is unavailable.")?;
        let root = self.installation(release);
        let client = root.join("launcher");
        reject_links(&self.game)?;
        prepare_client_defaults(&java, &self.game, release)?;
        cancel.check()?;
        let launcher = Launcher::new(client);
        let version = launcher.load_version(&version_id(release))?;
        let main = version
            .main_class
            .as_deref()
            .context("The Minecraft main class is missing.")?;
        let offline = matches!(&account, Account::Offline { .. });
        let mut launch = launcher.build_launch_command_from_version(
            &version,
            LaunchOptions {
                account,
                java_executable: Some(java),
                game_directory: Some(self.game.clone()),
                launcher_name: "Endling Launcher".into(),
                launcher_version: env!("CARGO_PKG_VERSION").into(),
                ..Default::default()
            },
        )?;
        let main_index = launch
            .args
            .iter()
            .position(|arg| arg == main)
            .context("Could not locate the Minecraft main class in the launch command.")?;
        if offline {
            set_offline_user_type(&mut launch.args[main_index + 1..]);
        }
        let jvm = root.join("endling-jvm.args");
        // Keep the classpath within Windows' command-line limit and credentials out of the argument file.
        write_atomic(&jvm, |file| {
            writeln!(file, "-Xmx6G")?;
            for arg in &launch.args[..main_index] {
                #[cfg(target_os = "macos")]
                if arg == "-XstartOnFirstThread" {
                    continue;
                }
                writeln!(file, "{}", java_arg(arg))?;
            }
            Ok(())
        })?;
        let mut argfile = std::ffi::OsString::from("@");
        argfile.push(&jvm);
        let mut command = Command::new(&launch.executable);
        #[cfg(target_os = "macos")]
        command.arg("-XstartOnFirstThread");
        command
            .arg(argfile)
            .args(&launch.args[main_index..])
            .current_dir(launch.working_dir)
            .envs(launch.env)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        cancel.check()?;
        ensure!(!game_running(&self.game), "Endling is already running.");
        let mut game = command.spawn().context("Could not start Minecraft.")?;
        thread::sleep(Duration::from_millis(450));
        ensure!(
            game.try_wait()?.is_none(),
            "Minecraft closed during startup. Check the game logs."
        );
        #[cfg(target_os = "macos")]
        thread::spawn(move || {
            let _ = game.wait();
        });
        Ok(())
    }

    fn java(
        &self,
        downloads: &Downloads,
        status: &mut impl FnMut(&str),
        cancel: &Cancellation,
    ) -> Result<PathBuf> {
        let runtime = self.setup.join("java21");
        if let Some(java) = existing_java(&runtime, &self.java_home)? {
            return Ok(java);
        }
        status("Downloading Java 21");
        let arch = if (cfg!(windows)
            && env::var("PROCESSOR_ARCHITECTURE")
                .is_ok_and(|value| value.eq_ignore_ascii_case("ARM64")))
            || env::consts::ARCH == "aarch64"
        {
            "aarch64"
        } else {
            "x64"
        };
        let (os, extension) = JAVA_DOWNLOAD;
        let endpoint = format!(
            "https://api.adoptium.net/v3/assets/latest/21/hotspot?architecture={arch}&image_type=jre&os={os}&vendor=eclipse"
        );
        let metadata = downloads.text(https(&endpoint)?, 1024 * 1024, cancel)?;
        let assets: Vec<JavaRelease> = serde_json::from_str(&metadata)?;
        let asset = assets
            .into_iter()
            .find_map(|asset| asset.binary?.package)
            .context("Adoptium did not return a Java 21 runtime.")?;
        ensure!(
            (1..=200 * 1024 * 1024).contains(&asset.size),
            "The Java runtime download is too large."
        );
        let link = https(&asset.link)?;
        ensure!(
            link.host_str() == Some("github.com")
                && link
                    .path()
                    .starts_with("/adoptium/temurin21-binaries/releases/download/")
                && link.path().ends_with(&format!(".{extension}")),
            "Adoptium returned an unexpected runtime download address."
        );
        let archive = self.setup.join(format!("java21.{extension}"));
        downloads
            .artifact(
                link,
                &archive,
                &asset.checksum,
                asset.size,
                Some(asset.size),
                cancel,
            )
            .context("Could not verify the Java 21 runtime.")?;
        let staged = tempfile::tempdir_in(&self.setup)?;
        extract_runtime(&archive, staged.path(), cancel)?;
        let downloaded = runtime_java(staged.path())?
            .context("The downloaded Java 21 runtime is incomplete.")?;
        let relative = downloaded.strip_prefix(staged.path())?.to_path_buf();
        let directory = if !runtime.exists() {
            fs::rename(staged.path(), &runtime)?;
            runtime
        } else {
            staged.keep()
        };
        let _ = fs::remove_file(archive);
        Ok(directory.join(relative))
    }
}

#[derive(Deserialize)]
struct JavaRelease {
    binary: Option<JavaBinary>,
}

#[derive(Deserialize)]
struct JavaBinary {
    package: Option<JavaPackage>,
}

#[derive(Deserialize)]
struct JavaPackage {
    link: String,
    checksum: String,
    size: u64,
}

fn version_id(release: &Release) -> String {
    format!("neoforge-{}", release.neoforge)
}

fn ready_version(file: &Path, id: &str, parent: Option<&str>) -> Result<bool> {
    let Some(text) = read_text(file)? else {
        return Ok(false);
    };
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return Ok(false);
    };
    Ok(data["id"].as_str() == Some(id) && data["inheritsFrom"].as_str() == parent)
}

fn set_offline_user_type(args: &mut [String]) {
    if let Some(position) = args.iter().position(|arg| arg == "--userType") {
        if let Some(value) = args.get_mut(position + 1) {
            *value = "legacy".into();
        }
    }
}

fn prepare_client_defaults(java: &Path, game: &Path, release: &Release) -> Result<()> {
    let Some(jar) = bundled_core(game, release)? else {
        return Ok(());
    };
    // Drippy's early window reads its files before NeoForge constructs mods.
    let mut command = Command::new(java);
    command
        .arg("-cp")
        .arg(&jar)
        .arg("dev.endling.core.ClientResourceDefaults")
        .arg(game)
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let result = command
        .output()
        .context("Could not prepare Endling's client resources.")?;
    ensure!(
        result.status.success(),
        "Could not prepare Endling's client resources: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}

fn java_arg(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(not(target_os = "macos"))]
fn extract_runtime(archive: &Path, output: &Path, cancel: &Cancellation) -> Result<()> {
    reject_links(archive)?;
    let mut zip = zip::ZipArchive::new(File::open(archive)?)?;
    ensure!(
        zip.len() <= 8192,
        "The Java runtime archive is unexpectedly large."
    );
    let mut remaining = 512 * 1024 * 1024;
    for index in 0..zip.len() {
        cancel.check()?;
        let mut entry = zip.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        let target =
            safe_parts(entry.name())?.fold(output.to_path_buf(), |path, part| path.join(part));
        let size = entry.size();
        ensure!(
            !entry.is_symlink() && size <= remaining,
            "The Java runtime archive is invalid or too large."
        );
        remaining -= size;
        reject_links(&target)?;
        fs::create_dir_all(target.parent().unwrap())?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(target)?;
        ensure!(
            io::copy(&mut entry.by_ref().take(size + 1), &mut output)? == size,
            "A Java runtime file has an invalid size."
        );
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn extract_runtime(archive: &Path, output: &Path, cancel: &Cancellation) -> Result<()> {
    reject_links(archive)?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(File::open(archive)?));
    tar.set_overwrite(false);
    let mut remaining = 512 * 1024 * 1024;
    for (index, entry) in tar.entries()?.enumerate() {
        cancel.check()?;
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        ensure!(
            index < 8192 && entry.size() <= remaining && (kind.is_dir() || kind.is_file()),
            "The Java runtime archive is invalid or too large."
        );
        remaining -= entry.size();
        ensure!(entry.unpack_in(output)?, "Unsafe Java runtime path.");
    }
    Ok(())
}

fn directories(path: &Path) -> Result<Vec<PathBuf>> {
    reject_links(path)?;
    if !path.is_dir() {
        return Ok(Vec::new());
    }
    Ok(fs::read_dir(path)?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            entry.file_type().ok()?.is_dir().then(|| entry.path())
        })
        .collect())
}

fn supported_java(path: &Path) -> Result<bool> {
    reject_links(path)?;
    if !path.is_file() {
        return Ok(false);
    }
    let release = path.parent().unwrap().parent().unwrap().join("release");
    Ok(read_text(&release)?.is_some_and(|text| {
        let java_21 = text
            .lines()
            .any(|line| line.starts_with("JAVA_VERSION=\"21."));
        #[cfg(target_os = "macos")]
        return java_21
            && text.lines().any(|line| {
                let arch = line
                    .strip_prefix("OS_ARCH=")
                    .map(|arch| arch.trim_matches('"'));
                matches!(
                    (env::consts::ARCH, arch),
                    ("aarch64", Some("aarch64" | "arm64")) | ("x86_64", Some("x86_64" | "amd64"))
                )
            });
        #[cfg(not(target_os = "macos"))]
        java_21
    }))
}

fn runtime_java(path: &Path) -> Result<Option<PathBuf>> {
    for home in directories(path)? {
        #[cfg(target_os = "macos")]
        let home = home.join("Contents/Home");
        let java = home.join(JAVA_EXECUTABLE);
        if supported_java(&java)? {
            return Ok(Some(java));
        }
    }
    Ok(None)
}

fn existing_java(private: &Path, minecraft_home: &Path) -> Result<Option<PathBuf>> {
    if let Some(java) = runtime_java(private)? {
        return Ok(Some(java));
    }
    let mut homes = Vec::new();
    if let Ok(home) = env::var("JAVA_HOME") {
        let path = home.trim_matches('"');
        if !path.is_empty() {
            homes.push(PathBuf::from(path));
        }
    }
    #[cfg(target_os = "macos")]
    {
        let arch = if env::consts::ARCH == "aarch64" {
            "arm64"
        } else {
            "x86_64"
        };
        if let Ok(result) = Command::new("/usr/libexec/java_home")
            .args(["-F", "-v", "21", "-a", arch])
            .output()
        {
            if result.status.success() {
                homes.push(PathBuf::from(
                    String::from_utf8_lossy(&result.stdout).trim(),
                ));
            }
        }
    }
    for platform in directories(&minecraft_home.join("runtime/java-runtime-delta"))? {
        let home = platform.join("java-runtime-delta");
        #[cfg(target_os = "macos")]
        homes.push(home.join("jre.bundle/Contents/Home"));
        homes.push(home);
    }
    #[cfg(windows)]
    if let Some(programs) = env::var_os("ProgramFiles") {
        for vendor in ["Eclipse Adoptium", "Microsoft", "Java"] {
            homes.extend(directories(&Path::new(&programs).join(vendor))?);
        }
    }
    for home in homes {
        let java = home.join(JAVA_EXECUTABLE);
        #[cfg(target_os = "macos")]
        let Ok(java) = java.canonicalize() else {
            continue;
        };
        if supported_java(&java)? {
            return Ok(Some(java));
        }
    }
    Ok(None)
}

fn run_installer(java: &Path, jar: &Path, scratch: &Path, cancel: &Cancellation) -> Result<()> {
    cancel.check()?;
    let mut command = Command::new(java);
    command
        .arg("-jar")
        .arg(jar)
        .arg("--install-client")
        .arg(scratch)
        .current_dir(scratch)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .spawn()
        .context("Could not run the NeoForge installer.")?;
    let start = Instant::now();
    loop {
        if let Some(exit) = child.try_wait()? {
            ensure!(
                exit.success(),
                "NeoForge setup failed. See {}.",
                scratch.join("installer.log").display()
            );
            return Ok(());
        }
        if cancel.is_cancelled() || start.elapsed() >= Duration::from_secs(15 * 60) {
            let _ = child.kill();
            let _ = child.wait();
            cancel.check()?;
            bail!("NeoForge installation took too long.");
        }
        thread::sleep(Duration::from_millis(250));
    }
}

pub fn game_running(game: &Path) -> bool {
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    #[cfg(target_os = "macos")]
    return system.processes().values().any(|process| {
        process.name() == "java"
            && process
                .cmd()
                .windows(2)
                .any(|args| args[0] == "--gameDir" && Path::new(&args[1]) == game)
    });
    #[cfg(not(target_os = "macos"))]
    let directory = game.to_string_lossy().replace('/', "\\").to_lowercase();
    #[cfg(not(target_os = "macos"))]
    system.processes().values().any(|process| {
        let name = process.name().to_string_lossy().to_ascii_lowercase();
        matches!(name.as_str(), "java.exe" | "javaw.exe")
            && process.cmd().iter().any(|arg| {
                arg.to_string_lossy()
                    .replace('/', "\\")
                    .to_lowercase()
                    .contains(&directory)
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_runtime_keeps_executable_mode_and_rejects_the_wrong_architecture() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir()?;
        let archive = directory.path().join("java.tar.gz");
        let output = directory.path().join("extracted");
        fs::create_dir(&output)?;
        let stream = flate2::write::GzEncoder::new(File::create(&archive)?, Default::default());
        let mut tar = tar::Builder::new(stream);
        let release = format!(
            "JAVA_VERSION=\"21.0.1\"\nOS_ARCH=\"{}\"\n",
            env::consts::ARCH
        );
        for (path, data, mode) in [
            ("jdk/Contents/Home/bin/java", &b"java"[..], 0o755),
            ("jdk/Contents/Home/release", release.as_bytes(), 0o644),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_mode(mode);
            header.set_size(data.len() as u64);
            tar.append_data(&mut header, path, data)?;
        }
        tar.into_inner()?.finish()?;
        extract_runtime(&archive, &output, &Cancellation::default())?;
        let java = runtime_java(&output)?.context("Java was not found inside the bundle.")?;
        assert_eq!(java.metadata()?.permissions().mode() & 0o111, 0o111);
        fs::write(
            java.with_file_name("../release"),
            "JAVA_VERSION=\"21.0.1\"\nOS_ARCH=\"other\"\n",
        )?;
        assert_eq!(runtime_java(&output)?, None);
        Ok(())
    }

    #[test]
    fn offline_profile_keeps_multiplayer_and_uses_legacy_session_type() {
        let mut args = vec![
            "--userType".into(),
            "msa".into(),
            "--gameDir".into(),
            r"C:\Test Pack".into(),
        ];
        set_offline_user_type(&mut args);
        assert_eq!(args, ["--userType", "legacy", "--gameDir", r"C:\Test Pack"]);
        assert_eq!(
            java_arg(r"-Dpath=C:\Test Pack"),
            r#""-Dpath=C:\\Test Pack""#
        );
    }
}
