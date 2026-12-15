//! Chrome Native Messaging: the browser's half of pairing, with no code to paste (`tabloom native-host`, plus the
//! manifest `tabloom install` writes for every Chromium-family browser here).
//!
//! The extension calls this host when it has no token yet: it asks for one with `enroll`, and the host mints it into
//! the relay's own store (pairing::issue_browser_token: 0600, atomic). The relay reads that store on every handshake,
//! so a relay that is already running accepts the new token on the very next connection: no restart, no POST, no
//! second copy of the token anywhere.
//!
//! The wire is Chrome's: a 4-byte little-endian length, then that many UTF-8 bytes of JSON, both ways. Nothing but
//! framed messages may go to stdout; anything to say goes to stderr, which the browser keeps in its own log.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use tabloom_relay::pairing;
use tabloom_relay::paths::{self, Paths};

use crate::VERSION;
use crate::browsers;
use crate::relay_api;
use crate::relay::current_exe;
use crate::setup::{config_home, home, tilde};

/// The host name the extension asks for (`chrome.runtime.sendNativeMessage`).
pub const HOST_NAME: &str = "io.github.0xvirlx.tabloom";
/// The only extension allowed to talk to the host: the id tabloom's manifest `key` pins.
pub fn extension_origin() -> String {
    format!("chrome-extension://{}/", tabloom_relay::protocol::TABLOOM_EXTENSION_ID)
}
/// Whether the caller Chrome named is the extension our manifest allows, for the positional arguments `tabloom
/// native-host` was started with.
///
/// Chrome runs a native messaging host with the calling extension's origin as the first argument
/// (`chrome-extension://<id>/`): the manifest's `allowed_origins` is what makes the browser refuse everyone else, and
/// checking it here means a host started by hand, or by a manifest someone rewrote, says no before a byte of stdout
/// goes out. No argument at all is a person running `tabloom native-host` in a terminal.
pub fn check_origins(origins: &[String]) -> Result<(), String> {
    let ours = format!("chrome-extension://{}", tabloom_relay::protocol::TABLOOM_EXTENSION_ID);
    for origin in origins {
        if origin.trim_end_matches('/') != ours {
            return Err(format!("{origin:?} isn't the tabloom extension ({ours}/), so this host won't answer it"));
        }
    }
    Ok(())
}
/// Chrome refuses anything bigger, and so do we: a host that allocates whatever a caller asks for is a hole.
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
/// The wrapper Chrome runs: its manifest takes a bare executable path, with no arguments. A shell script on Linux and
/// macOS, a batch file on Windows and inside WSL.
const WRAPPER_NAME: &str = "tabloom-native-host";
/// The batch file Windows runs: the registry points the browser at it, and it passes Chrome's arguments on.
const CMD_WRAPPER_NAME: &str = "tabloom-native-host.cmd";
/// The `HKCU` roots Windows reads a per-user native messaging manifest from, one per Chromium-family browser.
const REGISTRY_ROOTS: &[&str] = &[
    "Software\\Google\\Chrome\\NativeMessagingHosts",
    "Software\\BraveSoftware\\Brave-Browser\\NativeMessagingHosts",
    "Software\\Chromium\\NativeMessagingHosts",
    "Software\\Microsoft\\Edge\\NativeMessagingHosts",
];
/// A profile id is the relay's pairing key: 1 to 64 of the same characters it accepts at handshake time.
const MAX_PROFILE_ID: usize = 64;

// ---- the wire -------------------------------------------------------------------------------------------------

/// One message: its length as 4 little-endian bytes, then the JSON. None at a clean end of input.
pub fn read_message(reader: &mut impl Read) -> std::io::Result<Option<Vec<u8>>> {
    let mut header = [0u8; 4];
    match reader.read_exact(&mut header) {
        Ok(()) => {}
        // The browser closed the port, or went away mid-header: there is nothing left to answer.
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let length = u32::from_le_bytes(header) as usize;
    if length == 0 || length > MAX_MESSAGE_BYTES {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("a {length}-byte message is out of bounds")));
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    Ok(Some(body))
}

