use crate::{
    Cancellation, microsoft_webview,
    release::{reject_links, write_atomic},
};
use anyhow::{Context, Result, anyhow, ensure};
use mc_launcher_core::account::Account;
use reqwest::Url;
#[cfg(target_os = "macos")]
use security_framework::passwords::PasswordOptions;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    future::Future,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::Stdio,
    sync::LazyLock,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use theseus::minecraft_auth::desktop::{self, DesktopLoginError};
use tokio::runtime::{Builder, Runtime};
#[cfg(windows)]
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    },
    core::PCWSTR,
};

static RUNTIME: LazyLock<std::io::Result<Runtime>> = LazyLock::new(|| {
    theseus::install_crypto_provider();
    Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
});

#[derive(Deserialize, Serialize)]
struct SavedAccount {
    client_id: String,
    username: String,
    uuid: String,
    access_token: String,
    refresh_token: String,
    expires: i64,
}

impl SavedAccount {
    fn account(self) -> Account {
        Account::Microsoft {
            username: self.username,
            uuid: self.uuid,
            access_token: self.access_token,
        }
    }

    fn fresh(&self, now: i64) -> bool {
        !self.access_token.is_empty() && self.expires > now + 300
    }
}

fn account_path(root: &Path) -> PathBuf {
    root.join("microsoft-account.bin")
}

#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "dev.l0ck.endling-launcher";
#[cfg(target_os = "macos")]
const KEYCHAIN_ITEM_NOT_FOUND: i32 = -25300;

#[cfg(target_os = "macos")]
fn keychain_account(path: &Path) -> Result<&str> {
    path.to_str()
        .context("Could not identify the Endling Keychain entry.")
}

pub fn has_saved_account(root: &Path) -> bool {
    account_path(root).is_file()
}

pub fn saved_username(root: &Path) -> Result<Option<String>> {
    Ok(read_saved(&account_path(root))?.map(|saved| saved.username))
}

pub fn forget(root: &Path) -> Result<()> {
    let path = account_path(root);
    reject_links(&path)?;
    #[cfg(target_os = "macos")]
    if path.is_file() {
        match security_framework::passwords::delete_generic_password(
            KEYCHAIN_SERVICE,
            keychain_account(&path)?,
        ) {
            Ok(()) => {}
            Err(error) if error.code() == KEYCHAIN_ITEM_NOT_FOUND => {}
            Err(error) => {
                return Err(error).context("Could not remove the Endling Keychain entry.");
            }
        }
    }
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context("Could not remove the saved Microsoft account."),
    }
}

pub fn authorize(
    root: &Path,
    client_id: &str,
    open: impl FnOnce(String) -> Result<()>,
    cancel: &Cancellation,
) -> Result<Account> {
    cancel.check()?;
    let id = if client_id == desktop::LEGACY_CLIENT_ID {
        None
    } else {
        Some(
            client_id
                .parse::<desktop::DesktopClientId>()
                .context("Use the configured legacy ID or an approved Entra application UUID.")?,
        )
    };
    let id_string = id.map_or_else(|| client_id.to_owned(), |id| id.to_string());
    let path = account_path(root);
    let cached = read_saved(&path)?.filter(|saved| saved.client_id == id_string);

    if let Some(saved) = cached {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64;
        if saved.fresh(now) {
            return Ok(saved.account());
        }
        if !saved.refresh_token.is_empty() {
            let result = match id {
                Some(id) => exchange(desktop::refresh(id, &saved.refresh_token), cancel)?,
                None => exchange(
                    desktop::refresh_legacy(
                        saved.uuid.parse()?,
                        saved.username,
                        saved.refresh_token,
                    ),
                    cancel,
                )?,
            };
            match result {
                Ok(credentials) => return save_credentials(&path, id_string, credentials),
                Err(DesktopLoginError::Reauthorize) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    let credentials = match id {
        Some(id) => sign_in_in_browser(id, open, cancel)?,
        None => sign_in_in_webview(cancel)?,
    };
    save_credentials(&path, id_string, credentials)
}

fn read_saved(path: &Path) -> Result<Option<SavedAccount>> {
    reject_links(path)?;
    #[cfg(windows)]
    let plaintext = {
        let encrypted = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).context("Could not read the saved Microsoft account."),
        };
        crypt(&encrypted, false)
            .context("Could not open the saved Microsoft sign-in. Log out and try again.")?
    };
    #[cfg(target_os = "macos")]
    let plaintext = {
        if !path.is_file() {
            return Ok(None);
        }
        let query =
            PasswordOptions::new_generic_password(KEYCHAIN_SERVICE, keychain_account(path)?);
        match security_framework::passwords::generic_password(query) {
            Ok(bytes) => bytes,
            Err(error) if error.code() == KEYCHAIN_ITEM_NOT_FOUND => return Ok(None),
            Err(error) => return Err(error).context("Could not open the Endling Keychain entry."),
        }
    };
    Ok(Some(serde_json::from_slice(&plaintext).context(
        "Could not read the saved Microsoft sign-in. Log out and try again.",
    )?))
}

fn sign_in_in_browser(
    id: desktop::DesktopClientId,
    open: impl FnOnce(String) -> Result<()>,
    cancel: &Cancellation,
) -> Result<desktop::DesktopCredentials> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .context("Could not start the browser sign-in callback.")?;
    listener.set_nonblocking(true)?;
    let redirect = format!(
        "http://localhost:{}/callback",
        listener.local_addr()?.port()
    );
    let flow = desktop::begin_login(id, redirect.clone());
    open(flow.url.to_string())?;
    let started = Instant::now();
    let code = loop {
        cancel.check()?;
        ensure!(
            started.elapsed() < Duration::from_secs(300),
            "Microsoft sign-in timed out."
        );
        match listener.accept() {
            Ok((mut stream, _)) => {
                if let Ok(Some(outcome)) = receive_callback(&mut stream, &redirect, &flow.state) {
                    break outcome?;
                }
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(100))
            }
            Err(error) => return Err(error).context("Could not receive the browser sign-in."),
        }
    };
    drop(listener);
    Ok(exchange(desktop::finish_login(id, flow, &code), cancel)??)
}

