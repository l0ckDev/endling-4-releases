use crate::Cancellation;
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use reqwest::{Url, blocking::Client, header::CACHE_CONTROL, redirect::Policy};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::LazyLock,
    time::Duration,
};
use tempfile::NamedTempFile;

pub const MANIFEST_LIMIT: u64 = 8 * 1024 * 1024;
const PACK_FOLDERS: &[&str] = &[
    "mods",
    "config",
    "defaultconfigs",
    "datapacks",
    "resourcepacks",
    "shaderpacks",
    "kubejs",
    "fancymenu_data",
    "scripts",
    "global_packs",
    "moonlight-global-datapacks",
    "rinku-libraries",
    "patchouli_books",
];
static VERSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9.+_-]*$").unwrap());
static MINECRAFT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^1\.[0-9]{1,2}(\.[0-9]{1,2})?$").unwrap());
static NEOFORGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,5}(-beta)?$").unwrap());
static SERVER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9.-]{0,251}(:[0-9]{1,5})?$").unwrap());
static RESERVED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(CON|PRN|AUX|NUL|CONIN\$|CONOUT\$|COM[1-9¹²³]|LPT[1-9¹²³])(\.|$)").unwrap()
});

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PackFile {
    pub path: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Release {
    pub schema: u32,
    pub version: String,
    pub minecraft: String,
    pub neoforge: String,
    pub server: Option<String>,
    pub files: Vec<PackFile>,
}

impl Release {
    pub fn parse(json: &str) -> Result<Self> {
        let mut release: Self = serde_json::from_str(json.trim_start_matches('\u{feff}'))
            .context("This release manifest could not be read.")?;
        ensure!(
            release.schema == 1
                && release.version.len() <= 48
                && VERSION.is_match(&release.version)
                && MINECRAFT.is_match(&release.minecraft)
                && NEOFORGE.is_match(&release.neoforge)
                && (1..=12_000).contains(&release.files.len()),
            "This release manifest is incomplete or unsupported."
        );
        if let Some(server) = &release.server {
            ensure!(
                server.is_empty() || SERVER.is_match(server),
                "The Minecraft server address is invalid."
            );
        }
        let mut paths = HashSet::new();
        for file in &mut release.files {
            ensure!(
                file.size <= 4 * 1024 * 1024 * 1024 && valid_hash(&file.sha256),
                "The manifest contains an invalid file checksum or size."
            );
            file.sha256.make_ascii_lowercase();
            pack_path(&file.path)?;
            https(&file.url)?;
            ensure!(
                paths.insert(file.path.to_lowercase()),
                "The manifest repeats {}.",
                file.path
            );
        }
        for path in &paths {
            ensure!(
                path.match_indices('/')
                    .all(|(index, _)| !paths.contains(&path[..index])),
                "A manifest file is also used as a directory."
            );
        }
        Ok(release)
    }
}

pub fn https(value: &str) -> Result<Url> {
    ensure!(
        !value.chars().any(|c| c.is_control() || c == '\\'),
        "Invalid HTTPS address."
    );
    let url = Url::parse(value).context("Enter a valid HTTPS address.")?;
    let authority = value
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default())
        .unwrap_or_default();
    ensure!(
        url.scheme() == "https"
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && !authority.is_empty()
            && !authority.contains('@')
            && url.fragment().is_none(),
        "Download addresses must use HTTPS and cannot contain credentials or a fragment."
    );
    Ok(url)
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn safe_parts(path: &str) -> Result<impl Iterator<Item = &str>> {
    for part in path.split('/') {
        ensure!(
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && !part
                    .chars()
                    .any(|c| c.is_control() || "<>:\"\\|?*".contains(c))
                && !RESERVED.is_match(part),
            "Unsafe file path: {path}"
        );
    }
    Ok(path.split('/'))
}

fn pack_path(path: &str) -> Result<()> {
    let mut parts = safe_parts(path)?;
    let folder = parts.next().unwrap_or_default();
    ensure!(
        path.encode_utf16().count() <= 190
            && parts.next().is_some()
            && PACK_FOLDERS
                .iter()
                .any(|allowed| folder.eq_ignore_ascii_case(allowed)),
        "The pack cannot manage {path}."
    );
    Ok(())
}

pub fn pack_target(root: &Path, path: &str) -> Result<PathBuf> {
    pack_path(path)?;
    let target = root.join(path);
    reject_links(&target)?;
    Ok(target)
}

pub fn bundled_core(game: &Path, release: &Release) -> Result<Option<PathBuf>> {
    let Some(core) = release
        .files
        .iter()
        .find(|f| f.path.starts_with("mods/endling-core-") && f.path.ends_with(".jar"))
    else {
        return Ok(None);
    };
    let jar = pack_target(game, &core.path)?;
    let bundle = zip::ZipArchive::new(File::open(&jar)?)?;
    Ok(bundle
        .index_for_name("endling_client/files.txt")
        .map(|_| jar))
}

pub fn reject_links(path: &Path) -> Result<()> {
    for part in path.ancestors().filter(|part| !part.as_os_str().is_empty()) {
        let info = match fs::symlink_metadata(part) {
            Ok(info) => info,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("Cannot inspect {}.", part.display()));
            }
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const REPARSE_POINT: u32 = 0x400;
            ensure!(
                info.file_attributes() & REPARSE_POINT == 0,
                "Endling cannot write through a linked folder or file: {}",
                part.display()
            );
        }
        ensure!(
            !info.is_symlink(),
            "Endling cannot use a link: {}",
            part.display()
        );
    }
    Ok(())
}