/// A message as the browser reads it from the host.
pub fn frame(message: &Value) -> Vec<u8> {
    let body = message.to_string().into_bytes();
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn failure(message: &str) -> Value {
    json!({ "ok": false, "error": message })
}

/// Answers one request. A bad request is an answer, never a panic: Chrome closes the port on a host that dies.
pub fn respond(paths: &Paths, request: &Value) -> Value {
    match request.get("op").and_then(Value::as_str) {
        Some("ping") => json!({ "ok": true, "version": VERSION }),
        Some("enroll") => enroll(paths, request),
        Some(other) => failure(&format!("unknown op {other:?}")),
        None => failure("op is required"),
    }
}

/// The pairing key an extension presents: the same shape the relay's handshake checks.
fn valid_profile_id(id: &str) -> bool {
    (1..=MAX_PROFILE_ID).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Mints this profile's token into the relay's store; the port tells the extension where the relay listens now.
fn enroll(paths: &Paths, request: &Value) -> Value {
    let Some(id) = request.get("profileId").and_then(Value::as_str).map(str::trim) else {
        return failure("profileId is required");
    };
    if !valid_profile_id(id) {
        return failure("profileId must be 1 to 64 letters, digits, '-' or '_'");
    }
    // `profileName` and `browser` describe the profile for the relay's logs; the name the extension reports when it
    // connects is the one the pairing list shows, so the store keeps what the handshake fills in.
    let token = match pairing::issue_browser_token(paths, id, None, None) {
        Ok(token) => token,
        Err(error) => return failure(&format!("could not store the token: {error}")),
    };
    json!({ "ok": true, "token": token, "port": tabloom_relay::port::resolve_port(paths) })
}

/// `tabloom native-host`: Chrome's protocol until the browser closes the port. Framed messages only on stdout.
pub fn run() -> anyhow::Result<i32> {
    let paths = relay_api::paths();
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    loop {
        let body = match read_message(&mut input) {
            Ok(Some(body)) => body,
            Ok(None) => return Ok(0),
            Err(error) => {
                eprintln!("tabloom native-host: {error}");
                return Ok(1);
            }
        };
        let answer = match serde_json::from_slice::<Value>(&body) {
            Ok(request) => respond(&paths, &request),
            Err(error) => failure(&format!("not JSON: {error}")),
        };
        let framed = frame(&answer);
        if let Err(error) = output.write_all(&framed).and_then(|()| output.flush()) {
            // The browser stopped listening: that is the end of this port, not a failure worth an exit code.
            eprintln!("tabloom native-host: {error}");
            return Ok(0);
        }
    }
}

// ---- the manifest ---------------------------------------------------------------------------------------------

/// The executable Chrome runs. A shell script, because a native messaging manifest takes a path and nothing else.
fn wrapper(executable: &Path) -> String {
    format!("#!/bin/sh\nexec \"{}\" native-host \"$@\"\n", executable.display())
}

/// Writes the wrapper into tabloom's data folder (mode 0755) and returns its path.
fn write_wrapper(paths: &Paths, executable: &Path) -> std::io::Result<PathBuf> {
    paths::ensure_private_dir(&paths.data)?;
    let file = paths.data.join(WRAPPER_NAME);
    std::fs::write(&file, wrapper(executable))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(file)
}

fn manifest(wrapper: &Path) -> Value {
    manifest_for(&wrapper.to_string_lossy())
}

/// The manifest JSON, with `path` as Chrome reads it: `serde_json` escapes the backslashes of a Windows path, so the
/// file is valid JSON whatever the path looks like.
fn manifest_for(wrapper: &str) -> Value {
    json!({
        "name": HOST_NAME,
        "description": "tabloom native messaging host: enrols this browser's profile with the local tabloom relay",
        "path": wrapper,
        "type": "stdio",
        "allowed_origins": [extension_origin()],
    })
}

/// The Chromium-family browsers a Linux profile lives in, under `~/.config`: every build of each family, because a
/// profile folder is only read when it is there.
const LINUX_BROWSERS: &[&str] = &[
    "BraveSoftware/Brave-Browser",
    "BraveSoftware/Brave-Browser-Beta",
    "BraveSoftware/Brave-Browser-Nightly",
    "BraveSoftware/Brave-Origin",
    "BraveSoftware/Brave-Origin-Beta",
    "BraveSoftware/Brave-Origin-Nightly",
    "google-chrome",
    "google-chrome-beta",
    "google-chrome-unstable",
    "chromium",
    "microsoft-edge",
    "microsoft-edge-beta",
    "microsoft-edge-dev",
    "net.imput.helium",
    "vivaldi",
    "vivaldi-snapshot",
];

/// The same browsers on macOS, which keeps them under `~/Library/Application Support` and names several differently.
const MACOS_BROWSERS: &[&str] = &[
    "BraveSoftware/Brave-Browser",
    "BraveSoftware/Brave-Browser-Beta",
    "BraveSoftware/Brave-Browser-Nightly",
    "BraveSoftware/Brave-Origin",
    "BraveSoftware/Brave-Origin-Beta",
    "BraveSoftware/Brave-Origin-Nightly",
    "Google/Chrome",
    "Google/Chrome Beta",
    "Google/Chrome Canary",
    "Chromium",
    "Microsoft Edge",
    "Microsoft Edge Beta",
    "Microsoft Edge Dev",
    "net.imput.helium",
    "Vivaldi",
    "Vivaldi Snapshot",
];

/// The browsers this computer has that take a native messaging manifest file: one per Chromium-family browser already
/// configured here (`~/.config/...` on Linux, `~/Library/Application Support/...` on macOS). Windows keeps the manifest
/// in the registry instead ([register_windows]), so it has none here.
pub fn manifest_dirs(home: &Path, config: &Path) -> Vec<PathBuf> {
    if cfg!(windows) {
        return Vec::new();
    }
    let (root, browsers): (PathBuf, &[&str]) = if cfg!(target_os = "macos") {
        (home.join("Library/Application Support"), MACOS_BROWSERS)
    } else {
        (config.to_path_buf(), LINUX_BROWSERS)
    };
    browsers.iter().map(|browser| root.join(browser)).filter(|dir| dir.is_dir()).map(|dir| dir.join("NativeMessagingHosts")).collect()
}

/// Writes the wrapper and a manifest into each of `dirs`. Returns the manifest files written.
pub fn register_in(paths: &Paths, executable: &Path, dirs: &[PathBuf]) -> anyhow::Result<Vec<PathBuf>> {
    if cfg!(windows) {
        return Ok(Vec::new());
    }
    let wrapper = write_wrapper(paths, executable)?;
    let mut written = Vec::new();
    for dir in dirs {
        std::fs::create_dir_all(dir)?;
        let file = dir.join(format!("{HOST_NAME}.json"));
        paths::write_private_json(&file, &manifest(&wrapper))?;
        written.push(file);
    }
    Ok(written)
}

/// Removes what `register_in` wrote, in `dirs` and the wrapper. Returns the files removed.
pub fn unregister_in(paths: &Paths, dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    for dir in dirs {
        let file = dir.join(format!("{HOST_NAME}.json"));
        if std::fs::remove_file(&file).is_ok() {
            removed.push(file);
        }
    }
    let wrapper = paths.data.join(WRAPPER_NAME);
    if std::fs::remove_file(&wrapper).is_ok() {
        removed.push(wrapper);
    }
    removed
}

// ---- Windows: the registry, and WSL2 ---------------------------------------

/// `%LOCALAPPDATA%\tabloom`, the folder a Windows browser reads tabloom's host from, in both forms: the Windows path (what
/// the registry and the manifest carry) and the path this process writes it through (a Linux one inside WSL).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsDir {
    windows: String,
    local: PathBuf,
}

impl WindowsDir {
    /// `C:\Users\me\AppData\Local\tabloom\io.github.0xvirlx.tabloom.json`: the value of the registry key.
    fn manifest(&self) -> String {
        format!("{}\\{HOST_NAME}.json", self.windows)
    }
    /// `C:\Users\me\AppData\Local\tabloom\tabloom-native-host.cmd`: what the manifest's `path` names.
    fn wrapper(&self) -> String {
        format!("{}\\{CMD_WRAPPER_NAME}", self.windows)
    }
    fn local_manifest(&self) -> PathBuf {
        self.local.join(format!("{HOST_NAME}.json"))
    }
    fn local_wrapper(&self) -> PathBuf {
        self.local.join(CMD_WRAPPER_NAME)
    }
}

/// How the batch file starts the host: this executable on Windows, or the tabloom inside WSL through `wsl.exe`, which is
/// what lets a browser on Windows reach a relay running in WSL2.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Launcher {
    Native(String),
    Wsl { distro: Option<String>, executable: String },
}

