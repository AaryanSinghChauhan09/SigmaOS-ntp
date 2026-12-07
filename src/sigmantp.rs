// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (c) 2026 SigmaOS Contributors

//! SigmaNTP - System NTP Client
//!
//! SigmaNTP provides system NTP client functionality for SigmaOS, SigmaOS-native component

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

/// NTP server state
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NtpServerState {
    /// Candidate
    Candidate,
    /// Peer
    Peer,
    /// Server
    Server,
}

impl fmt::Display for NtpServerState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NtpServerState::Candidate => write!(f, "candidate"),
            NtpServerState::Peer => write!(f, "peer"),
            NtpServerState::Server => write!(f, "server"),
        }
    }
}

/// NTP server
#[derive(Debug, Clone)]
pub struct NtpServer {
    /// Server ID
    pub server_id: String,
    /// Server address
    pub address: String,
    /// Port
    pub port: u16,
    /// State
    pub state: NtpServerState,
    /// Offset in milliseconds
    pub offset: i64,
    /// Stratum level
    pub stratum: u8,
}

impl NtpServer {
    /// Create a new NTP server
    pub fn new(server_id: String, address: String, port: u16) -> Self {
        Self {
            server_id,
            address,
            port,
            state: NtpServerState::Candidate,
            offset: 0,
            stratum: 0,
        }
    }

    /// Set state
    pub fn with_state(mut self, state: NtpServerState) -> Self {
        self.state = state;
        self
    }

    /// Set offset
    pub fn with_offset(mut self, offset: i64) -> Self {
        self.offset = offset;
        self
    }

    /// Set stratum
    pub fn with_stratum(mut self, stratum: u8) -> Self {
        self.stratum = stratum;
        self
    }
}

/// SigmaNTP - System NTP Client
pub struct SigmaNTP {
    /// NTP servers (server_id -> server)
    servers: BTreeMap<String, NtpServer>,
    /// Running state
    running: bool,
    /// Server counter
    server_counter: u32,
}

impl SigmaNTP {
    /// Create a new SigmaNTP instance
    pub fn new() -> Self {
        Self {
            servers: BTreeMap::new(),
            running: false,
            server_counter: 0,
        }
    }

    /// Start the NTP client
    pub fn start(&mut self) {
        self.running = true;
    }

    /// Stop the NTP client
    pub fn stop(&mut self) {
        self.running = false;
    }

    /// Check if the client is running
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Add an NTP server
    pub fn add_server(&mut self, server: NtpServer) -> Result<(), String> {
        if self.servers.contains_key(&server.server_id) {
            return Err(format!("Server '{}' already exists", server.server_id));
        }

        self.servers.insert(server.server_id.clone(), server);
        self.server_counter += 1;
        Ok(())
    }

    /// Remove an NTP server
    pub fn remove_server(&mut self, server_id: &str) -> Result<(), String> {
        if self.servers.remove(server_id).is_none() {
            return Err(format!("Server '{}' not found", server_id));
        }
        Ok(())
    }

    /// Sync time with NTP servers via SNTP (UDP/123).
    ///
    /// Queries every configured server, records each server's clock
    /// offset and stratum, promotes reachable servers to `Peer`, then
    /// steps the system clock to the best (lowest |offset|) server's
    /// time when `date` is available. Returns an error only when no
    /// configured server answers.
    pub fn sync_time(&mut self) -> Result<(), String> {
        if !self.running {
            return Err("SigmaNTP not running".to_string());
        }
        if self.servers.is_empty() {
            return Err("no NTP servers configured".to_string());
        }

        let mut best: Option<(i64, String)> = None; // (|offset_ms|, server_id)
        let mut reachable = 0usize;
        for server in self.servers.values_mut() {
            match sntp_query(&server.address, server.port) {
                Ok(reply) => {
                    server.offset = reply.offset_ms;
                    server.stratum = reply.stratum;
                    server.state = NtpServerState::Peer;
                    reachable += 1;
                    let score = reply.offset_ms.abs();
                    if best.as_ref().is_none_or(|(s, _)| score < *s) {
                        best = Some((score, server.server_id.clone()));
                    }
                }
                Err(_) => {
                    // Keep the previous state/offset; an unreachable
                    // server does not erase history.
                }
            }
        }

        if reachable == 0 {
            return Err("no reachable NTP servers".to_string());
        }

        // Step the clock to the best server's corrected time.
        let best_id = best.map(|(_, id)| id).unwrap_or_default();
        if let Some(server) = self.servers.get(&best_id) {
            apply_clock_offset(server.offset);
        }
        Ok(())
    }

