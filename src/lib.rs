#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-ntp: NTP client configuration and SNTP synchronization.
//!
//! Wraps the real SNTP client in [`sigmantp`] with an ntpd/chrony-style
//! `server <addr> [port N]` configuration file (Debian `ntp.conf` /
//! chrony `sources` conventions). The store persists only server
//! definitions; runtime offsets/strata live in the client.

/// Real SNTP (RFC 4330) client: UDP/123 queries, offset/delay math,
/// clock stepping via `date`.
pub mod sigmantp;

pub use sigmantp::{sntp_query, NtpServer, NtpServerState, SigmaNTP, SntpReply};

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// One `server` directive from the config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerEntry {
    pub address: String,
    pub port: u16,
    /// Optional `prefer` flag (chrony-style hint; informational only).
    pub prefer: bool,
}

/// Parse ntp.conf-style text into server entries.
///
/// Recognized directives: `server <addr> [port N] [prefer]`,
/// `pool <addr> [port N]` (treated identically — SigmaOS resolves
/// pools upstream), comments (`#`) and blank lines skipped.
pub fn parse_conf(text: &str) -> Vec<ServerEntry> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut it = line.split_whitespace();
        let directive = it.next().unwrap_or("");
        if directive != "server" && directive != "pool" {
            continue;
        }
        let Some(addr) = it.next() else { continue };
        let mut port = 123u16;
        let mut prefer = false;
        let mut rest: Vec<&str> = it.collect();
        // Options may appear in any order.
        let mut i = 0;
        while i < rest.len() {
            match rest[i] {
                "port" => {
                    if let Some(p) = rest.get(i + 1).and_then(|s| s.parse().ok()) {
                        port = p;
                        i += 2;
                        continue;
                    }
                }
                "prefer" => {
                    prefer = true;
                    i += 1;
                    continue;
                }
                _ => {}
            }
            i += 1;
        }
        rest.clear();
        out.push(ServerEntry {
            address: addr.to_string(),
            port,
            prefer,
        });
    }
    out
}

/// Render server entries back to conf text.
pub fn render_conf(entries: &[ServerEntry]) -> String {
    let mut out = String::from(
        "# SigmaOS NTP configuration\n\
         # Managed by sigmaos-ntp; do not edit by hand.\n",
    );
    for e in entries {
        out.push_str(&format!("server {}", e.address));
        if e.port != 123 {
            out.push_str(&format!(" port {}", e.port));
        }
        if e.prefer {
            out.push_str(" prefer");
        }
        out.push('\n');
    }
    out
}

/// Validate a server address/hostname shape (no whitespace, sane length).
pub fn valid_server_addr(addr: &str) -> bool {
    !addr.is_empty()
        && addr.len() <= 253
        && addr
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
}

/// Persistent store for the NTP server list.
pub struct NtpStore {
    conf_path: PathBuf,
}

impl NtpStore {
    pub fn new(conf_path: impl Into<PathBuf>) -> Self {
        Self {
            conf_path: conf_path.into(),
        }
    }

    /// Default system path (env-overridable).
    pub fn system() -> Self {
        let path = std::env::var("SIGMAOS_NTP_CONF").unwrap_or_else(|_| "/etc/ntp.conf".into());
        Self::new(path)
    }

    pub fn conf_path(&self) -> &Path {
        &self.conf_path
    }

    fn read(&self) -> io::Result<String> {
        match fs::read_to_string(&self.conf_path) {
            Ok(s) => Ok(s),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(e),
        }
    }

    pub fn list(&self) -> io::Result<Vec<ServerEntry>> {
        Ok(parse_conf(&self.read()?))
    }