/// Whether this Linux is WSL: the distribution name in the environment, or the kernel saying microsoft/wsl.
pub fn is_wsl() -> bool {
    is_wsl_from(std::env::var("WSL_DISTRO_NAME").ok(), std::fs::read_to_string("/proc/sys/kernel/osrelease").ok(), std::fs::read_to_string("/proc/version").ok())
}

/// The test behind [is_wsl], on the three values it reads: `WSL_DISTRO_NAME`, `osrelease` and `version`.
fn is_wsl_from(distro: Option<String>, osrelease: Option<String>, version: Option<String>) -> bool {
    let mentions_wsl = |text: Option<String>| {
        text.is_some_and(|text| {
            let text = text.to_ascii_lowercase();
            text.contains("microsoft") || text.contains("wsl")
        })
    };
    distro.is_some_and(|name| !name.trim().is_empty()) || mentions_wsl(osrelease) || mentions_wsl(version)
}

/// The `%LOCALAPPDATA%\tabloom` folder that a browser on this computer reads: from the environment on Windows, and
/// through `cmd.exe` (where Windows keeps it) plus `wslpath` (where that is from here) inside WSL. None when there is
/// no Windows side to register in, which is every other Linux and every macOS.
pub fn windows_tabloom_dir() -> Option<WindowsDir> {
    if cfg!(windows) {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|path| path.is_absolute()).unwrap_or_else(std::env::temp_dir);
        let local = local.join("tabloom");
        return Some(WindowsDir { windows: local.to_string_lossy().into_owned(), local });
    }
    wsl_tabloom_dir()
}