pub fn read_text(path: &Path) -> Result<Option<String>> {
    reject_links(path)?;
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error).with_context(|| format!("Cannot open {}.", path.display()));
        }
    };
    let mut bytes = Vec::new();
    file.take(MANIFEST_LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MANIFEST_LIMIT,
        "The local file is too large: {}",
        path.display()
    );
    Ok(Some(
        String::from_utf8(bytes)?
            .trim_start_matches('\u{feff}')
            .to_owned(),
    ))
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    write_atomic(path, |file| Ok(serde_json::to_writer(file, value)?))
}

pub fn write_atomic(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    reject_links(path)?;
    let directory = path.parent().context("File has no parent directory.")?;
    fs::create_dir_all(directory)?;
    let mut pending = NamedTempFile::new_in(directory)?;
    write(pending.as_file_mut())?;
    pending.as_file().sync_all()?;
    reject_links(path)?;
    pending
        .persist(path)
        .with_context(|| format!("Cannot replace {}.", path.display()))?;
    Ok(())
}

pub fn copy_atomic(source: &Path, target: &Path) -> Result<()> {
    reject_links(source)?;
    write_atomic(target, |temp| {
        io::copy(&mut File::open(source)?, temp)?;
        Ok(())
    })
}

pub fn hash_file(path: &Path) -> Result<String> {
    reject_links(path)?;
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub fn matches_file(path: &Path, file: &PackFile) -> Result<bool> {
    reject_links(path)?;
    match fs::metadata(path) {
        Ok(info) => {
            Ok(info.is_file() && info.len() == file.size && hash_file(path)? == file.sha256)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("Cannot inspect {}.", path.display())),
    }
}

pub struct Downloads(Client);

pub fn feed_unavailable(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<reqwest::Error>().is_some_and(|error| {
            error.is_connect()
                || error.is_timeout()
                || error.is_body()
                || error
                    .status()
                    .is_some_and(|status| status.is_server_error())
        })
    })
}

