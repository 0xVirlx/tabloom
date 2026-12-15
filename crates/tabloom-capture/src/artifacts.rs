//! Temporary artifacts: the latest screenshot of a tab, in a folder tabloom owns and cleans up by itself.
//!
//! A screenshot by default neither attaches a large image to an agent's context nor writes into the user's folders: the
//! pixels go to `$XDG_CACHE_HOME/tabloom/artifacts` (`%LOCALAPPDATA%\tabloom\artifacts` on Windows, a private folder in the
//! temp dir when there is no home), and the
//! tool returns only its handle. One per tab: the next screenshot of the tab overwrites it, and it is removed when the
//! tab's page navigates to a new document or the tab goes away (its state is dropped), so no session finds a picture of
//! a page that is gone.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, Weak};

use tabloom_core::{CdpEvent, TabId};
use tokio::sync::broadcast;

use crate::state::CaptureState;

/// The temporary screenshot a tab has right now.
struct Shot {
    name: String,
    path: PathBuf,
}

/// The temporary artifacts of one tab: at most one screenshot, plus whether a watcher removes it on navigation.
#[derive(Default)]
pub(crate) struct Artifacts {
    shot: Mutex<Option<Shot>>,
    /// A task is watching the tab's events for a navigation.
    watching: AtomicBool,
}

impl Artifacts {
    /// Saves `bytes` as the tab's temporary screenshot, replacing (and deleting) the previous one.
    pub(crate) fn save_shot(&self, tab: TabId, bytes: &[u8], extension: &str) -> anyhow::Result<(String, PathBuf)> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let directory = directory()?;
        let name = format!("shot_{tab}_{}.{extension}", NEXT.fetch_add(1, Ordering::Relaxed));
        let path = directory.join(&name);
        write_private(&path, bytes)?;
        let previous = self.shot.lock().unwrap().replace(Shot { name: name.clone(), path: path.clone() });
        if let Some(previous) = previous {
            let _ = std::fs::remove_file(&previous.path);
        }
        Ok((name, path))
    }

    /// Deletes the tab's temporary screenshot, if it has one.
    pub(crate) fn clear(&self) {
        let previous = self.shot.lock().unwrap().take();
        if let Some(previous) = previous {
            let _ = std::fs::remove_file(&previous.path);
        }
    }

    /// Whether this call should start the navigation watcher: the first temporary screenshot of the tab.
    fn begin_watching(&self) -> bool {
        !self.watching.swap(true, Ordering::SeqCst)
    }

    /// The temporary screenshot the tab has now, for a tool that wants its size or name.
    #[allow(dead_code)]
    pub(crate) fn current(&self) -> Option<(String, PathBuf)> {
        self.shot.lock().unwrap().as_ref().map(|shot| (shot.name.clone(), shot.path.clone()))
    }
}

impl Drop for Artifacts {
    fn drop(&mut self) {
        if let Some(shot) = self.shot.lock().unwrap().take() {
            let _ = std::fs::remove_file(&shot.path);
        }
    }
}

/// Starts the one watcher of a tab's temporary screenshot (see [watch_events]) unless one already runs: the first
/// temporary screenshot of the tab is what needs it.
pub(crate) fn watch_navigation(events: broadcast::Receiver<CdpEvent>, capture: Weak<CaptureState>) {
    let Some(state) = capture.upgrade() else { return };
    if !state.artifacts.begin_watching() {
        return;
    }
    drop(state);
    watch_events(events, capture);
}

/// `Page.frameNavigated` of the tab's own main frame: the picture no longer shows what the tab shows.
fn navigated_document(event: &CdpEvent) -> bool {
    event.session_id.is_none()
        && event.method == "Page.frameNavigated"
        && event.params.pointer("/frame/parentId").is_none()
}

/// Task body for [watch_navigation]: drops the tab's temporary screenshot on a new document, and ends with the tab.
fn watch_events(mut events: broadcast::Receiver<CdpEvent>, capture: Weak<CaptureState>) {
    tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(event) if navigated_document(&event) => match capture.upgrade() {
                    Some(state) => state.artifacts.clear(),
                    None => return,
                },
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            }
        }
    });
}

