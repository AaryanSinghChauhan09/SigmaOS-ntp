#![forbid(unsafe_code)]
//! SigmaOS-ntp CLI — NTP client over the real SNTP backend.
//!
//!   ntp servers                  List configured servers
//!   ntp add <addr> [port N] [prefer]
//!   ntp remove <addr> [port N]
//!   ntp query <addr> [port N]    One-shot SNTP query (offset/delay/stratum)
//!   ntp sync                     Query all servers, step clock to best
//!   ntp status                   Client/server state after sync
//!   ntp conf                     Print the generated conf
//!
//! Env: SIGMAOS_NTP_CONF (default /etc/ntp.conf).

use std::process::ExitCode;

use ntp::{client_from_entries, sntp_query, NtpStore, ServerEntry};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-ntp: {msg}");
    ExitCode::FAILURE
}

const USAGE: &str = "usage: sigmaos-ntp <command>\n\
         \n\
         commands:\n\
         \x20 servers\n\
         \x20 add <addr> [port N] [prefer]\n\
         \x20 remove <addr> [port N]\n\
         \x20 query <addr> [port N]\n\
         \x20 sync\n\
         \x20 status\n\
         \x20 conf";

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn help() -> ! {
    println!("{USAGE}");
    std::process::exit(0);
}

fn store() -> NtpStore {
    NtpStore::system()
}

fn entries() -> Result<Vec<ServerEntry>, ExitCode> {
    store().list().map_err(fail)
}

fn parse_add_args(args: &[String]) -> Result<ServerEntry, String> {
    let addr = args.first().ok_or("missing address")?.clone();
    let mut port = 123u16;
    let mut prefer = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "port" => {
                port = args
                    .get(i + 1)
                    .and_then(|s| s.parse().ok())
                    .ok_or("port requires a number")?;
                i += 2;
            }
            "prefer" => {
                prefer = true;
                i += 1;
            }
            other => return Err(format!("unknown option {other:?}")),
        }
    }
    Ok(ServerEntry {
        address: addr,
        port,
        prefer,
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        help();
    }
    let store = store();
    match args[0].as_str() {
        "servers" => match entries() {
            Ok(list) => {
                if list.is_empty() {
                    println!("(no servers configured)");
                }
                for e in &list {
                    println!(
                        "{}\tport {}{}",
                        e.address,
                        e.port,
                        if e.prefer { "\tprefer" } else { "" }
                    );
                }
                ExitCode::SUCCESS
            }
            Err(c) => c,
        },
        "conf" => match std::fs::read_to_string(store.conf_path()) {
            Ok(c) => {
                print!("{c}");
                ExitCode::SUCCESS
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                println!("# (no servers configured)");
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        "add" => match parse_add_args(&args[1..]) {
            Ok(entry) => match store.add(&entry) {
                Ok(()) => {
                    println!("added {}:{}", entry.address, entry.port);
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            },
            Err(e) => fail(e),
        },
        "remove" => {
            let Some(addr) = args.get(1) else {
                return fail("usage: remove <addr> [port N]");
            };
            let port: u16 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(123);
            match store.remove(addr, port) {
                Ok(true) => {
                    println!("removed {addr}:{port}");
                    ExitCode::SUCCESS
                }
                Ok(false) => fail(format!("server {addr}:{port} not found")),
                Err(e) => fail(e),
            }
        }
        "query" => {
            let Some(addr) = args.get(1) else {
                return fail("usage: query <addr> [port N]");
            };
            let port: u16 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(123);
            match sntp_query(addr, port) {
                Ok(r) => {
                    println!(
                        "{} offset={:+}ms delay={}ms stratum={}",
                        addr, r.offset_ms, r.delay_ms, r.stratum
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("{addr}:{port}: {e}")),
            }
        }
        "sync" => {
            let list = match entries() {
                Ok(l) => l,
                Err(c) => return c,
            };
            if list.is_empty() {
                return fail("no servers configured");
            }
            let mut client = client_from_entries(&list);
            match client.sync_time() {
                Ok(()) => {
                    let mut best: Option<(&ntp::NtpServer, i64)> = None;
                    for s in client.list_servers() {
                        if s.state == ntp::NtpServerState::Peer {
                            let score = s.offset.abs();
                            if best.is_none_or(|(_, b)| score < b) {
                                best = Some((s, score));
                            }
                        }
                    }
                    if let Some((s, _)) = best {
                        println!(
                            "synced via {} offset={:+}ms stratum={}",
                            s.address, s.offset, s.stratum
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "status" => {
            let list = match entries() {
                Ok(l) => l,
                Err(c) => return c,
            };
            if list.is_empty() {
                println!("no servers configured");
                return ExitCode::FAILURE;
            }
            let client = client_from_entries(&list);
            for s in client.list_servers() {
                println!(
                    "{}\t{}\tport {}\tstate {}",
                    s.server_id, s.address, s.port, s.state
                );
            }
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}