    /// Get an NTP server
    pub fn get_server(&self, server_id: &str) -> Option<&NtpServer> {
        self.servers.get(server_id)
    }

    /// List all servers
    pub fn list_servers(&self) -> Vec<&NtpServer> {
        self.servers.values().collect()
    }

    /// List servers by state
    pub fn list_by_state(&self, state: NtpServerState) -> Vec<&NtpServer> {
        self.servers.values().filter(|s| s.state == state).collect()
    }

    /// Get server count
    pub fn server_count(&self) -> usize {
        self.servers.len()
    }

    /// Get NTP client statistics
    pub fn ntp_stats(&self) -> BTreeMap<String, String> {
        let mut stats = BTreeMap::new();
        stats.insert("total_servers".to_string(), self.server_count().to_string());
        stats.insert(
            "peer_servers".to_string(),
            self.list_by_state(NtpServerState::Peer).len().to_string(),
        );
        stats.insert(
            "server_servers".to_string(),
            self.list_by_state(NtpServerState::Server).len().to_string(),
        );
        stats.insert("running".to_string(), self.running.to_string());
        stats
    }
}

impl Default for SigmaNTP {
    fn default() -> Self {
        Self::new()
    }
}

/// Global SigmaNTP instance
static SIGMANTP_INSTANCE: std::sync::OnceLock<std::sync::Mutex<SigmaNTP>> =
    std::sync::OnceLock::new();

/// Initialize the global SigmaNTP instance
pub fn init_sigmantp() {
    let _ = SIGMANTP_INSTANCE.set(std::sync::Mutex::new(SigmaNTP::new()));
}

/// Get the global SigmaNTP instance
pub fn get_sigmantp() -> Option<std::sync::MutexGuard<'static, SigmaNTP>> {
    SIGMANTP_INSTANCE.get().and_then(|m| m.lock().ok())
}

