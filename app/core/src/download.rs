//! Fetches files, and makes sure that they are the right ones.
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

/// A file to fetch, and what it has to be like.
#[derive(PartialEq, Debug)]
pub struct Remote<'a> {
    pub name: &'a str,
    pub url: &'a str,
    /// The same file somewhere else, for when it cannot be had from `url`.
    pub spare: Option<&'a str>,
    pub size: u64,
    pub sha256: &'a str,
}

pub fn agent() -> ureq::Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .http_status_as_error(false)
        .user_agent("Chvox")
        .timeout_connect(Some(Duration::from_secs(10)))
        .build()
        .new_agent()
}

/// Fetches a file into `folder`, carrying on from where an interrupted download stopped. It only gets
/// its final name once checked. `done` goes up by its size.
pub fn fetch(
    agent: &ureq::Agent,
    folder: &Path,
    wanted: &Remote,
    done: &AtomicU64,
) -> Result<(), String> {
    let before = done.load(Relaxed);
    let result = fetch_from(wanted.url, agent, folder, wanted, done);
    match wanted.spare {
        Some(spare) if result.is_err() => {
            done.store(before, Relaxed);
            fetch_from(spare, agent, folder, wanted, done)
        }
        _ => result,
    }
}

fn fetch_from(
    url: &str,
    agent: &ureq::Agent,
    folder: &Path,
    wanted: &Remote,
    done: &AtomicU64,
) -> Result<(), String> {
    let part = folder.join(format!("{}.part", wanted.name));
    let disk = |e: io::Error| format!("Could not save {}: {e}", wanted.name);
    let network =
        |e: &dyn std::fmt::Display| format!("The download stopped: {e}. Try again to carry on.");
    let before = done.load(Relaxed);

    let mut hash = Sha256::new();
    let mut have = 0;
    if let Ok(mut file) = File::open(&part) {
        have = io::copy(&mut file, &mut hash).map_err(disk)?;
        if have > wanted.size {
            (have, hash) = (0, Sha256::new());
        }
    }
    if have < wanted.size {
        let mut request = agent.get(url);
        if have > 0 {
            request = request.header("Range", format!("bytes={have}-"));
        }
        let config = request
            .config()
            .timeout_per_read(Some(Duration::from_secs(30)));
        let reply = config.build().call().map_err(|e| network(&e))?;
        match reply.status().as_u16() {
            206 if have > 0 => {}
            200 => (have, hash) = (0, Sha256::new()), // the server is sending it all again
            status => return Err(network(&format!("the server answered {status}"))),
        }
        done.store(before + have, Relaxed);
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(have == 0)
            .open(&part)
            .map_err(disk)?;
        file.set_len(have).map_err(disk)?;
        io::Seek::seek(&mut file, io::SeekFrom::End(0)).map_err(disk)?;
        // One byte over the limit, so a reply that is too long is noticed rather than cut to fit.
        let mut reply = reply
            .into_body()
            .into_with_config()
            .limit(u64::MAX)
            .reader()
            .take(wanted.size - have + 1);
        let mut buffer = vec![0; 1 << 17];
        loop {
            let n = reply.read(&mut buffer).map_err(|e| network(&e))?;
            if n == 0 {
                break;
            }
            file.write_all(&buffer[..n]).map_err(disk)?;
            hash.update(&buffer[..n]);
            have += n as u64;
            done.store(before + have, Relaxed);
        }
        file.sync_all().map_err(disk)?;
    }
    if have < wanted.size {
        return Err(network(&"the connection was cut off"));
    }
    let found: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if found != wanted.sha256 {
        let _ = fs::remove_file(&part);
        return Err(format!(
            "{} arrived damaged and was thrown away. Try again.",
            wanted.name
        ));
    }
    done.store(before + wanted.size, Relaxed); // also if all of it was here already, only not yet checked
    fs::rename(&part, folder.join(wanted.name)).map_err(disk)
}