impl Downloads {
    pub fn new() -> Result<Self> {
        let client = Client::builder()
            .user_agent("EndlingLauncher/0.1")
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self(client))
    }

    pub fn manifest(&self, url: &str, cancel: &Cancellation) -> Result<Release> {
        Release::parse(&self.text(https(url)?, MANIFEST_LIMIT, cancel)?)
    }

    pub fn text(&self, url: Url, limit: u64, cancel: &Cancellation) -> Result<String> {
        let mut bytes = Vec::new();
        self.read(url, &mut bytes, limit, true, cancel)?;
        Ok(String::from_utf8(bytes)?
            .trim_start_matches('\u{feff}')
            .to_owned())
    }

    pub fn file(&self, file: &PackFile, target: &Path, cancel: &Cancellation) -> Result<()> {
        self.artifact(
            https(&file.url)?,
            target,
            &file.sha256,
            file.size,
            Some(file.size),
            cancel,
        )
        .with_context(|| format!("Could not download {}.", file.path))
    }

    pub fn artifact(
        &self,
        url: Url,
        target: &Path,
        hash: &str,
        limit: u64,
        size: Option<u64>,
        cancel: &Cancellation,
    ) -> Result<()> {
        ensure!(valid_hash(hash), "Invalid download checksum.");
        write_atomic(target, |file| {
            let mut checksum = Sha256::new();
            self.read(
                url,
                &mut HashWriter {
                    file,
                    checksum: &mut checksum,
                },
                limit,
                false,
                cancel,
            )?;
            ensure!(
                size.is_none_or(|size| file.metadata().is_ok_and(|info| info.len() == size))
                    && format!("{:x}", checksum.finalize()).eq_ignore_ascii_case(hash),
                "The downloaded file did not match its expected size or checksum."
            );
            Ok(())
        })
    }

    fn read(
        &self,
        mut url: Url,
        target: &mut impl Write,
        limit: u64,
        manifest: bool,
        cancel: &Cancellation,
    ) -> Result<()> {
        for _ in 0..6 {
            cancel.check()?;
            let timeout = if manifest {
                Duration::from_secs(30)
            } else {
                Duration::from_secs(1800)
            };
            let mut request = self.0.get(url.clone()).timeout(timeout);
            if manifest {
                request = request.header(CACHE_CONTROL, "no-cache");
            }
            let mut response = request.send().map_err(|error| error.without_url())?;
            if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .context("The download redirect has no destination.")?
                    .to_str()?;
                let next = url.join(location)?;
                url = https(next.as_str())?;
                continue;
            }
            response
                .error_for_status_ref()
                .map_err(|error| error.without_url())?;
            ensure!(
                response.status().is_success(),
                "The server returned HTTP {}.",
                response.status()
            );
            ensure!(
                response
                    .content_length()
                    .is_none_or(|length| length <= limit),
                "The download exceeds its expected size."
            );
            let mut buffer = [0; 65536];
            let mut total = 0;
            loop {
                cancel.check()?;
                let count = response.read(&mut buffer)?;
                if count == 0 {
                    return Ok(());
                }
                total += count as u64;
                ensure!(total <= limit, "The download exceeds its expected size.");
                target.write_all(&buffer[..count])?;
            }
        }
        bail!("The download redirected too many times.")
    }
}

struct HashWriter<'a> {
    file: &'a mut File,
    checksum: &'a mut Sha256,
}

impl Write for HashWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let count = self.file.write(data)?;
        self.checksum.update(&data[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_manifests_before_resolving_paths() {
        let mut data = serde_json::json!({
            "schema": 1, "version": "4.0.0-beta.2", "minecraft": "1.21.1", "neoforge": "21.1.268",
            "files": [{"path":"mods/example.jar","url":"https://example.com/example.jar","sha256":"A".repeat(64),"size":1}]
        });
        assert_eq!(
            Release::parse(&data.to_string()).unwrap().files[0].sha256,
            "a".repeat(64)
        );
        for path in [
            "mods/../saves/test",
            "options.txt",
            "mods/CON.txt",
            "mods/a:stream",
            "mods/a\\b",
        ] {
            data["files"][0]["path"] = path.into();
            assert!(Release::parse(&data.to_string()).is_err(), "{path}");
        }
        for url in [
            "http://example.com/a",
            "https://user@example.com/a",
            "https://example.com/a#b",
        ] {
            assert!(https(url).is_err(), "{url}");
        }
    }
}