/// Convenience function to sync time
pub fn sync_ntp_time() -> Result<(), String> {
    if let Some(mut ntp) = get_sigmantp() {
        ntp.sync_time()
    } else {
        Err("SigmaNTP not initialized".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ntp_server_state_display() {
        assert_eq!(NtpServerState::Candidate.to_string(), "candidate");
        assert_eq!(NtpServerState::Server.to_string(), "server");
    }

    #[test]
    fn test_ntp_server() {
        let server = NtpServer::new("server1".to_string(), "pool.ntp.org".to_string(), 123)
            .with_state(NtpServerState::Server)
            .with_offset(5)
            .with_stratum(2);

        assert_eq!(server.server_id, "server1");
        assert_eq!(server.state, NtpServerState::Server);
        assert_eq!(server.offset, 5);
    }

    #[test]
    fn test_sigmantp() {
        let mut ntp = SigmaNTP::new();
        assert!(!ntp.is_running());
        ntp.start();
        assert!(ntp.is_running());
        ntp.stop();
        assert!(!ntp.is_running());
    }

    #[test]
    fn test_sigmantp_add_server() {
        let mut ntp = SigmaNTP::new();

        let server = NtpServer::new("server1".to_string(), "pool.ntp.org".to_string(), 123);

        assert!(ntp.add_server(server).is_ok());
        assert_eq!(ntp.server_count(), 1);
    }

    /// Spawn a minimal fake NTP server on localhost that answers one
    /// request with stratum 2 and current-time timestamps.
    fn spawn_fake_ntp() -> (String, u16) {
        let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = sock.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut buf = [0u8; 48];
            if let Ok((n, peer)) = sock.recv_from(&mut buf) {
                if n >= 48 {
                    let mut resp = [0u8; 48];
                    resp[0] = 0x24; // LI=0, VN=4, Mode=4 (server)
                    resp[1] = 2; // stratum
                                 // Echo originate timestamp (client transmit at 40).
                    resp[24..32].copy_from_slice(&buf[40..48]);
                    let t = unix_now_ticks();
                    write_ntp_ts(&mut resp, 32, t);
                    write_ntp_ts(&mut resp, 40, t);
                    let _ = sock.send_to(&resp, peer);
                }
            }
        });
        ("127.0.0.1".to_string(), port)
    }

    #[test]
    fn test_sigmantp_sync_time() {
        let (addr, port) = spawn_fake_ntp();
        let mut ntp = SigmaNTP::new();
        ntp.start();

        let server = NtpServer::new("local".to_string(), addr, port);
        ntp.add_server(server).unwrap();

        assert!(ntp.sync_time().is_ok());
        let s = ntp.get_server("local").unwrap();
        assert_eq!(s.state, NtpServerState::Peer);
        assert_eq!(s.stratum, 2);
    }

    #[test]
    fn test_sigmantp_sync_time_no_servers() {
        let mut ntp = SigmaNTP::new();
        ntp.start();
        assert!(ntp.sync_time().is_err());
    }

    #[test]
    fn test_sigmantp_sync_time_unreachable() {
        // Port 1 on localhost refuses immediately.
        let mut ntp = SigmaNTP::new();
        ntp.start();
        ntp.add_server(NtpServer::new(
            "dead".to_string(),
            "127.0.0.1".to_string(),
            1,
        ))
        .unwrap();
        let err = ntp.sync_time().unwrap_err();
        assert!(err.contains("no reachable"));
    }

    #[test]
    fn test_sigmantp_list_by_state() {
        let mut ntp = SigmaNTP::new();

        let server = NtpServer::new("server1".to_string(), "pool.ntp.org".to_string(), 123)
            .with_state(NtpServerState::Server);

        ntp.add_server(server).unwrap();

        let servers = ntp.list_by_state(NtpServerState::Server);
        assert_eq!(servers.len(), 1);
    }

    #[test]
    fn test_sigmantp_stats() {
        let mut ntp = SigmaNTP::new();

        let server = NtpServer::new("server1".to_string(), "pool.ntp.org".to_string(), 123)
            .with_state(NtpServerState::Server);

        ntp.add_server(server).unwrap();

        let stats = ntp.ntp_stats();
        assert_eq!(stats.get("total_servers"), Some(&"1".to_string()));
        assert_eq!(stats.get("server_servers"), Some(&"1".to_string()));
    }

    #[test]
    fn test_sync_ntp_time_convenience() {
        init_sigmantp();
        let (addr, port) = spawn_fake_ntp();

        {
            let mut ntp = get_sigmantp().unwrap();
            ntp.start();

            let server = NtpServer::new("local".to_string(), addr, port);
            ntp.add_server(server).unwrap();
        }

        let result = sync_ntp_time();
        assert!(result.is_ok());
    }
}

// ---------------------------------------------------------------------------
// SNTP (RFC 4330) client
// ---------------------------------------------------------------------------

const NTP_PACKET_LEN: usize = 48;
/// Seconds between the NTP epoch (1900-01-01) and the Unix epoch.
const NTP_UNIX_EPOCH_DELTA: i64 = 2_208_988_800;

/// Result of a single SNTP exchange.
#[derive(Debug, Clone, Copy)]
pub struct SntpReply {
    /// Server clock offset relative to local clock, in milliseconds.
    pub offset_ms: i64,
    /// Round-trip delay, in milliseconds.
    pub delay_ms: i64,
    /// Stratum reported by the server.
    pub stratum: u8,
}

/// NTP timestamp as fixed-point ticks: `secs << 32 | frac`.
type NtpTicks = i128;

fn unix_now_ticks() -> NtpTicks {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64 + NTP_UNIX_EPOCH_DELTA;
    let frac = ((now.subsec_nanos() as u64) << 32) / 1_000_000_000;
    ((secs as i128) << 32) | frac as i128
}

fn read_ntp_ts(b: &[u8], off: usize) -> NtpTicks {
    // NTP timestamp seconds are UNSIGNED 32-bit (RFC 5905) — values past
    // 2^31 are normal (NTP seconds passed int32 range in 2036, and the
    // 1900 epoch offset already puts "now" above 2^31).
    let secs = u32::from_be_bytes(b[off..off + 4].try_into().unwrap()) as i128;
    let frac = u32::from_be_bytes(b[off + 4..off + 8].try_into().unwrap()) as i128;
    (secs << 32) | frac
}