/// `%LOCALAPPDATA%\tabloom` on the Windows side of WSL2: only when the bridge is all there (`cmd.exe` to ask Windows where
/// it keeps its local app data, `reg.exe` to register the manifest, `wslpath` to write to the same folder from here).
fn wsl_tabloom_dir() -> Option<WindowsDir> {
    if !is_wsl() || ["cmd.exe", "reg.exe", "wslpath"].iter().any(|tool| browsers::on_path(tool).is_none()) {
        return None;
    }
    let windows = first_line("cmd.exe", &["/C", "echo %LOCALAPPDATA%"])?;
    if windows.contains('%') {
        return None;
    }
    let root = windows.trim_end_matches('\\');
    let local = PathBuf::from(first_line("wslpath", &["-u", root])?);
    if !local.is_absolute() {
        return None;
    }
    Some(WindowsDir { windows: format!("{root}\\tabloom"), local: local.join("tabloom") })
}

/// The first line a tool prints, when it runs and succeeds.
fn first_line(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?.to_string();
    output.status.success().then_some(line)
}

/// Runs a tool quietly and reports whether it succeeded: a registry key that isn't there is not an error worth showing.
fn succeeded(program: &str, args: &[String]) -> bool {
    Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|status| status.success())
}

/// How the host is started here: this executable on Windows, `wsl.exe` into this distribution from inside WSL.
fn launcher(executable: &Path) -> Launcher {
    let path = executable.display().to_string();
    if cfg!(windows) {
        return Launcher::Native(path);
    }
    Launcher::Wsl { distro: std::env::var("WSL_DISTRO_NAME").ok().filter(|name| !name.trim().is_empty()), executable: path }
}

/// The batch file a Windows browser runs as the host. A manifest's `path` takes no arguments, so `native-host`, the
/// caller's origin and the window handle some builds pass all arrive through `%*`.
fn cmd_wrapper(launcher: &Launcher) -> String {
    match launcher {
        Launcher::Native(executable) => format!("@echo off\r\n\"{executable}\" native-host %*\r\n"),
        Launcher::Wsl { distro, executable } => {
            let distro = distro.as_ref().map(|name| format!(" -d \"{name}\"")).unwrap_or_default();
            format!("@echo off\r\nwsl.exe{distro} -- \"{executable}\" native-host %*\r\n")
        }
    }
}

/// The four `HKCU` keys Windows reads a Chromium-family native messaging manifest from.
pub fn registry_keys() -> Vec<String> {
    REGISTRY_ROOTS.iter().map(|root| format!("HKCU\\{root}\\{HOST_NAME}")).collect()
}

fn reg_add_args(key: &str, manifest: &str) -> Vec<String> {
    ["add", key, "/ve", "/t", "REG_SZ", "/d", manifest, "/f"].map(str::to_string).to_vec()
}

fn reg_delete_args(key: &str) -> Vec<String> {
    ["delete", key, "/f"].map(str::to_string).to_vec()
}

/// Writes the batch file and the manifest into the Windows folder, through the path this process can write.
///
/// Not `ensure_private_dir`: `%LOCALAPPDATA%` is already this user's folder, and a Windows one reached through
/// `/mnt/c` from WSL doesn't take a chmod. Neither file is a secret; the token is minted into tabloom's own store.
fn write_windows_files(dir: &WindowsDir, launcher: &Launcher) -> std::io::Result<()> {
    std::fs::create_dir_all(&dir.local)?;
    std::fs::write(dir.local_wrapper(), cmd_wrapper(launcher))?;
    let mut json = serde_json::to_string_pretty(&manifest_for(&dir.wrapper())).map_err(std::io::Error::other)?;
    json.push('\n');
    std::fs::write(dir.local_manifest(), json)
}