    /// Add a server; replaces an existing entry with the same address+port.
    pub fn add(&self, entry: &ServerEntry) -> io::Result<()> {
        if !valid_server_addr(&entry.address) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid server address {:?}", entry.address),
            ));
        }
        if entry.port == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid port"));
        }
        let mut entries = self.list()?;
        entries.retain(|e| !(e.address == entry.address && e.port == entry.port));
        entries.push(entry.clone());
        self.write(&entries)
    }

    pub fn remove(&self, address: &str, port: u16) -> io::Result<bool> {
        let mut entries = self.list()?;
        let before = entries.len();
        entries.retain(|e| !(e.address == address && e.port == port));
        if entries.len() == before {
            return Ok(false);
        }
        self.write(&entries)?;
        Ok(true)
    }

    fn write(&self, entries: &[ServerEntry]) -> io::Result<()> {
        if let Some(parent) = self.conf_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.conf_path.with_extension("conf.tmp");
        fs::write(&tmp, render_conf(entries))?;
        fs::rename(&tmp, &self.conf_path)
    }
}

/// Build a running [`SigmaNTP`] client from stored server entries.
pub fn client_from_entries(entries: &[ServerEntry]) -> SigmaNTP {
    let mut client = SigmaNTP::new();
    client.start();
    for (i, e) in entries.iter().enumerate() {
        let id = format!("server{}", i + 1);
        let mut srv = NtpServer::new(id, e.address.clone(), e.port);
        if e.prefer {
            srv = srv.with_state(NtpServerState::Server);
        }
        // Duplicate addresses are rejected by add_server; skip on conflict.
        let _ = client.add_server(srv);
    }
    client
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_server_lines() {
        let conf = "# comment\nserver pool.ntp.org\nserver 10.0.0.1 port 8123 prefer\n\
                    pool 0.debian.pool.ntp.org iburst\nrestrict default\n";
        let entries = parse_conf(conf);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].address, "pool.ntp.org");
        assert_eq!(entries[0].port, 123);
        assert!(!entries[0].prefer);
        assert_eq!(entries[1].port, 8123);
        assert!(entries[1].prefer);
        assert_eq!(entries[2].address, "0.debian.pool.ntp.org");
    }

    #[test]
    fn render_roundtrip() {
        let entries = vec![
            ServerEntry {
                address: "a.example.com".into(),
                port: 123,
                prefer: false,
            },
            ServerEntry {
                address: "10.1.2.3".into(),
                port: 8123,
                prefer: true,
            },
        ];
        let parsed = parse_conf(&render_conf(&entries));
        assert_eq!(parsed, entries);
    }

    #[test]
    fn store_add_remove() {
        let dir = std::env::temp_dir().join(format!("sntp-{}", std::process::id()));
        let store = NtpStore::new(dir.join("ntp.conf"));
        store
            .add(&ServerEntry {
                address: "ntp.example.com".into(),
                port: 123,
                prefer: false,
            })
            .unwrap();
        store
            .add(&ServerEntry {
                address: "10.0.0.5".into(),
                port: 123,
                prefer: true,
            })
            .unwrap();
        assert_eq!(store.list().unwrap().len(), 2);
        // Re-add same address replaces, not duplicates.
        store
            .add(&ServerEntry {
                address: "10.0.0.5".into(),
                port: 123,
                prefer: false,
            })
            .unwrap();
        let list = store.list().unwrap();
        assert_eq!(list.len(), 2);
        assert!(
            !list
                .iter()
                .find(|e| e.address == "10.0.0.5")
                .unwrap()
                .prefer
        );
        assert!(store.remove("ntp.example.com", 123).unwrap());
        assert_eq!(store.list().unwrap().len(), 1);
        assert!(!store.remove("missing", 123).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_rejects_bad_addr() {
        let dir = std::env::temp_dir().join(format!("sntp-bad-{}", std::process::id()));
        let store = NtpStore::new(dir.join("ntp.conf"));
        let res = store.add(&ServerEntry {
            address: "bad addr!".into(),
            port: 123,
            prefer: false,
        });
        assert!(res.is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn client_from_entries_builds() {
        let entries = vec![ServerEntry {
            address: "127.0.0.1".into(),
            port: 123,
            prefer: false,
        }];
        let client = client_from_entries(&entries);
        assert!(client.is_running());
        assert_eq!(client.server_count(), 1);
    }
}