fn write_ntp_ts(b: &mut [u8], off: usize, ticks: NtpTicks) {
    let secs = (ticks >> 32) as u32;
    let frac = (ticks & 0xFFFF_FFFF) as u32;
    b[off..off + 4].copy_from_slice(&secs.to_be_bytes());
    b[off + 4..off + 8].copy_from_slice(&frac.to_be_bytes());
}

/// Query one NTP server and return its clock offset/delay/stratum.
///
/// Sends a 48-byte client request (LI=0, VN=3, Mode=3) and computes
/// the offset as `((t2 - t1) + (t3 - t4)) / 2` per RFC 4330.
pub fn sntp_query(address: &str, port: u16) -> Result<SntpReply, String> {
    use std::net::ToSocketAddrs;
    use std::time::Duration;

    let timeout = Duration::from_secs(3);
    // Resolve first so we can bind a socket in the destination's address
    // family — hostnames may resolve to IPv6.
    let dest_str = format!("{address}:{port}");
    let dest = dest_str
        .to_socket_addrs()
        .map_err(|e| format!("resolve {dest_str}: {e}"))?
        .next()
        .ok_or_else(|| format!("no address for {dest_str}"))?;
    let bind_addr: &str = if dest.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let sock = std::net::UdpSocket::bind(bind_addr).map_err(|e| format!("bind: {e}"))?;
    sock.set_read_timeout(Some(timeout))
        .map_err(|e| format!("set timeout: {e}"))?;
    sock.set_write_timeout(Some(timeout))
        .map_err(|e| format!("set timeout: {e}"))?;

    // Build request: version 3, mode 3 (client), transmit timestamp set.
    let mut req = [0u8; NTP_PACKET_LEN];
    req[0] = 0x1B; // LI=0, VN=3, Mode=3
    let t1 = unix_now_ticks();
    write_ntp_ts(&mut req, 40, t1);

    sock.send_to(&req, dest).map_err(|e| format!("send: {e}"))?;

    let mut resp = [0u8; NTP_PACKET_LEN];
    let (n, _) = sock
        .recv_from(&mut resp)
        .map_err(|e| format!("recv: {e}"))?;
    if n < NTP_PACKET_LEN {
        return Err(format!("short NTP reply: {n} bytes"));
    }
    let t4 = unix_now_ticks();

    let stratum = resp[1];
    if stratum == 0 {
        return Err("Kiss-o'-death or unsynchronized server".into());
    }

    // t2 = server receive timestamp (offset 32), t3 = server transmit (40).
    // The server echoes our transmit timestamp at offset 24; use our
    // recorded t1 (equivalent and immune to middlebox rewriting).
    let t2 = read_ntp_ts(&resp, 32);
    let t3 = read_ntp_ts(&resp, 40);

    // offset = ((t2 - t1) + (t3 - t4)) / 2   (in 2^-32 s ticks)
    let offset_ticks = ((t2 - t1) + (t3 - t4)) / 2;
    let delay_ticks = (t4 - t1) - (t3 - t2);

    const TICKS_PER_MS: i128 = (1i128 << 32) / 1000;
    Ok(SntpReply {
        offset_ms: (offset_ticks / TICKS_PER_MS) as i64,
        delay_ms: (delay_ticks / TICKS_PER_MS) as i64,
        stratum,
    })
}

/// Best-effort clock step: `date -s @<epoch>` with the local time
/// shifted by `offset_ms`. No-op (returns false) when the command is
/// unavailable or the caller lacks privilege — measurement results
/// are unaffected.
fn apply_clock_offset(offset_ms: i64) -> bool {
    use std::time::Duration;
    let now = std::time::SystemTime::now();
    let target = if offset_ms >= 0 {
        now + Duration::from_millis(offset_ms as u64)
    } else {
        now.checked_sub(Duration::from_millis((-offset_ms) as u64))
            .unwrap_or(now)
    };
    let epoch = target
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    std::process::Command::new("date")
        .args(["-s", &format!("@{epoch}")])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|st| st.success())
        .unwrap_or(false)
}