/// The folder temporary artifacts live in, created 0700 on first use.
pub(crate) fn directory() -> anyhow::Result<PathBuf> {
    static RESOLVED: LazyLock<Mutex<Option<PathBuf>>> = LazyLock::new(|| Mutex::new(None));
    let mut resolved = RESOLVED.lock().unwrap();
    if let Some(chosen) = resolved.as_ref().filter(|dir| dir.is_dir()) {
        return Ok(chosen.clone());
    }
    for candidate in candidates() {
        if std::fs::create_dir_all(&candidate).is_err() || !make_private(&candidate) {
            continue;
        }
        *resolved = Some(candidate.clone());
        return Ok(candidate);
    }
    Err(anyhow::Error::new(crate::UserError(
        "tabloom has nowhere private to keep a temporary screenshot (check the permissions of your cache folder); pass path to save it yourself".into(),
    )))
}

fn candidates() -> Vec<PathBuf> {
    let mut list = Vec::new();
    let absolute = |variable: &str| std::env::var_os(variable).map(PathBuf::from).filter(|p| p.is_absolute());
    if let Some(cache) = absolute("XDG_CACHE_HOME") {
        list.push(cache.join("tabloom").join("artifacts"));
    }
    if let Some(home) = absolute("HOME") {
        list.push(home.join(".cache").join("tabloom").join("artifacts"));
    }
    // Windows has no XDG and no /tmp of its own: the cache is %LOCALAPPDATA%, which is where tabloom keeps its files.
    #[cfg(windows)]
    if let Some(local) = absolute("LOCALAPPDATA") {
        list.push(local.join("tabloom").join("artifacts"));
    }
    #[cfg(unix)]
    list.push(PathBuf::from(format!("/tmp/tabloom-artifacts-{}", uid())));
    #[cfg(not(unix))]
    list.push(std::env::temp_dir().join("tabloom-artifacts"));
    list
}

#[cfg(unix)]
fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// Makes sure `dir` is this user's own 0700 folder, not a symlink: anyone else's would leak what an agent looks at.
fn make_private(dir: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(dir) else { return false };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if meta.uid() != uid() {
            return false;
        }
        if meta.mode() & 0o777 != 0o700 && std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).is_err() {
            return false;
        }
    }
    true
}

/// Writes a 0600 file, refusing to follow a symlink or to overwrite a hard link.
fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    let options = {
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true).mode(0o600).custom_flags(libc::O_NOFOLLOW);
        options
    };
    #[cfg(not(unix))]
    let options = {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        options
    };
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Default ACLs can widen the mode create gave it.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_latest_shot_of_a_tab_survives() {
        let artifacts = Artifacts::default();
        let (first, first_path) = artifacts.save_shot(7, b"one", "png").unwrap();
        assert!(first.starts_with("shot_7_"), "{first}");
        assert_eq!(std::fs::read(&first_path).unwrap(), b"one");
        let (second, second_path) = artifacts.save_shot(7, b"two", "png").unwrap();
        assert_ne!(first_path, second_path);
        assert!(!first_path.exists(), "the previous temporary screenshot is gone");
        assert_eq!(artifacts.current().unwrap().0, second);
        artifacts.clear();
        assert!(!second_path.exists());
        assert!(artifacts.current().is_none());
        // Another tab's shot is its own, and goes with its state.
        let (other, other_path) = artifacts.save_shot(8, b"x", "png").unwrap();
        assert!(other.starts_with("shot_8_"));
        drop(artifacts);
        assert!(!other_path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn temporary_screenshots_are_private() {
        use std::os::unix::fs::MetadataExt;
        let artifacts = Artifacts::default();
        let (_, path) = artifacts.save_shot(9, b"png", "png").unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(meta.mode() & 0o777, 0o600);
        assert_eq!(meta.uid(), uid());
        assert_eq!(meta.nlink(), 1);
        assert_eq!(std::fs::metadata(path.parent().unwrap()).unwrap().mode() & 0o777, 0o700);
    }

    #[test]
    fn a_main_frame_navigation_is_the_new_document() {
        let event = |session: Option<&str>, params: serde_json::Value| CdpEvent { method: "Page.frameNavigated".into(), params, session_id: session.map(str::to_string) };
        assert!(navigated_document(&event(None, serde_json::json!({ "frame": { "id": "F", "url": "https://a.test/" } }))));
        assert!(!navigated_document(&event(None, serde_json::json!({ "frame": { "id": "C", "parentId": "F", "url": "https://a.test/x" } }))));
        assert!(!navigated_document(&event(Some("child"), serde_json::json!({ "frame": { "id": "F" } }))));
    }
}
