//! Úložiště přihlašovacích údajů: služba "isds-schranka:<profil>:<revize>:<username|secret>", účet "isds-schranka".

use std::fs;
use std::io::Write;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

#[cfg(unix)]
use serde_json::{Map, Value};
#[cfg(unix)]
use zeroize::Zeroize;
use zeroize::Zeroizing;

pub const SERVICE: &str = "isds-schranka";

static NAMESPACE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Název služby v klíčence a složky s profily. Vždy "isds-schranka"; odlišný od serveru isds-mcp,
/// takže údaje této aplikace server pro agenty nenajde.
#[allow(dead_code)]
pub fn set_namespace(ns: &'static str) {
    let _ = NAMESPACE.set(ns);
}

pub fn namespace() -> &'static str {
    NAMESPACE.get().copied().unwrap_or(SERVICE)
}

pub enum Store {
    Keyring,
    #[cfg(unix)]
    File(PathBuf),
}

impl Store {
    pub fn label(&self) -> String {
        match self {
            Store::Keyring => {
                if cfg!(target_os = "macos") {
                    "macOS Klíčenka".into()
                } else if cfg!(target_os = "windows") {
                    "Windows Správce pověření".into()
                } else {
                    "Linux Secret Service (GNOME Keyring / KWallet / KeePassXC)".into()
                }
            }
            #[cfg(unix)]
            Store::File(p) => format!("soubor {} (práva 0600)", p.display()),
        }
    }

    pub fn entry(key: &str) -> keyring::Result<keyring::Entry> {
        let service = format!("{}:{key}", namespace());
        // Windows: target name must equal the service so that Python keyring finds it.
        #[cfg(target_os = "windows")]
        {
            keyring::Entry::new_with_target(&service, &service, namespace())
        }
        #[cfg(not(target_os = "windows"))]
        {
            keyring::Entry::new(&service, namespace())
        }
    }

    pub fn set(&self, key: &str, value: &str) -> Result<(), String> {
        match self {
            Store::Keyring => Self::entry(key)
                .and_then(|e| e.set_password(value))
                .map_err(|e| format!("Uložení do klíčenky selhalo: {e}")),
            #[cfg(unix)]
            Store::File(p) => file_set(p, key, value),
        }
    }

    pub fn check(&self, key: &str, value: &str) -> bool {
        match self {
            Store::Keyring => Self::entry(key)
                .and_then(|e| e.get_password())
                .map(|v| Zeroizing::new(v).as_str() == value)
                .unwrap_or(false),
            #[cfg(unix)]
            Store::File(p) => file_load(p)
                .ok()
                .and_then(|m| m.get(key).and_then(|v| v.as_str()).map(|v| v == value))
                .unwrap_or(false),
        }
    }

    /// Read a stored value (keyring only; used by the standalone app isds-schranka).
    #[allow(dead_code)]
    pub fn get(key: &str) -> Result<Zeroizing<String>, String> {
        Self::entry(key)
            .and_then(|e| e.get_password())
            .map(Zeroizing::new)
            .map_err(|e| format!("Údaje v klíčence nelze načíst: {e}"))
    }

    pub fn remove(&self, key: &str) -> Result<(), String> {
        match self {
            Store::Keyring => match Self::entry(key).and_then(|e| e.delete_credential()) {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(e) => Err(format!("Smazání položky v klíčence selhalo: {e}")),
            },
            #[cfg(unix)]
            Store::File(p) => {
                let mut m = file_load(p)?;
                if let Some(Value::String(mut v)) = m.remove(key) {
                    v.zeroize();
                    file_save(p, m)?;
                }
                Ok(())
            }
        }
    }
}

/// Atomically write `data` to `p` with mode 0600: random temp name, O_EXCL + O_NOFOLLOW, fsync, rename.
pub fn write_private(p: &Path, data: &[u8]) -> Result<(), String> {
    let dir = p.parent().ok_or("neplatná cesta")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::symlink_metadata(dir).map_err(|e| e.to_string())?.file_type().is_symlink() {
            return Err(format!("{} je symbolický odkaz, odmítám ho použít.", dir.display()));
        }
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    }
    // Random name: two writes within the clock resolution (Windows ~15 ms) must not collide on create_new.
    let mut rnd = [0u8; 12];
    getrandom::getrandom(&mut rnd).map_err(|e| e.to_string())?;
    let nonce: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("soubor");
    let tmp = dir.join(format!(".{name}.{nonce}.tmp"));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let res = (|| {
        let mut f = opts.open(&tmp).map_err(|e| e.to_string())?;
        f.write_all(data).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        fs::rename(&tmp, p).map_err(|e| e.to_string())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

#[cfg(unix)]
pub fn file_load(p: &PathBuf) -> Result<Map<String, Value>, String> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut f = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(p)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(_) => return Err(format!("{} nelze bezpečně otevřít (symbolický odkaz?).", p.display())),
    };
    let md = f.metadata().map_err(|e| e.to_string())?;
    if !md.is_file() {
        return Err(format!("{} není běžný soubor.", p.display()));
    }
    if md.mode() & 0o077 != 0 {
        return Err(format!(
            "{} je čitelný i pro jiné uživatele. Opravte: chmod 600 {}",
            p.display(),
            p.display()
        ));
    }
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    if md.uid() != uid {
        return Err(format!("{} nepatří aktuálnímu uživateli.", p.display()));
    }
    // The parent directory must be private as well, otherwise another user could swap the file.
    if let Some(dir) = p.parent() {
        let dmd = fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
        if dmd.file_type().is_symlink() || dmd.uid() != uid || dmd.mode() & 0o022 != 0 {
            return Err(format!(
                "Složka {} není soukromá. Opravte: chmod 700 {}",
                dir.display(),
                dir.display()
            ));
        }
    }
    let mut txt = Zeroizing::new(String::new());
    f.read_to_string(&mut txt).map_err(|e| e.to_string())?;
    serde_json::from_str(&txt).map_err(|e| e.to_string())
}

#[cfg(unix)]
pub fn file_set(p: &PathBuf, key: &str, value: &str) -> Result<(), String> {
    let mut m = file_load(p)?;
    m.insert(key.to_string(), Value::String(value.to_string()));
    file_save(p, m)
}

#[cfg(unix)]
fn file_save(p: &Path, mut m: Map<String, Value>) -> Result<(), String> {
    let data = Zeroizing::new(serde_json::to_vec(&m).map_err(|e| e.to_string())?);
    for v in m.values_mut() {
        if let Value::String(s) = v {
            s.zeroize();
        }
    }
    write_private(p, &data)
}