/// Writes the host into `%LOCALAPPDATA%\tabloom` and registers its manifest for every Chromium-family browser in
/// `HKCU`. Returns the manifest path in Windows form, and the keys `reg.exe` refused.
fn register_windows(dir: &WindowsDir, launcher: &Launcher) -> anyhow::Result<(String, Vec<String>)> {
    write_windows_files(dir, launcher)?;
    let manifest = dir.manifest();
    let mut failed = Vec::new();
    for key in registry_keys() {
        if !succeeded("reg.exe", &reg_add_args(&key, &manifest)) {
            failed.push(key);
        }
    }
    if failed.len() == REGISTRY_ROOTS.len() {
        anyhow::bail!("reg.exe couldn't register the manifest for any browser ({})", failed.join(", "));
    }
    Ok((manifest, failed))
}

/// Removes the batch file, the manifest and the four `HKCU` keys. Returns the files removed and the keys deleted.
fn unregister_windows(dir: &WindowsDir) -> (Vec<PathBuf>, usize) {
    let mut removed = Vec::new();
    for file in [dir.local_manifest(), dir.local_wrapper()] {
        if std::fs::remove_file(&file).is_ok() {
            removed.push(file);
        }
    }
    let keys = registry_keys().into_iter().filter(|key| succeeded("reg.exe", &reg_delete_args(key))).count();
    (removed, keys)
}

/// Prints where a Windows registration went, and what a browser on Windows has to be told when the relay is in WSL2.
fn describe_windows(paths: &Paths, manifest: &str, failed: &[String]) -> i32 {
    println!("✓ Registered the tabloom native messaging host for Brave, Chrome, Chromium and Edge, at {manifest}");
    if cfg!(windows) {
        println!("  Loading the extension now pairs this browser by itself, with no `tabloom pair` code.");
    } else {
        let port = tabloom_relay::port::resolve_port(paths);
        println!("  A browser on Windows now pairs by itself and reaches the relay here through http://127.0.0.1:{port},");
        println!("  which Windows forwards into WSL2: keep `tabloom serve` running in this distribution.");
    }
    for key in failed {
        println!("· {key} was refused; that browser falls back to `tabloom pair`.");
    }
    0
}

/// Registers the host for the tabloom running now, in every browser here. Called by `tabloom install`; prints where.
pub fn install() -> i32 {
    let paths = relay_api::paths();
    let executable = match current_exe() {
        Ok(executable) => executable,
        Err(error) => {
            println!("! Couldn't locate this tabloom executable, so the native messaging host wasn't registered: {error:#}");
            return 1;
        }
    };
    if let Some(dir) = windows_tabloom_dir() {
        return match register_windows(&dir, &launcher(&executable)) {
            Ok((manifest, failed)) => describe_windows(&paths, &manifest, &failed),
            Err(error) => {
                println!("! Couldn't register the native messaging host: {error:#}. `tabloom pair` still connects a browser.");
                1
            }
        };
    }
    match register_in(&paths, &executable, &manifest_dirs(&home(), &config_home())) {
        Ok(files) if files.is_empty() => {
            println!("· No Chromium-family browser found here, so nothing was registered; `tabloom pair` still works.");
            0
        }
        Ok(files) => {
            let browsers: Vec<String> = files.iter().filter_map(|f| f.parent()?.parent()).map(tilde).collect();
            println!("✓ Registered the tabloom native messaging host for {}", browsers.join(", "));
            println!("  Loading the extension now pairs this browser by itself, with no `tabloom pair` code.");
            0
        }
        Err(error) => {
            println!("! Couldn't register the native messaging host: {error:#}. `tabloom pair` still connects a browser.");
            1
        }
    }
}