fn sign_in_in_webview(cancel: &Cancellation) -> Result<desktop::DesktopCredentials> {
    let legacy = exchange(desktop::begin_legacy_login(), cancel)??;
    let executable = std::env::current_exe()?;
    let output = exchange(
        async {
            let mut child = tokio::process::Command::new(executable)
                .arg(microsoft_webview::SWITCH)
                .arg(&legacy.flow.auth_request_uri)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .context("Could not open the Microsoft sign-in window.")?;
            let stdin = child.stdin.take();
            let result = tokio::time::timeout(Duration::from_secs(300), child.wait_with_output())
                .await
                .context("Microsoft sign-in timed out.")?;
            drop(stdin);
            result.context("Could not read the Microsoft sign-in reply.")
        },
        cancel,
    )??;
    match output.status.code() {
        Some(0) => {}
        Some(1) => return Err(anyhow!("Microsoft sign-in was cancelled.")),
        _ => {
            #[cfg(windows)]
            return Err(anyhow!(
                "Could not open the Microsoft sign-in window. Check that the Microsoft Edge WebView2 Runtime is installed."
            ));
            #[cfg(target_os = "macos")]
            return Err(anyhow!("Could not open the Microsoft sign-in window."));
        }
    }
    let redirect = std::str::from_utf8(&output.stdout)
        .ok()
        .and_then(microsoft_webview::callback_url)
        .context("Microsoft returned an unexpected sign-in destination.")?;
    let code = callback_code(&redirect, &legacy.flow.state)
        .context("Microsoft returned a sign-in reply for a different session.")??;
    Ok(exchange(
        desktop::finish_legacy_login(legacy, &code),
        cancel,
    )??)
}

fn exchange<T>(request: impl Future<Output = T>, cancel: &Cancellation) -> Result<T> {
    cancel.check()?;
    let runtime = RUNTIME
        .as_ref()
        .context("Could not start the Microsoft sign-in service.")?;
    runtime.block_on(async {
        let cancelled = async {
            loop {
                cancel.check()?;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::select! {
            biased;
            error = cancelled => error,
            result = request => Ok(result),
        }
    })
}

fn save_credentials(
    path: &Path,
    client_id: String,
    credentials: theseus::minecraft_auth::desktop::DesktopCredentials,
) -> Result<Account> {
    let saved = SavedAccount {
        client_id,
        username: credentials.offline_profile.name,
        uuid: credentials.offline_profile.id.simple().to_string(),
        access_token: credentials.access_token,
        refresh_token: credentials.refresh_token,
        expires: credentials.expires.timestamp(),
    };
    let serialized = serde_json::to_vec(&saved)?;
    #[cfg(windows)]
    {
        let encrypted =
            crypt(&serialized, true).context("Could not protect the saved Microsoft sign-in.")?;
        write_atomic(path, |file| Ok(file.write_all(&encrypted)?))?;
    }
    #[cfg(target_os = "macos")]
    {
        // The marker keeps offline sign-in and Settings from querying the Keychain.
        write_atomic(path, |_| Ok(()))?;
        security_framework::passwords::set_generic_password(
            KEYCHAIN_SERVICE,
            keychain_account(path)?,
            &serialized,
        )
        .context("Could not save the Microsoft sign-in to the Keychain.")?;
    }
    Ok(saved.account())
}

#[cfg(windows)]
fn crypt(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into()?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // DPAPI reads the input blob synchronously and allocates its output with LocalAlloc.
    unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )?;
        } else {
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )?;
        }
        ensure!(
            !output.pbData.is_null(),
            "Windows returned no protected account data."
        );
        let result = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(result)
    }
}

