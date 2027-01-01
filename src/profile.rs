//! Profily v ~/.isds-schranka/profiles.json a jejich údaje v úložišti systému.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::store::{self, Store};

pub fn state_dir() -> PathBuf {
    if let Ok(d) = env::var("ISDS_SCHRANKA_DIR") {
        if !d.trim().is_empty() {
            return PathBuf::from(d);
        }
    }
    let home = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .expect("Nelze zjistit domovskou složku");
    PathBuf::from(home).join(format!(".{}", crate::store::namespace()))
}

pub fn valid_profile(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

// ---------------------------------------------------------------- profiles.json

pub fn read_profiles(path: &Path) -> Result<Value, String> {
    let data: Value = match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => json!({"default": null, "profiles": {}}),
        Err(e) => return Err(e.to_string()),
    };
    if !data["profiles"].is_object() {
        return Err("Neplatný soubor profiles.json.".into());
    }
    Ok(data)
}

pub fn remove_credentials(store: &Store, key: &str) -> Result<(), String> {
    let secret = store.remove(&format!("{key}:secret"));
    let username = store.remove(&format!("{key}:username"));
    secret.and(username)
}

pub fn save_profile(
    dir: &Path,
    mut data: Value,
    name: &str,
    mut profile: Value,
    make_default: bool,
    store: &Store,
    credentials: (&str, &str),
) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    if fs::symlink_metadata(dir).map_err(|e| e.to_string())?.file_type().is_symlink() {
        return Err(format!("{} je symbolický odkaz, odmítám ho použít.", dir.display()));
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = opts.open(dir.join("profiles.lock")).map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    let path = dir.join("profiles.json");
    if data != read_profiles(&path)? {
        return Err("Profily se mezitím změnily. Spusťte průvodce znovu.".into());
    }
    let old = match data["profiles"].get(name) {
        None => None,
        Some(entry) => match entry.get("revision") {
            None => Some(name.to_string()),
            Some(Value::String(rev)) if rev.len() == 32 && rev.bytes().all(|c| c.is_ascii_hexdigit()) => {
                Some(format!("{name}:{rev}"))
            }
            _ => return Err("Neplatná revize profilu.".into()),
        },
    };
    let mut nonce = [0; 16];
    getrandom::getrandom(&mut nonce).map_err(|e| e.to_string())?;
    let revision = format!("{:032x}", u128::from_be_bytes(nonce));
    let key = format!("{name}:{revision}");
    profile["revision"] = json!(revision);
    data["profiles"][name] = profile;
    if make_default || data["default"].is_null() {
        data["default"] = json!(name);
    }
    let txt = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?;
    let result = (|| {
        for (item, value) in [("username", credentials.0), ("secret", credentials.1)] {
            let entry = format!("{key}:{item}");
            store.set(&entry, value)?;
            if !store.check(&entry, value) {
                return Err("Uložené údaje se nepodařilo ověřit.".into());
            }
        }
        store::write_private(&path, txt.as_bytes())
    })();
    if let Err(e) = result {
        // Keep the original error; a failed rollback is reported next to it, not instead of it.
        if let Err(r) = remove_credentials(store, &key) {
            return Err(format!("{e} (Částečně uložené údaje se nepodařilo odstranit: {r})"));
        }
        return Err(e);
    }
    if let Some(previous) = old {
        if let Err(e) = remove_credentials(store, &previous) {
            return Err(format!("Nový profil byl uložen. Staré údaje se nepodařilo odstranit: {e}"));
        }
    }
    Ok(path)
}


/// Lock ~/.isds-schranka/profiles.lock (same lock as save_profile).
fn lock_dir(dir: &Path) -> Result<fs::File, String> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = opts.open(dir.join("profiles.lock")).map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    Ok(lock)
}

/// Remove a profile and its credentials. Fails when profiles.json changed since `data` was read.
pub fn delete_profile(dir: &Path, mut data: Value, name: &str, store: &Store) -> Result<(), String> {
    let _lock = lock_dir(dir)?;
    let path = dir.join("profiles.json");
    if data != read_profiles(&path)? {
        return Err("Profily se mezitím změnily. Načtěte seznam znovu.".into());
    }
    let key = match data["profiles"].get(name).and_then(|e| e.get("revision")) {
        Some(Value::String(rev)) if rev.len() == 32 && rev.bytes().all(|c| c.is_ascii_hexdigit()) => {
            format!("{name}:{rev}")
        }
        Some(_) => return Err("Neplatná revize profilu.".into()),
        None if data["profiles"].get(name).is_some() => name.to_string(),
        None => return Err("Profil neexistuje.".into()),
    };
    data["profiles"].as_object_mut().expect("profiles").remove(name);
    if data["default"] == json!(name) {
        data["default"] = data["profiles"].as_object().and_then(|m| m.keys().next().cloned())
            .map(Value::String).unwrap_or(Value::Null);
    }
    let txt = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?;
    store::write_private(&path, txt.as_bytes())?;
    remove_credentials(store, &key)
}

/// First free profile name derived from `base` (base, base_2, base_3, …).
pub fn free_name(data: &Value, base: &str) -> String {
    let taken = |n: &str| data["profiles"].get(n).is_some();
    if !taken(base) {
        return base.to_string();
    }
    (2..).map(|i| format!("{base}_{i}")).find(|n| !taken(n)).expect("name")
}
