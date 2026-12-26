/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The part of the organization's policy that every program obeys: which servers may be used. The app
// reads the rest of the file, in its own `policy` module.

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

// Third Party Imports
use http::Uri;
use serde::Deserialize;

// Local Imports

/* === Constants === */

const SERVER_DENIED: &str = "Your organization does not allow connections to this server.";

/* === Structs === */

/// The servers the organization allows, and whether this device may share its graphs.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Servers {
    pub allow: Option<Vec<String>>,
    pub share_from_this_pc: Option<bool>,
}

/// The policy file as a program without a window reads it. A section it does not know is an error, as
/// in the app, so a misspelled restriction is never one that silently does not apply.
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(dead_code, reason = "the app applies these sections")]
struct File {
    plugins: toml::Table,
    servers: Servers,
    updates: toml::Table,
    agents: toml::Table,
    settings: toml::Table,
}

/* === Implementations === */

impl Servers {
    /// No server at all, for a policy that cannot be read.
    pub fn none() -> Self {
        Self {
            allow: Some(Vec::new()),
            ..Self::default()
        }
    }

    /// Checks the host names and patterns, and puts them in the form [`Self::check`] compares.
    pub fn normalize(&mut self) -> Result<(), String> {
        for host in self.allow.iter_mut().flatten() {
            host.make_ascii_lowercase();
            if !valid_host(host.strip_prefix("*.").unwrap_or(host)) {
                return Err(format!("Invalid server host {host}"));
            }
        }
        Ok(())
    }

    /// Whether the server at `url` may be used.
    pub fn check(&self, url: &str) -> Result<(), String> {
        let Some(allowed) = &self.allow else { return Ok(()) };
        if let Some(host) = web_host(url)
            && allowed.iter().any(|pattern| matches_host(pattern, &host))
        {
            return Ok(());
        }
        Err(SERVER_DENIED.into())
    }
}

/* === Public Functions === */

/// Where the administrator's policy file is.
pub fn location() -> PathBuf {
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("KASTALIA_POLICY") {
        return path.into();
    }
    #[cfg(windows)]
    let folder = crate::known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_ProgramData)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
        .join("Kastalia");
    #[cfg(target_os = "macos")]
    let folder = PathBuf::from("/Library/Application Support/Kastalia");
    #[cfg(not(any(windows, target_os = "macos")))]
    let folder = PathBuf::from("/etc/kastalia");
    folder.join("policy.toml")
}

/// Whether the organization allows this program to use the server at `url`.
pub fn check_server(url: &str) -> Result<(), String> {
    file().servers.check(url)
}

/// The Graph Library folder the organization set, if it did.
pub fn library() -> Option<PathBuf> {
    file().settings.get("library")?.as_str().map(PathBuf::from)
}

/// The host a web address names, read the way the transport reads it. A tunnel address has none.
pub fn web_host(url: &str) -> Option<String> {
    let uri = url.parse::<Uri>().ok()?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) || uri.authority()?.as_str().contains('@') {
        return None;
    }
    let host = uri.host()?.trim_end_matches('.').to_ascii_lowercase();
    (valid_host(&host) || host.parse::<std::net::Ipv6Addr>().is_ok()).then_some(host)
}

/* === Private Functions === */

fn file() -> &'static File {
    static FILE: OnceLock<File> = OnceLock::new();
    FILE.get_or_init(|| read(&location()))
}

/// The policy at `path`. No file means no policy; one that cannot be read allows no server.
fn read(path: &Path) -> File {
    let text = match std::fs::read_to_string(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return File::default(),
        text => text.map_err(|error| error.to_string()),
    };
    let parsed = text.and_then(|text| {
        let mut file: File = toml::from_str(&text).map_err(|error| error.to_string())?;
        file.servers.normalize()?;
        Ok(file)
    });
    parsed.unwrap_or_else(|error| {
        tracing::warn!(%error, path = %path.display(), "cannot read the organization policy; server connections are blocked");
        File {
            servers: Servers::none(),
            ..File::default()
        }
    })
}

fn valid_host(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

fn matches_host(pattern: &str, host: &str) -> bool {
    match pattern.strip_prefix('*') {
        Some(suffix) => host.len() > suffix.len() && host.ends_with(suffix),
        None => host == pattern,
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_policy_limits_servers_and_a_broken_one_allows_none() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("policy.toml");
        let allows = |path: &Path, url: &str| read(path).servers.check(url).is_ok();
        assert!(allows(&path, "https://any.example"), "no file means no policy");
        std::fs::write(&path, "[servers]\nallow = ['*.Example.org']\n[updates]\nmode = 'off'\n[settings]\nlibrary = '/graphs'").unwrap();
        assert!(allows(&path, "https://sync.example.org") && !allows(&path, "https://any.example"));
        assert_eq!(read(&path).settings.get("library").and_then(|library| library.as_str()), Some("/graphs"));
        for broken in ["[server]\nallow = []", "servers.host = 'a'", "servers.allow = ['*example.org']", "not toml"] {
            std::fs::write(&path, broken).unwrap();
            assert!(!allows(&path, "https://sync.example.org"), "{broken}");
        }
        assert!(!allows(folder.path(), "https://sync.example.org"), "an unreadable file blocks");
    }
}