/// Removes the manifests and the wrapper, and the Windows registration when there is one. Called by `tabloom uninstall`.
pub fn uninstall() -> i32 {
    let mut files = unregister_in(&relay_api::paths(), &manifest_dirs(&home(), &config_home()));
    let mut keys = 0;
    if let Some(dir) = windows_tabloom_dir() {
        let (removed, deleted) = unregister_windows(&dir);
        keys = deleted;
        files.extend(removed);
    }
    if files.is_empty() && keys == 0 {
        return 0;
    }
    let mut parts = Vec::new();
    if !files.is_empty() {
        parts.push(files.iter().map(|f| tilde(f)).collect::<Vec<_>>().join(", "));
    }
    if keys > 0 {
        parts.push(format!("{keys} Windows registry key(s)"));
    }
    println!("✓ Removed the tabloom native messaging host ({})", parts.join(", "));
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> Paths {
        Paths::rooted(std::env::temp_dir().join(format!("tabloom-native-host-{name}-{}", crate::session::random_u64())))
    }

    fn read(framed: &[u8]) -> Value {
        let mut cursor = framed;
        let body = read_message(&mut cursor).unwrap().expect("one message");
        serde_json::from_slice(&body).unwrap()
    }

    #[test]
    fn only_our_extension_may_call_the_host() {
        let ours = extension_origin();
        assert_eq!(check_origins(&[]), Ok(()), "`tabloom native-host` by hand names no caller");
        assert_eq!(check_origins(std::slice::from_ref(&ours)), Ok(()));
        assert_eq!(check_origins(&[ours.trim_end_matches('/').to_string()]), Ok(()), "the trailing slash is optional");
        // Anything else is refused: a different extension id, or a manifest that was rewritten to allow one.
        assert!(check_origins(&["chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/".to_string()]).is_err());
        assert!(check_origins(&["https://example.com".to_string()]).is_err());
        assert!(check_origins(&[ours.clone(), "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/".to_string()]).is_err());
    }

    #[test]
    fn messages_are_length_prefixed_little_endian() {
        let value = json!({ "ok": true, "n": 1 });
        let framed = frame(&value);
        assert_eq!(&framed[..4], &(framed.len() as u32 - 4).to_le_bytes());
        assert_eq!(read(&framed), value);
        // Two messages on one stream come out in order, then a clean end.
        let mut stream = frame(&value);
        stream.extend(frame(&json!({ "op": "ping" })));
        let mut cursor = &stream[..];
        assert_eq!(serde_json::from_slice::<Value>(&read_message(&mut cursor).unwrap().unwrap()).unwrap(), value);
        assert_eq!(read_message(&mut cursor).unwrap().unwrap(), br#"{"op":"ping"}"#.to_vec());
        assert_eq!(read_message(&mut cursor).unwrap(), None);
        assert_eq!(read_message(&mut &[][..]).unwrap(), None, "an empty port is an end, not an error");
        assert_eq!(read_message(&mut &[0u8, 0][..]).unwrap(), None, "half a header is an end too");
    }

    #[test]
    fn oversized_and_empty_lengths_are_refused() {
        let empty = 0u32.to_le_bytes();
        assert!(read_message(&mut &empty[..]).is_err());
        let huge = (MAX_MESSAGE_BYTES as u32 + 1).to_le_bytes();
        assert!(read_message(&mut &huge[..]).is_err());
        // A body shorter than its length: the caller closed mid-message.
        let lying = 100u32.to_le_bytes();
        assert!(read_message(&mut &lying[..]).is_err());
    }

    #[test]
    fn ping_answers_the_version() {
        let paths = temp("ping");
        assert_eq!(respond(&paths, &json!({ "op": "ping" })), json!({ "ok": true, "version": VERSION }));
        assert_eq!(respond(&paths, &json!({ "op": "nope" }))["ok"], false);
        assert_eq!(respond(&paths, &json!({}))["ok"], false);
        let _ = std::fs::remove_dir_all(&paths.data);
    }

    #[test]
    fn enroll_stores_a_token_the_relay_reads_back() {
        let paths = temp("enroll");
        let answer = respond(&paths, &json!({ "op": "enroll", "profileId": "tabloom-abc123", "profileName": "Brave", "browser": "Brave" }));
        assert_eq!(answer["ok"], true, "{answer}");
        let token = answer["token"].as_str().expect("a token").to_string();
        assert_eq!(token.len(), 43);
        // The same store `tabloom pair --list` and the relay's handshake read: a live relay accepts this token next.
        let stored = pairing::read_browser_pairings(&paths).remove("tabloom-abc123").expect("the profile is paired");
        assert_eq!(stored.token, token);
        assert_eq!(answer["port"], json!(tabloom_relay::port::resolve_port(&paths)));
        // Enrolling again replaces the token instead of piling one up.
        let again = respond(&paths, &json!({ "op": "enroll", "profileId": "tabloom-abc123" }));
        assert_ne!(again["token"], json!(token));
        assert_eq!(pairing::read_browser_pairings(&paths).len(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(paths.browser_tokens()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "only this user may read the tokens");
        }
        let _ = std::fs::remove_dir_all(&paths.data);
    }

    #[test]
    fn enroll_refuses_a_profile_id_it_could_not_pair() {
        let paths = temp("bad-id");
        for request in [json!({ "op": "enroll" }), json!({ "op": "enroll", "profileId": "" }), json!({ "op": "enroll", "profileId": "with space" })] {
            assert_eq!(respond(&paths, &request)["ok"], false, "{request}");
        }
        assert_eq!(respond(&paths, &json!({ "op": "enroll", "profileId": "x".repeat(MAX_PROFILE_ID + 1) }))["ok"], false);
        assert_eq!(respond(&paths, &json!({ "op": "enroll", "profileId": 7 }))["ok"], false);
        assert!(pairing::read_browser_pairings(&paths).is_empty());
        let _ = std::fs::remove_dir_all(&paths.data);
    }

    #[test]
    fn the_wrapper_runs_this_tabloom_as_the_host() {
        let paths = temp("wrapper");
        let wrapper = write_wrapper(&paths, Path::new("/home/me/.local/bin/tabloom")).unwrap();
        assert_eq!(std::fs::read_to_string(&wrapper).unwrap(), "#!/bin/sh\nexec \"/home/me/.local/bin/tabloom\" native-host \"$@\"\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&wrapper).unwrap().permissions().mode() & 0o777, 0o755);
        }
        assert_eq!(wrapper, paths.data.join(WRAPPER_NAME));
        let _ = std::fs::remove_dir_all(&paths.data);
    }

    // The browser folders are the Linux ones; macOS keeps them under Application Support and Windows in the registry.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_manifest_lands_in_each_browser_that_is_here_and_goes_away_again() {
        let paths = temp("manifest");
        let browsers = paths.data.join("browsers");
        let brave = browsers.join("BraveSoftware/Brave-Browser");
        // Brave Origin keeps its own folder rather than Brave-Browser's: a machine with only Origin still gets a
        // manifest, which is the whole point of listing the family's builds apart.
        let origin = browsers.join("BraveSoftware/Brave-Origin");
        std::fs::create_dir_all(&brave).unwrap();
        std::fs::create_dir_all(&origin).unwrap();
        let dirs = manifest_dirs(&browsers, &browsers);
        assert_eq!(
            dirs,
            [brave.join("NativeMessagingHosts"), origin.join("NativeMessagingHosts")],
            "only the browsers this computer has"
        );
        let executable = Path::new("/home/me/.local/bin/tabloom");
        let written = register_in(&paths, executable, &dirs).unwrap();
        assert_eq!(
            written,
            [
                brave.join(format!("NativeMessagingHosts/{HOST_NAME}.json")),
                origin.join(format!("NativeMessagingHosts/{HOST_NAME}.json")),
            ]
        );
        let manifest: Value = serde_json::from_slice(&std::fs::read(&written[0]).unwrap()).unwrap();
        let origin_manifest: Value = serde_json::from_slice(&std::fs::read(&written[1]).unwrap()).unwrap();
        assert_eq!(origin_manifest, manifest, "every browser gets the same manifest");
        assert_eq!(manifest["name"], HOST_NAME);
        assert_eq!(manifest["type"], "stdio");
        assert_eq!(manifest["allowed_origins"], json!([extension_origin()]));
        assert_eq!(extension_origin(), "chrome-extension://iepdcpfaobncjfglaahoanjdbgkibpbb/");
        assert_eq!(manifest["path"], json!(paths.data.join(WRAPPER_NAME).to_string_lossy()));
        assert!(std::fs::metadata(paths.data.join(WRAPPER_NAME)).is_ok(), "the wrapper is written too");
        // Registering twice is the same as once.
        assert_eq!(register_in(&paths, executable, &dirs).unwrap(), written);
        assert_eq!(unregister_in(&paths, &dirs), [written[0].clone(), written[1].clone(), paths.data.join(WRAPPER_NAME)]);
        assert!(!written[0].exists() && !written[1].exists() && !paths.data.join(WRAPPER_NAME).exists());
        assert!(unregister_in(&paths, &dirs).is_empty(), "nothing left to remove");
        let _ = std::fs::remove_dir_all(&paths.data);
    }

    // The distro name is WSL's own; the kernel strings are what WSL2 and WSL1 report, in any case.
    #[test]
    fn wsl_is_the_distro_name_or_the_kernel() {
        assert!(is_wsl_from(Some("Ubuntu-24.04".into()), None, None));
        assert!(is_wsl_from(Some(String::new()), Some("5.15.90.1-microsoft-standard-WSL2".into()), None));
        assert!(is_wsl_from(None, None, Some("Linux version 4.4.0-19041-Microsoft (Microsoft@Microsoft.com)".into())));
        assert!(is_wsl_from(None, Some("6.6.87.2-WSL2".into()), None), "the kernel says wsl without microsoft");
        assert!(!is_wsl_from(None, Some("6.14.2-arch1-1".into()), Some("Linux version 6.14.2 (gcc 15.1.1)".into())));
        assert!(!is_wsl_from(Some("   ".into()), None, None), "an empty name is not a distribution");
        assert!(!is_wsl_from(None, None, None));
    }

    #[test]
    fn a_windows_batch_file_starts_the_host_and_passes_chromes_arguments_on() {
        let native = Launcher::Native(r"C:\Users\me\AppData\Local\tabloom\tabloom.exe".into());
        assert_eq!(
            cmd_wrapper(&native),
            "@echo off\r\n\"C:\\Users\\me\\AppData\\Local\\tabloom\\tabloom.exe\" native-host %*\r\n"
        );
        // Inside WSL the batch file goes back into the distribution for the tabloom that lives there.
        let wsl = Launcher::Wsl { distro: Some("Ubuntu-24.04".into()), executable: "/home/me/.local/bin/tabloom".into() };
        assert_eq!(
            cmd_wrapper(&wsl),
            "@echo off\r\nwsl.exe -d \"Ubuntu-24.04\" -- \"/home/me/.local/bin/tabloom\" native-host %*\r\n"
        );
        // Without a distribution name, wsl.exe picks the default one.
        let default = Launcher::Wsl { distro: None, executable: "/home/me/.local/bin/tabloom".into() };
        assert_eq!(
            cmd_wrapper(&default),
            "@echo off\r\nwsl.exe -- \"/home/me/.local/bin/tabloom\" native-host %*\r\n"
        );
    }

    #[test]
    fn the_windows_manifest_names_the_batch_file_with_escaped_backslashes() {
        let dir = WindowsDir {
            windows: r"C:\Users\me\AppData\Local\tabloom".into(),
            local: std::env::temp_dir().join(format!("tabloom-native-host-windows-{}", crate::session::random_u64())),
        };
        assert_eq!(dir.wrapper(), r"C:\Users\me\AppData\Local\tabloom\tabloom-native-host.cmd");
        assert_eq!(dir.manifest(), r"C:\Users\me\AppData\Local\tabloom\io.github.0xvirlx.tabloom.json");
        write_windows_files(&dir, &Launcher::Wsl { distro: Some("Ubuntu".into()), executable: "/usr/bin/tabloom".into() }).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.local_wrapper()).unwrap(),
            "@echo off\r\nwsl.exe -d \"Ubuntu\" -- \"/usr/bin/tabloom\" native-host %*\r\n"
        );
        let text = std::fs::read_to_string(dir.local_manifest()).unwrap();
        // A batch path has backslashes, and JSON has to escape every one of them: Browser reads this file verbatim.
        assert!(text.contains(r#""path": "C:\\Users\\me\\AppData\\Local\\tabloom\\tabloom-native-host.cmd""#), "{text}");
        let manifest: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(manifest["name"], HOST_NAME);
        assert_eq!(manifest["type"], "stdio");
        assert_eq!(manifest["path"], json!(dir.wrapper()));
        assert_eq!(manifest["allowed_origins"], json!([extension_origin()]));
        assert_eq!(manifest["allowed_origins"], json!(["chrome-extension://iepdcpfaobncjfglaahoanjdbgkibpbb/"]));
        let _ = std::fs::remove_dir_all(&dir.local);
    }

    #[test]
    fn the_registry_gets_one_key_per_browser_and_the_manifest_as_its_default_value() {
        assert_eq!(
            registry_keys(),
            [
                r"HKCU\Software\Google\Chrome\NativeMessagingHosts\io.github.0xvirlx.tabloom",
                r"HKCU\Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\io.github.0xvirlx.tabloom",
                r"HKCU\Software\Chromium\NativeMessagingHosts\io.github.0xvirlx.tabloom",
                r"HKCU\Software\Microsoft\Edge\NativeMessagingHosts\io.github.0xvirlx.tabloom",
            ]
        );
        let manifest = r"C:\Users\me\AppData\Local\tabloom\io.github.0xvirlx.tabloom.json";
        assert_eq!(
            reg_add_args(&registry_keys()[0], manifest),
            ["add", r"HKCU\Software\Google\Chrome\NativeMessagingHosts\io.github.0xvirlx.tabloom", "/ve", "/t", "REG_SZ", "/d", manifest, "/f"]
        );
        assert_eq!(reg_delete_args(&registry_keys()[1]), ["delete", r"HKCU\Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\io.github.0xvirlx.tabloom", "/f"]);
    }
}