fn receive_callback(
    stream: &mut TcpStream,
    redirect: &str,
    state: &str,
) -> Result<Option<Result<String>>> {
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    stream.set_write_timeout(Some(Duration::from_millis(500)))?;
    let mut line = Vec::new();
    BufReader::new((&mut *stream).take(8192)).read_until(b'\n', &mut line)?;
    let outcome = std::str::from_utf8(&line)
        .ok()
        .and_then(|line| parse_callback(line, redirect, state));
    let (status, message) = if outcome.as_ref().is_some_and(Result::is_ok) {
        ("200 OK", "Return to Endling to finish signing in.")
    } else {
        (
            "400 Bad Request",
            "Endling could not complete this sign-in.",
        )
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{message}",
        message.len()
    );
    Ok(outcome)
}

fn parse_callback(line: &str, redirect: &str, state: &str) -> Option<Result<String>> {
    let mut parts = line.strip_suffix('\n')?.split_ascii_whitespace();
    if parts.next()? != "GET" {
        return None;
    }
    let query = parts.next()?.strip_prefix("/callback?")?;
    let callback = Url::parse(&format!("{redirect}?{query}")).ok()?;
    callback_code(&callback, state)
}

fn callback_code(callback: &Url, state: &str) -> Option<Result<String>> {
    let mut pairs = callback.query_pairs();
    if pairs.find(|(key, _)| key == "state")?.1 != state {
        return None;
    }
    if let Some((_, code)) = callback
        .query_pairs()
        .find(|(key, value)| key == "code" && !value.is_empty())
    {
        return Some(Ok(code.into_owned()));
    }
    Some(Err(anyhow!("Microsoft sign-in was cancelled or declined.")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_requires_the_path_and_matching_state() {
        let redirect = "http://localhost:9150/callback";
        assert!(
            parse_callback(
                "GET /callback?code=x&state=no HTTP/1.1\r\n",
                redirect,
                "yes"
            )
            .is_none()
        );
        assert!(
            parse_callback("GET /other?code=x&state=yes HTTP/1.1\r\n", redirect, "yes").is_none()
        );
        assert_eq!(
            parse_callback(
                "GET /callback?code=a%2Bb%3D&state=yes HTTP/1.1\r\n",
                redirect,
                "yes"
            )
            .unwrap()
            .unwrap(),
            "a+b="
        );
    }

    #[test]
    fn the_desktop_flow_uses_the_configured_application() {
        let id = "11b9bf5b-fe5a-402c-9b1c-173a545c9aef";
        let redirect = "http://localhost:9150/callback";
        let login = desktop::begin_login(id.parse().unwrap(), redirect.to_owned());
        let query = login
            .url
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(query["client_id"], id);
        assert_eq!(query["redirect_uri"], redirect);
        assert_eq!(query["code_challenge_method"], "S256");
        assert_eq!(query["state"], login.state);
    }

    #[cfg(windows)]
    #[test]
    fn credentials_are_protected_for_the_current_windows_user() -> Result<()> {
        let root = tempfile::tempdir()?;
        let client_id = "11b9bf5b-fe5a-402c-9b1c-173a545c9aef";
        let path = account_path(root.path());
        let saved = SavedAccount {
            client_id: client_id.into(),
            username: "CachedPlayer".into(),
            uuid: "5627dd98e6be3c21b8a8e92344183641".into(),
            access_token: "sample-access-token".into(),
            refresh_token: "sample-refresh-token".into(),
            expires: i64::MAX,
        };
        let token = serde_json::to_vec(&saved)?;
        let protected = crypt(&token, true)?;
        assert_ne!(protected, token);
        write_atomic(&path, |file| Ok(file.write_all(&protected)?))?;
        assert_eq!(
            saved_username(root.path())?.as_deref(),
            Some("CachedPlayer")
        );
        let account = authorize(
            root.path(),
            client_id,
            |_| Err(anyhow!("cache opened the browser")),
            &Cancellation::default(),
        )?;
        assert_eq!(account.username(), saved.username);
        assert_eq!(account.access_token(), saved.access_token);
        assert_eq!(crypt(&protected, false)?, token);
        forget(root.path())?;
        assert!(!has_saved_account(root.path()));
        Ok(())
    }
}
