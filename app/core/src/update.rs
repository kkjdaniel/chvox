//! Newer versions of Chvox: looks for one on GitHub, and puts it in the place of this one.
//!
//! `check` as the app starts -> `prepare` while it goes on running -> `swap` as it closes.
use crate::download::{Remote, agent, fetch};
use crate::{settings, system};
use serde_json::Value;
use std::ffi::OsString;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/kkjdaniel/chvox/releases/latest";
/// Where people can download it themselves.
pub const PAGE: &str = "https://github.com/kkjdaniel/chvox/releases/latest";

/// Added to the app's name, for the new version until it is swapped in, and for the old one after that.
const NEW: &str = ".update";
const OLD: &str = ".replaced";

/// The app that a new version is waiting beside.
static READY: Mutex<Option<PathBuf>> = Mutex::new(None);

/// A version newer than this one.
pub struct Release {
    pub version: String,
    /// The app to replace. None if that is not possible, such as in a folder that only an administrator
    /// can change, or on a Mac when it was never moved out of the downloads.
    pub app: Option<PathBuf>,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

/// The latest release, if it is newer than this version. Being offline is normal, and nothing else that
/// can go wrong here is worth interrupting anyone for, so problems are ignored.
pub fn check() -> Option<Release> {
    let request = agent()
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .config()
        .timeout_global(Some(Duration::from_secs(30)))
        .build();
    let mut reply = request.call().ok()?;
    if reply.status() != 200 {
        return None;
    }
    let latest = serde_json::from_str(&reply.body_mut().read_to_string().ok()?).ok()?;
    let app = system::app().filter(|app| can_replace(app));
    from_json(&latest, env!("CARGO_PKG_VERSION"), app)
}

fn from_json(latest: &Value, current: &str, app: Option<PathBuf>) -> Option<Release> {
    let version = latest["tag_name"].as_str()?.trim_start_matches('v');
    if numbers(version)? <= numbers(current)? {
        return None;
    }
    let files = latest["assets"].as_array()?;
    let file = files.iter().find(|file| file["name"] == system::DOWNLOAD)?;
    Some(Release {
        version: version.into(),
        app,
        url: file["browser_download_url"].as_str()?.into(),
        size: file["size"].as_u64()?,
        sha256: file["digest"].as_str()?.strip_prefix("sha256:")?.into(),
    })
}

/// The numbers of a version such as 0.2.0, which compare in the right order.
fn numbers(version: &str) -> Option<[u64; 3]> {
    let numbers: Result<Vec<u64>, _> = version.split('.').map(str::parse).collect();
    numbers.ok()?.try_into().ok()
}

fn beside(app: &Path, ending: &str) -> PathBuf {
    let mut name = OsString::from(app);
    name.push(ending);
    name.into()
}

fn can_replace(app: &Path) -> bool {
    let trial = beside(app, NEW);
    File::create(&trial).is_ok() && fs::remove_file(trial).is_ok()
}

fn folder() -> PathBuf {
    settings::folder().join("update")
}

/// An app is a folder on a Mac, and a file elsewhere.
fn remove(path: &Path) {
    let _ = match path.is_dir() {
        true => fs::remove_dir_all(path),
        false => fs::remove_file(path),
    };
}

/// Clears away what the last update left behind. Only for the one copy that is running.
pub fn tidy() {
    remove(&folder());
    if let Some(app) = system::app() {
        remove(&beside(&app, NEW));
        remove(&beside(&app, OLD));
    }
}

/// Fetches a release and puts it beside the app, ready for `swap`.
pub fn prepare(release: &Release, app: &Path, done: &AtomicU64) -> Result<(), String> {
    let folder = folder();
    let failed = |e: std::io::Error| format!("Could not save the new version: {e}");
    fs::create_dir_all(&folder).map_err(failed)?;
    let file = Remote {
        name: system::DOWNLOAD,
        url: &release.url,
        spare: None,
        size: release.size,
        sha256: &release.sha256,
    };
    fetch(&agent(), &folder, &file, done)?;
    let new = beside(app, NEW);
    remove(&new);
    let unpacked = system::unpack(&folder.join(system::DOWNLOAD), &new);
    remove(&folder);
    if let Err(problem) = unpacked {
        remove(&new);
        return Err(failed(problem));
    }
    *READY.lock().unwrap() = Some(app.into());
    Ok(())
}

/// Puts the new version in the place of this one, if there is one ready. Called as the app closes, so that
/// it never runs with its own files changed.
pub fn swap() {
    if let Some(app) = READY.lock().unwrap().take() {
        put_in_place(&app);
    }
}

/// The old one is only moved away, as Windows does not delete a program that is running. `tidy` does later.
fn put_in_place(app: &Path) {
    let old = beside(app, OLD);
    if fs::rename(app, &old).is_ok() && fs::rename(beside(app, NEW), app).is_err() {
        let _ = fs::rename(&old, app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn latest(tag: &str) -> Value {
        let file = |name: &str| {
            json!({
                "name": name,
                "browser_download_url": format!("https://example.com/{name}"),
                "size": 5,
                "digest": "sha256:abc",
            })
        };
        let files = ["Chvox.exe", "Chvox.dmg", "Chvox-linux-x64"].map(file);
        json!({"tag_name": tag, "assets": files})
    }

    #[test]
    fn only_newer_versions_are_offered() {
        let offered = |tag: &str| from_json(&latest(tag), "0.9.1", None).map(|r| r.version);
        assert_eq!(offered("v0.10.0").as_deref(), Some("0.10.0"));
        assert_eq!(offered("v1.0.0").as_deref(), Some("1.0.0"));
        for old in ["v0.9.1", "v0.9.0", "v0.2.30", "v1.0.0-beta", "nightly", ""] {
            assert_eq!(offered(old), None, "{old}");
        }
    }

    #[test]
    fn a_release_gives_the_file_for_this_system() {
        let release = from_json(&latest("v1.0.0"), "0.9.1", None).unwrap();
        assert!(release.url.ends_with(system::DOWNLOAD));
        assert_eq!((release.size, release.sha256.as_str()), (5, "abc"));
    }

    #[test]
    fn a_release_that_cannot_be_checked_is_not_offered() {
        let mut unknown = latest("v1.0.0");
        for file in unknown["assets"].as_array_mut().unwrap() {
            file["digest"] = Value::Null;
        }
        assert!(from_json(&unknown, "0.9.1", None).is_none());
        assert!(from_json(&json!({"message": "Not Found"}), "0.9.1", None).is_none());
    }

    /// An app called `name` in a folder of its own.
    fn pretend(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("chvox-{}-{name}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let app = folder.join("Chvox.exe");
        fs::write(&app, "old").unwrap();
        app
    }

    #[test]
    fn the_new_version_takes_the_place_of_the_old() {
        let app = pretend("swapped");
        assert!(can_replace(&app));
        fs::write(beside(&app, NEW), "new").unwrap();
        put_in_place(&app);
        assert_eq!(fs::read_to_string(&app).unwrap(), "new");
        assert_eq!(fs::read_to_string(beside(&app, OLD)).unwrap(), "old");
        remove(app.parent().unwrap());
    }

    #[test]
    fn the_old_version_stays_if_the_new_one_is_gone() {
        let app = pretend("kept");
        put_in_place(&app);
        assert_eq!(fs::read_to_string(&app).unwrap(), "old");
        remove(app.parent().unwrap());
    }
}
