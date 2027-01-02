//! isds-schranka: samostatná aplikace pro datové schránky, zcela bez MCP serveru a bez agenta.
//!
//! Izolace (úroveň 1): přihlašovací údaje jsou v úložišti systému pod službou `isds-schranka:…`
//! a profily v `~/.isds-schranka/profiles.json`. Server isds-mcp čte jen `isds-mcp:…` a `~/.isds-mcp`,
//! takže údaje této aplikace nenajde. Proti jinému programu téhož uživatele to nechrání
//! (to řeší až úroveň 2: přístupová práva položek v Klíčence po podpisu Developer ID).
#![cfg_attr(windows, windows_subsystem = "windows")]

#[allow(dead_code)]
mod store;
#[allow(dead_code)]
mod profile;
#[allow(dead_code)]
mod verify;
mod ops;
mod preview;
mod receipt;
mod zfo;
#[cfg(feature = "demo")]
mod demo;
#[cfg(feature = "demo")]
mod demo_scenes;

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel, Weak};
use zeroize::Zeroizing;

use ops::{Attachment, Envelope};
use receipt::Direction;
use profile::{delete_profile, free_name, read_profiles, save_profile, state_dir, valid_profile};
use store::Store;
use verify::{Session, VerifyError};

slint::include_modules!();

const NAMESPACE: &str = "isds-schranka";

struct ParentDetail {
    subject: String,
    meta: String,
    detail: (String, Direction, Vec<Attachment>),
    zfo: Option<(String, Vec<u8>)>,
    offline: Option<(zfo::Parsed, Option<zfo::Parsed>)>,
    back: i32,
}

#[derive(Default)]
struct State {
    parents: Vec<ParentDetail>,
    session: Option<Arc<Session>>,
    own_box: String,
    cancel: Arc<AtomicBool>,
    detail: Option<(String, Direction, Vec<Attachment>)>,
    /// podepsaná zpráva otevřeného detailu (ID, ZFO), stahuje se jen jednou
    zfo: Option<(String, Vec<u8>)>,
    /// zobrazený soubor (název, obsah) pro „Uložit…“ v náhledu
    preview: Option<(String, Vec<u8>)>,
    outgoing: Vec<Attachment>,
    /// adresáti a odesílatelé z načtených seznamů zpráv (okamžité návrhy jako v lawoss)
    contacts: Vec<ops::Found>,
    /// právě zobrazené výsledky hledání
    results: Vec<ops::Found>,
    /// zpráva otevřená ze souboru ZFO a případně k ní načtená doručenka ZFO
    offline: Option<(zfo::Parsed, Option<zfo::Parsed>)>,
}

type Shared = Arc<Mutex<State>>;

fn profiles() -> Result<Value, String> {
    read_profiles(&state_dir().join("profiles.json"))
}

fn size(n: usize) -> String {
    match n {
        n if n >= 1 << 20 => format!("{:.1} MB", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{} kB", n >> 10),
        n => format!("{n} B"),
    }
}

/// 2026-03-05T09:41:00.123+01:00 → 05.03.2026 09:41
fn when(t: &str) -> String {
    let b = t.as_bytes();
    if b.len() >= 16 && b[4] == b'-' && b[10] == b'T' {
        format!("{}.{}.{} {}", &t[8..10], &t[5..7], &t[0..4], &t[11..16])
    } else {
        t.to_string()
    }
}

fn err_text(e: VerifyError) -> String {
    match e {
        VerifyError::Cancelled => "Zrušeno.".into(),
        e => e.message().to_string(),
    }
}

fn open_url(url: &str) {
    use std::process::Command;
    let _ = if cfg!(target_os = "macos") {
        Command::new("/usr/bin/open").arg(url).spawn()
    } else if cfg!(windows) {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        Command::new(format!(r"{root}\explorer.exe")).arg(url).spawn()
    } else {
        Command::new("/usr/bin/xdg-open").arg(url).spawn()
    };
}

/// Run `job` off the UI thread, then `done` on it. Errors land in the `error` property.
fn work<T: Send + 'static>(
    weak: &Weak<SchrankaApp>,
    status: &str,
    job: impl FnOnce() -> Result<T, String> + Send + 'static,
    done: impl FnOnce(&SchrankaApp, T) + Send + 'static,
) {
    // Jediná aktivní operace v okně, včetně volání z klávesnice.
    let Some(a) = weak.upgrade() else { return };
    if a.get_busy() { return; }
    let ticket = a.get_work_id().wrapping_add(1);
    a.set_work_id(ticket);
    a.set_busy(true);
    a.set_error(SharedString::new());
    a.set_status(status.into());
    let weak = weak.clone();
    std::thread::spawn(move || {
        let r = job();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(a) = weak.upgrade() {
                complete_work(&a, ticket, r, done);
            }
        });
    });
}

fn complete_work<T>(a: &SchrankaApp, ticket: i32, result: Result<T, String>, done: impl FnOnce(&SchrankaApp, T)) {
    if a.get_work_id() != ticket || !a.get_busy() { return; }
    a.set_busy(false);
    a.set_status(SharedString::new());
    match result {
        Ok(v) => done(a, v),
        Err(e) => a.set_error(e.into()),
    }
}

fn refresh_profiles(a: &SchrankaApp) {
    let rows: Vec<ProfileItem> = match profiles() {
        Ok(d) => d["profiles"]
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(name, p)| {
                        let method = if p["method"] == "mobile_key" { "Mobilní klíč" } else { "jméno a heslo" };
                        let env = if p["environment"] == "test" { ", testovací prostředí" } else { "" };
                        let owner = p["box_name"].as_str().unwrap_or("");
                        let id = p["box_id"].as_str().unwrap_or("");
                        ProfileItem {
                            name: name.as_str().into(),
                            detail: format!("{owner} ({id}) · {method}{env}").into(),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default(),
        Err(e) => {
            a.set_error(format!("Seznam profilů nelze načíst: {e}").into());
            vec![]
        }
    };
    a.set_profiles(ModelRc::new(VecModel::from(rows)));
}

fn rows(list: &[Envelope], received: bool) -> ModelRc<MessageRow> {
    let v: Vec<MessageRow> = list
        .iter()
        .map(|m| MessageRow {
            id: m.dm_id.as_str().into(),
            when: when(&m.delivery_time).into(),
            party: if received { format!("{} ({})", m.sender, m.sender_box) } else { format!("{} ({})", m.recipient, m.recipient_box) }.into(),
            subject: m.subject.as_str().into(),
            status: ops::status_text(m.status).into(),
        })
        .collect();
    ModelRc::new(VecModel::from(v))
}

fn file_rows(files: &[Attachment]) -> ModelRc<FileRow> {
    let v: Vec<FileRow> = files
        .iter()
        .map(|f| {
            let (ext, rgb) = preview::badge(&f.name);
            FileRow {
                name: f.name.as_str().into(),
                size: size(f.content.len()).into(),
                ext: ext.into(),
                badge: slint::Color::from_rgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8),
                previewable: preview::kind(&f.name, &f.mime) != preview::Kind::None || is_zfo(&f.name),
            }
        })
        .collect();
    ModelRc::new(VecModel::from(v))
}

/// Podepsaná zpráva otevřeného detailu; stáhne se nejvýš jednou.
fn signed(st: &Shared, id: &str, direction: impl Into<Direction>) -> Result<Vec<u8>, String> {
    if let Some((cid, d)) = st.lock().unwrap().zfo.as_ref() {
        if cid == id {
            return Ok(d.clone());
        }
    }
    let received = match direction.into() {
        Direction::Unknown => return Err("Zdrojový soubor ZFO není dostupný.".into()),
        Direction::Received => true,
        Direction::Sent => false,
    };
    let d = ops::signed_zfo(&*session(st)?, id, received).map_err(err_text)?;
    st.lock().unwrap().zfo = Some((id.to_string(), d.clone()));
    Ok(d)
}

/// Čitelný opis doručenky v PDF z podepsané doručenky ZFO, doplněný o seznam písemností zprávy.
fn delivery_pdf(st: &Shared, id: &str, received: impl Into<Direction>, files: &[Attachment]) -> Result<Vec<u8>, String> {
    let dd = ops::signed_delivery_info(&*session(st)?, id).map_err(err_text)?;
    let parsed = zfo::parse(&dd)?;
    if !parsed.delivery_info {
        return Err("ISDS nevrátil doručenku.".into());
    }
    let msg = zfo::Parsed { files: files.to_vec(), ..Default::default() };
    receipt::render(&receipt::merge(parsed, Some(&msg)), received)
}

/// Stránky náhledu jako obrázky Slintu (vytváří se ve vlákně okna).
fn show_preview(a: &SchrankaApp, st: &Shared, name: &str, data: Vec<u8>, r: preview::Rendered, back: i32) {
    let imgs: Vec<slint::Image> = r
        .pages
        .into_iter()
        .map(|(w, h, px)| slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(&px, w, h)))
        .collect();
    a.set_p_name(name.into());
    a.set_p_note(r.note.into());
    a.set_p_text(r.text.unwrap_or_default().into());
    a.set_p_pages(ModelRc::new(VecModel::from(imgs)));
    a.set_p_back(back);
    st.lock().unwrap().preview = Some((name.to_string(), data));
    a.set_page(6);
}

fn is_zfo(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".zfo")
}

const MAX_ZFO: u64 = 150 << 20;

/// Otevře ZFO (datovou zprávu nebo doručenku) bez přihlášení: zpráva jako detail s přílohami, doručenka jako PDF.
fn open_zfo_bytes(a: &SchrankaApp, st: &Shared, name: &str, data: Vec<u8>, back: i32) -> Result<(), String> {
    let p = zfo::parse(&data)?;
    let direction = Direction::resolve(&p, &st.lock().unwrap().own_box);
    if p.delivery_info {
        let pdf = receipt::render(&p, direction)?;
        let r = preview::pdf_pages(&pdf, &format!("Doručenka ze souboru {name}. Podpis ZFO aplikace neověřuje. "))?;
        let id = if p.dm_id.is_empty() { "zprava".to_string() } else { p.dm_id.clone() };
        show_preview(a, st, &format!("DD_{id}.pdf"), pdf, r, back);
        return Ok(());
    }
    let mut meta = vec![
        format!("Odesílatel: {} ({})", p.sender.name, p.sender.box_id),
        format!("Adresát: {} ({})", p.recipient.name, p.recipient.box_id),
    ];
    let t = if p.delivery_time.is_empty() { String::new() } else { format!("Dodáno: {}   ", when(&p.delivery_time)) };
    meta.push(format!("{t}ID zprávy: {}", p.dm_id));
    if !p.to_hands.is_empty() {
        meta.push(format!("K rukám: {}", p.to_hands));
    }
    meta.push(format!("Otevřeno ze souboru {name}. Podpis ZFO aplikace neověřuje."));
    // Až po úspěšném načtení přesunout původní detail, nekopírovat jeho přílohy.
    {
        let mut g = st.lock().unwrap();
        if back == 3 {
            let parent = ParentDetail {
                subject: a.get_d_subject().to_string(),
                meta: a.get_d_meta().to_string(),
                detail: g.detail.take().ok_or("Chybí původní zpráva.")?,
                zfo: g.zfo.take(),
                offline: g.offline.take(),
                back: a.get_d_back(),
            };
            g.parents.push(parent);
        } else {
            g.parents.clear();
        }
    }
    a.set_status("".into());
    a.set_d_subject(if p.subject.is_empty() { name.into() } else { p.subject.as_str().into() });
    a.set_d_meta(meta.join("\n").into());
    a.set_d_files(file_rows(&p.files));
    a.set_d_received(direction == Direction::Received);
    a.set_d_offline(true);
    a.set_d_back(back);
    let mut g = st.lock().unwrap();
    g.zfo = Some((p.dm_id.clone(), data));
    g.offline = Some((p.clone(), None));
    g.detail = Some((p.dm_id, direction, p.files));
    drop(g);
    a.set_error(SharedString::new());
    a.set_page(3);
    Ok(())
}

/// Doručenka zprávy otevřené ze souboru: z načtené doručenky ZFO doplněné o údaje ze zprávy, jinak z obálky zprávy.
fn offline_delivery_pdf(st: &Shared) -> Option<Result<Vec<u8>, String>> {
    let g = st.lock().unwrap();
    let (msg, dd) = g.offline.as_ref()?;
    let d = match dd {
        Some(dd) => receipt::merge(dd.clone(), Some(msg)),
        None => msg.clone(),
    };
    let direction = Direction::resolve(msg, &g.own_box);
    drop(g);
    Some(receipt::render(&d, direction))
}

fn read_limited(path: &std::path::Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("Soubor nelze otevřít: {e}"))?;
    if meta.len() > MAX_ZFO {
        return Err("Soubor je pro datovou zprávu příliš velký.".into());
    }
    std::fs::read(path).map_err(|e| format!("Soubor nelze přečíst: {e}"))
}

fn remember_contacts(st: &Shared, list: &[Envelope], received: bool) {
    let mut g = st.lock().unwrap();
    for m in list {
        let (id, name) = if received { (&m.sender_box, &m.sender) } else { (&m.recipient_box, &m.recipient) };
        if ops::valid_box_id(id).is_some() && !g.contacts.iter().any(|c| &c.id == id) {
            g.contacts.push(ops::Found { id: id.clone(), name: name.clone(), ..Default::default() });
        }
    }
}

/// Bez diakritiky a malými písmeny, aby „rihа“ našlo „Říha“.
fn fold(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'á' | 'Á' => 'a', 'č' | 'Č' => 'c', 'ď' | 'Ď' => 'd', 'é' | 'É' | 'ě' | 'Ě' => 'e', 'í' | 'Í' => 'i',
            'ň' | 'Ň' => 'n', 'ó' | 'Ó' => 'o', 'ř' | 'Ř' => 'r', 'š' | 'Š' => 's', 'ť' | 'Ť' => 't',
            'ú' | 'Ú' | 'ů' | 'Ů' => 'u', 'ý' | 'Ý' => 'y', 'ž' | 'Ž' => 'z', c => c.to_ascii_lowercase(),
        })
        .collect()
}

fn box_rows(list: &[ops::Found], origin: &str) -> Vec<BoxRow> {
    list.iter()
        .map(|f| {
            let mut parts = vec![format!("ID {}", f.id)];
            if !f.ico.is_empty() {
                parts.push(format!("IČO {}", f.ico));
            }
            if !f.address.is_empty() {
                parts.push(f.address.clone());
            }
            let ty = ops::type_label(&f.db_type);
            if !ty.is_empty() {
                parts.push(ty.into());
            }
            BoxRow {
                id: f.id.as_str().into(),
                name: if f.name.is_empty() { f.id.as_str().into() } else { f.name.as_str().into() },
                detail: parts.join(" · ").into(),
                origin: if f.db_type.is_empty() { "kontakt".into() } else { origin.into() },
                warn: if f.send_options == "NONE" { "nelze doručit".into() } else { SharedString::new() },
            }
        })
        .collect()
}

fn show_results(a: &SchrankaApp, st: &Shared, list: Vec<ops::Found>, origin: &str, note: String) {
    a.set_n_results(ModelRc::new(VecModel::from(box_rows(&list, origin))));
    a.set_n_search_note(note.into());
    st.lock().unwrap().results = list;
}

fn session(st: &Shared) -> Result<Arc<Session>, String> {
    st.lock().unwrap().session.clone().ok_or_else(|| "Nejste přihlášeni.".to_string())
}

fn clear_selection(a: &SchrankaApp, st: &Shared) {
    a.set_can_use_id(false);
    a.set_n_recipient(SharedString::new());
    a.set_n_recipient_name(SharedString::new());
    show_results(a, st, vec![], "", String::new());
}

fn reset_box(a: &SchrankaApp, st: &Shared) {
    a.set_work_id(a.get_work_id().wrapping_add(1));
    a.set_busy(false);
    let old = std::mem::take(&mut *st.lock().unwrap());
    old.cancel.store(true, Ordering::Relaxed);
    drop(old);
    clear_selection(a, st);
    a.set_logged_in(false);
    a.set_box_label("".into());
    a.set_received(ModelRc::default());
    a.set_sent(ModelRc::default());
    a.set_inbox_confirmed(false);
    a.set_tab(0);
    a.set_n_files(ModelRc::default());
    a.set_n_query("".into());
    a.set_n_subject("".into());
    a.set_n_to_hands("".into());
    a.set_n_personal(false);
    a.set_n_scope(0);
    a.set_confirm_check(false);
    a.set_confirm_text("".into());
    a.set_d_subject("".into());
    a.set_d_meta("".into());
    a.set_d_files(ModelRc::default());
    a.set_d_offline(false);
    a.set_d_received(false);
    a.set_d_back(2);
    a.set_p_name("".into());
    a.set_p_note("".into());
    a.set_p_text("".into());
    a.set_p_pages(ModelRc::default());
    a.set_p_back(3);
    a.set_status("".into());
    a.set_error("".into());
    a.set_pending_delete("".into());
    a.set_secret("".into());
    a.set_username("".into());
    a.set_profile_name("".into());
}

fn has_draft(a: &SchrankaApp, st: &Shared) -> bool {
    !a.get_n_query().is_empty() || !a.get_n_recipient().is_empty()
        || !a.get_n_subject().is_empty() || !a.get_n_to_hands().is_empty()
        || a.get_n_personal() || !st.lock().unwrap().outgoing.is_empty()
}

fn enter_box(a: &SchrankaApp, st: &Shared, s: Session, label: String, id: String) {
    reset_box(a, st);
    {
        let mut g = st.lock().unwrap();
        g.session = Some(Arc::new(s));
        g.own_box = id;
    }
    a.set_box_label(label.into());
    a.set_logged_in(true);
    a.set_page(2);
}

fn save_dialog(name: &str) -> Option<std::path::PathBuf> {
    rfd::FileDialog::new().set_file_name(ops::safe_filename(name, "zprava")).save_file()
}

fn write_file(path: &std::path::Path, data: &[u8]) -> Result<(), String> {
    std::fs::write(path, data).map_err(|e| format!("Soubor {} nelze uložit: {e}", path.display()))
}

fn profile_revision(prof: &Value) -> Result<String, String> {
    prof["revision"].as_str()
        .filter(|rev| rev.len() == 32 && rev.bytes().all(|c| c.is_ascii_hexdigit()))
        .map(String::from)
        .ok_or_else(|| "Profil je neúplný nebo poškozený. Zvolte „Přidat schránku…“ a uložte ji pod novým názvem.".into())
}

fn finish_sent_refresh(a: &SchrankaApp, st: &Shared, id: &str, result: Result<Vec<Envelope>, String>) {
    a.set_error("".into());
    let confirmation = format!("Zpráva odeslána, ID {id}.");
    a.set_status(confirmation.into());
    match result {
        Ok(list) => {
            remember_contacts(st, &list, false);
            a.set_sent(rows(&list, false));
            if !list.iter().any(|m| m.dm_id == id) {
                a.set_status(format!("Zpráva odeslána, ID {id}. V seznamu zatím není. Zvolte později Obnovit.").into());
            }
        }
        Err(e) => a.set_error(format!("Selhala pouze obnova seznamu: {e}. Zvolte Obnovit, zprávu znovu neodesílejte.").into()),
    }
}

fn save_batch(dir: &std::path::Path, id: &str, files: &[Attachment],
    mut write: impl FnMut(&std::path::Path, &[u8]) -> Result<(), String>) -> (String, String) {
    let mut errors = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let name = ops::safe_filename(&f.name, &format!("{id}_priloha_{}", i + 1));
        let path = ops::unique_path(dir, &name);
        if let Err(e) = write(&path, &f.content) {
            errors.push(format!("{}: {e}", path.display()));
        }
    }
    (format!("Uloženo příloh: {} z {}. Složka: {}", files.len() - errors.len(), files.len(), dir.display()), errors.join("\n"))
}

fn write_attachment(path: &std::path::Path, data: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut file = std::fs::File::create_new(path).map_err(|e| e.to_string())?;
    if let Err(e) = file.write_all(data).and_then(|_| file.flush()) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(e.to_string());
    }
    Ok(())
}

fn read_batch(paths: Vec<std::path::PathBuf>) -> (Vec<Attachment>, String) {
    let mut files = Vec::new();
    let mut errors = Vec::new();
    for p in paths {
        match std::fs::read(&p) {
            Ok(content) => {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                files.push(Attachment { mime: ops::mime_for(&name).into(), name, content });
            }
            Err(e) => errors.push(format!("Soubor {} nelze přečíst: {e}", p.display())),
        }
    }
    (files, errors.join("\n"))
}

fn main() -> ExitCode {
    store::set_namespace(NAMESPACE);
    #[cfg(feature = "demo")]
    let demo = std::env::args().skip_while(|a| a != "--demo").nth(1).map(|d| {
        // ukázka nesmí sáhnout na skutečné profily
        std::env::set_var("ISDS_SCHRANKA_DIR", std::env::temp_dir().join("isds-schranka-demo"));
        (demo::install(), std::path::PathBuf::from(d))
    });
    let app = match SchrankaApp::new() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Okno aplikace nelze otevřít ({e}).");
            return ExitCode::FAILURE;
        }
    };
    app.set_version(env!("CARGO_PKG_VERSION").into());
    app.set_store_label(Store::Keyring.label().into());
    refresh_profiles(&app);
    let st: Shared = Arc::new(Mutex::new(State::default()));
    bind_handlers(&app, &st);
    run_app(app, st, #[cfg(feature = "demo")] demo)
}

fn bind_handlers(app: &SchrankaApp, st: &Shared) {
    let weak = app.as_weak();

    app.on_open_url(|u| open_url(&u));

    let w = weak.clone();
    let s = st.clone();
    app.on_cancel(move || {
        s.lock().unwrap().cancel.store(true, Ordering::Relaxed);
        if let Some(a) = w.upgrade() {
            a.set_status("Ruším…".into());
        }
    });

    let w = weak.clone();
    app.on_add_profile(move || {
        let Some(a) = w.upgrade() else { return };
        let data = profiles().unwrap_or_else(|_| json!({"profiles": {}}));
        a.set_profile_name(free_name(&data, "schranka").into());
        a.set_username(SharedString::new());
        a.set_secret(SharedString::new());
        a.set_error(SharedString::new());
        a.set_page(1);
    });

    let w = weak.clone();
    app.on_delete_profile(move |name| {
        let Some(a) = w.upgrade() else { return };
        match profiles().and_then(|d| delete_profile(&state_dir(), d, &name, &Store::Keyring)) {
            Ok(()) => a.set_status(format!("Profil „{name}“ i jeho údaje jsou smazány.").into()),
            Err(e) => a.set_error(format!("Smazání selhalo: {e:?}").into()),
        }
        refresh_profiles(&a);
    });

    // Ověření a uložení nového profilu; po úspěchu rovnou otevře schránku.
    let w = weak.clone();
    let s = st.clone();
    app.on_verify_and_save(move || {
        let Some(a) = w.upgrade() else { return };
        let name = a.get_profile_name().trim().to_string();
        if !valid_profile(&name) {
            a.set_error("Název profilu: 1–32 znaků, jen písmena bez diakritiky, číslice, _ a -.".into());
            return;
        }
        let username = Zeroizing::new(a.get_username().trim().to_string());
        let secret = Zeroizing::new(a.get_secret().to_string());
        let mobile = a.get_method() == 0;
        let test = a.get_test_env();
        let cancel = Arc::new(AtomicBool::new(false));
        s.lock().unwrap().cancel = cancel.clone();
        let w2 = w.clone();
        work(
            &w,
            if mobile { "Čekám na potvrzení v aplikaci Mobilní klíč…" } else { "Ověřuji přihlášení…" },
            move || {
                let session = if mobile {
                    let w3 = w2.clone();
                    Session::mobile_key(&username, &secret, test, &cancel, move || {
                        let _ = w3.upgrade_in_event_loop(|a| a.set_status("Potvrďte přihlášení v telefonu.".into()));
                    })
                } else {
                    Ok(Session::password(&username, &secret, test))
                }
                .map_err(err_text)?;
                let acc = session.account().map_err(err_text)?;
                let data = profiles()?;
                let p = json!({
                    "method": if mobile { "mobile_key" } else { "password" },
                    "environment": if test { "test" } else { "prod" },
                    "box_id": acc.box_id,
                    "box_name": acc.box_name,
                });
                save_profile(&state_dir(), data, &name, p, false, &Store::Keyring, (&username, &secret))
                    .map_err(|e| format!("Přihlášení je v pořádku, ale uložení selhalo: {e:?}"))?;
                Ok((session, format!("{} ({})", acc.box_name, acc.box_id), acc.box_id))
            },
            {
                let s = s.clone();
                move |a, (session, label, id)| {
                    refresh_profiles(a);
                    enter_box(a, &s, session, label, id);
                }
            },
        );
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_login(move |name| {
        let name = name.to_string();
        let prof = match profiles() {
            Ok(d) => d["profiles"][&name].clone(),
            Err(e) => {
                if let Some(a) = w.upgrade() {
                    a.set_error(e.into());
                }
                return;
            }
        };
        let rev = match profile_revision(&prof) {
            Ok(rev) => rev,
            Err(e) => {
                if let Some(a) = w.upgrade() { a.set_error(e.into()); }
                return;
            }
        };
        let mobile = prof["method"] == "mobile_key";
        let test = prof["environment"] == "test";
        let label = format!("{} ({})", prof["box_name"].as_str().unwrap_or(&name), prof["box_id"].as_str().unwrap_or(""));
        let cancel = Arc::new(AtomicBool::new(false));
        s.lock().unwrap().cancel = cancel.clone();
        let w2 = w.clone();
        work(
            &w,
            if mobile { "Čekám na potvrzení v aplikaci Mobilní klíč…" } else { "Přihlašuji…" },
            move || {
                let key = format!("{name}:{rev}");
                let username = Store::get(&format!("{key}:username"))?;
                let secret = Store::get(&format!("{key}:secret"))?;
                let session = if mobile {
                    let w3 = w2.clone();
                    Session::mobile_key(&username, &secret, test, &cancel, move || {
                        let _ = w3.upgrade_in_event_loop(|a| a.set_status("Potvrďte přihlášení v telefonu.".into()));
                    })
                } else {
                    Ok(Session::password(&username, &secret, test))
                }
                .map_err(err_text)?;
                // Ověří přihlášení (jen údaje o schránce, nic se nedoručuje).
                let account = session.account().map_err(err_text)?;
                Ok((session, account.box_id))
            },
            {
                let s = s.clone();
                move |a, (session, id)| enter_box(a, &s, session, label, id)
            },
        );
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_logout(move || {
        if let Some(a) = w.upgrade() {
            if a.get_busy() { return; }
            reset_box(&a, &s);
            a.set_page(0);
        }
    });

    for received in [true, false] {
        let w = weak.clone();
        let s = st.clone();
        let f = move || {
            let s = s.clone();
            let s2 = s.clone();
            work(
                &w,
                "Načítám seznam zpráv…",
                move || ops::list(&*session(&s)?, received, 1000).map_err(err_text),
                move |a, list| {
                    remember_contacts(&s2, &list, received);
                    if received {
                        a.set_inbox_confirmed(true);
                        a.set_received(rows(&list, true));
                    } else {
                        a.set_sent(rows(&list, false));
                    }
                    if list.is_empty() {
                        a.set_status("Žádné zprávy.".into());
                    }
                },
            )
        };
        if received {
            app.on_load_inbox(f);
        } else {
            app.on_load_sent(f);
        }
    }

    let w = weak.clone();
    let s = st.clone();
    app.on_open_message(move |received, id| {
        let id = id.to_string();
        let s2 = s.clone();
        let (list, idx) = {
            let Some(a) = w.upgrade() else { return };
            let model = if received { a.get_received() } else { a.get_sent() };
            let idx = (0..slint::Model::row_count(&model)).find(|&i| slint::Model::row_data(&model, i).map(|r| r.id == id.as_str()).unwrap_or(false));
            (model, idx)
        };
        let row = idx.and_then(|i| slint::Model::row_data(&list, i));
        work(
            &w,
            "Stahuji zprávu…",
            move || {
                if received {
                    let (env, files) = ops::download_received(&*session(&s2)?, &id).map_err(err_text)?;
                    Ok((id, Some(env), files, None))
                } else {
                    // Odeslaná zpráva: přílohy jsou jen v podepsané zprávě ZFO (nic se tím nedoručuje).
                    let data = ops::signed_zfo(&*session(&s2)?, &id, false).map_err(err_text)?;
                    let files = zfo::parse(&data)?.files;
                    Ok((id, None, files, Some(data)))
                }
            },
            {
                let s = s.clone();
                move |a: &SchrankaApp, (id, env, files, signed): (String, Option<Envelope>, Vec<Attachment>, Option<Vec<u8>>)| {
                    let (subject, meta) = match (&env, &row) {
                        (Some(e), _) => (
                            e.subject.clone(),
                            format!(
                                "Odesílatel: {} ({})\nDodáno: {}   ID zprávy: {}{}{}",
                                e.sender, e.sender_box, when(&e.delivery_time), e.dm_id,
                                if e.to_hands.is_empty() { String::new() } else { format!("\nK rukám: {}", e.to_hands) },
                                if e.personal_delivery { "\nDo vlastních rukou" } else { "" }
                            ),
                        ),
                        (None, Some(r)) => (r.subject.to_string(), format!("Adresát: {}\nDodáno: {}   ID zprávy: {}\nStav: {}", r.party, r.when, r.id, r.status)),
                        _ => (String::new(), String::new()),
                    };
                    a.set_d_subject(subject.into());
                    a.set_d_meta(meta.into());
                    a.set_d_files(file_rows(&files));
                    a.set_d_received(received);
                    a.set_d_offline(false);
                    a.set_d_back(2);
                    let mut g = s.lock().unwrap();
                    g.zfo = signed.map(|d| (id.clone(), d));
                    g.parents.clear();
                    g.offline = None;
                    g.detail = Some((id, received.into(), files));
                    drop(g);
                    a.set_page(3);
                }
            },
        );
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_back_detail(move || {
        let Some(a) = w.upgrade() else { return };
        if a.get_busy() { return; }
        let mut g = s.lock().unwrap();
        a.set_status("".into());
        a.set_error("".into());
        if let Some(parent) = g.parents.pop() {
            a.set_d_subject(parent.subject.into());
            a.set_d_meta(parent.meta.into());
            a.set_d_files(file_rows(&parent.detail.2));
            a.set_d_received(parent.detail.1 == Direction::Received);
            a.set_d_offline(parent.offline.is_some());
            a.set_d_back(parent.back);
            g.detail = Some(parent.detail);
            g.offline = parent.offline;
            g.zfo = parent.zfo;
        } else {
            g.detail = None;
            g.offline = None;
            g.zfo = None;
            a.set_page(a.get_d_back());
        }
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_save_files(move || {
        if w.upgrade().is_none_or(|a| a.get_busy()) { return; }
        let Some(dir) = rfd::FileDialog::new().set_title("Složka pro přílohy").pick_folder() else { return };
        let Some((id, _, files)) = s.lock().unwrap().detail.clone() else { return };
        work(&w, "Ukládám přílohy…", move || Ok(save_batch(&dir, &id, &files, write_attachment)),
            |a, (status, errors)| {
                a.set_status(status.into());
                a.set_error(errors.into());
            });
    });

    for delivery in [false, true] {
        let w = weak.clone();
        let s = st.clone();
        let f = move || {
            let Some((id, received, _)) = s.lock().unwrap().detail.as_ref().map(|d| (d.0.clone(), d.1, ())) else { return };
            let name = if delivery { format!("DD_{id}.zfo") } else { format!("{}_{id}.zfo", received.prefix()) };
            let Some(path) = save_dialog(&name) else { return };
            let s = s.clone();
            work(
                &w,
                "Stahuji podepsanou zprávu…",
                move || {
                    let data = if delivery { ops::signed_delivery_info(&*session(&s)?, &id).map_err(err_text)? } else { signed(&s, &id, received)? };
                    write_file(&path, &data)?;
                    Ok(path)
                },
                |a, p| a.set_status(format!("Uloženo: {}", p.display()).into()),
            );
        };
        if delivery {
            app.on_save_delivery_info(f);
        } else {
            app.on_save_zfo(f);
        }
    }

    let w = weak.clone();
    let s = st.clone();
    app.on_load_delivery_zfo(move || {
        let Some(a) = w.upgrade() else { return };
        let Some(path) = rfd::FileDialog::new().set_title("Načíst doručenku ZFO k této zprávě").add_filter("Doručenka ZFO", &["zfo", "ZFO"]).pick_file() else { return };
        let r = read_limited(&path).and_then(|d| zfo::parse(&d)).and_then(|dd| {
            let mut g = s.lock().unwrap();
            let Some(o) = g.offline.as_mut() else { return Err("Není otevřena zpráva ze souboru.".to_string()) };
            if !dd.delivery_info {
                return Err("Soubor není doručenka, ale datová zpráva.".into());
            }
            if !o.0.dm_id.is_empty() && dd.dm_id != o.0.dm_id {
                return Err(format!("Doručenka patří ke zprávě {}, ne ke zprávě {}.", dd.dm_id, o.0.dm_id));
            }
            o.1 = Some(dd);
            Ok(())
        });
        match r {
            Ok(()) => a.set_status("Doručenka načtena. Zobrazíte ji tlačítkem Náhled.".into()),
            Err(e) => a.set_error(e.into()),
        }
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_open_zfo(move || {
        let Some(a) = w.upgrade() else { return };
        let Some(path) = rfd::FileDialog::new().set_title("Otevřít datovou zprávu nebo doručenku").add_filter("Datová zpráva ZFO", &["zfo", "ZFO"]).pick_file() else { return };
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let back = a.get_page();
        if let Err(e) = read_limited(&path).and_then(|d| open_zfo_bytes(&a, &s, &name, d, back)) {
            a.set_error(e.into());
        }
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_preview_file(move |i| {
        let Some(f) = s.lock().unwrap().detail.as_ref().and_then(|d| d.2.get(i as usize).cloned()) else { return };
        if is_zfo(&f.name) {
            if let Some(a) = w.upgrade() {
                if let Err(e) = open_zfo_bytes(&a, &s, &f.name, f.content, 3) {
                    a.set_error(e.into());
                }
            }
            return;
        }
        if preview::kind(&f.name, &f.mime) == preview::Kind::None {
            if let Some(a) = w.upgrade() {
                a.set_error("Náhled tohoto formátu není k dispozici. Soubor uložte a otevřete v jiné aplikaci.".into());
            }
            return;
        }
        let s = s.clone();
        work(
            &w,
            "Připravuji náhled…",
            move || preview::render(&f.name, &f.mime, &f.content).map(|r| (f, r)),
            move |a, (f, r)| show_preview(a, &s, &f.name, f.content, r, 3),
        );
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_preview_delivery(move || {
        let Some((id, received, files)) = s.lock().unwrap().detail.clone() else { return };
        if let Some(Some(r)) = w.upgrade().filter(|a| a.get_d_offline()).map(|_| offline_delivery_pdf(&s)) {
            let Some(a) = w.upgrade() else { return };
            let note = if s.lock().unwrap().offline.as_ref().is_some_and(|o| o.1.is_some()) {
                "Čitelný opis doručenky ze souboru ZFO. Podpis aplikace neověřuje. "
            } else {
                "Opis údajů o dodání a doručení z obálky zprávy. Úplnou doručenku načtěte tlačítkem „Načíst doručenku ZFO…“. "
            };
            match r.and_then(|pdf| preview::pdf_pages(&pdf, note).map(|v| (pdf, v))) {
                Ok((pdf, v)) => show_preview(&a, &s, &format!("DD_{id}.pdf"), pdf, v, 3),
                Err(e) => a.set_error(e.into()),
            }
            return;
        }
        let s2 = s.clone();
        let s3 = s.clone();
        work(
            &w,
            "Stahuji doručenku…",
            move || {
                let pdf = delivery_pdf(&s2, &id, received, &files)?;
                let r = preview::pdf_pages(&pdf, "Čitelný opis doručenky. Právně relevantní je podepsaná doručenka ZFO. ")?;
                Ok((format!("DD_{id}.pdf"), pdf, r))
            },
            move |a, (name, pdf, r)| show_preview(a, &s3, &name, pdf, r, 3),
        );
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_save_delivery_pdf(move || {
        let Some((id, received, files)) = s.lock().unwrap().detail.clone() else { return };
        let Some(path) = save_dialog(&format!("DD_{id}.pdf")) else { return };
        if let Some(Some(r)) = w.upgrade().filter(|a| a.get_d_offline()).map(|_| offline_delivery_pdf(&s)) {
            if let Some(a) = w.upgrade() {
                match r.and_then(|pdf| write_file(&path, &pdf)) {
                    Ok(()) => a.set_status(format!("Uloženo: {}", path.display()).into()),
                    Err(e) => a.set_error(e.into()),
                }
            }
            return;
        }
        let s = s.clone();
        work(
            &w,
            "Vytvářím doručenku v PDF…",
            move || {
                write_file(&path, &delivery_pdf(&s, &id, received, &files)?)?;
                Ok(path)
            },
            |a, p| a.set_status(format!("Uloženo: {}", p.display()).into()),
        );
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_save_preview(move || {
        let Some(a) = w.upgrade() else { return };
        let Some((name, data)) = s.lock().unwrap().preview.clone() else { return };
        let Some(path) = save_dialog(&name) else { return };
        match write_file(&path, &data) {
            Ok(()) => a.set_status(format!("Uloženo: {}", path.display()).into()),
            Err(e) => a.set_error(e.into()),
        }
    });

    // Přeposlání: nová zpráva s předmětem „Fwd: …“, přílohami původní zprávy a původní podepsanou zprávou ZFO.
    // Odeslání pak jde stejnou cestou jako každá jiná zpráva, tj. jen přes potvrzovací obrazovku.
    let w = weak.clone();
    let s = st.clone();
    app.on_forward(move || {
        let Some(a) = w.upgrade() else { return };
        if a.get_busy() || !a.get_logged_in() { return; }
        if a.get_page() == 3 && has_draft(&a, &s) {
            a.set_page(7);
            return;
        }
        if !matches!(a.get_page(), 3 | 7) { return; }
        a.set_page(3);
        let Some((id, received, files)) = s.lock().unwrap().detail.clone() else { return };
        let subject = w.upgrade().map(|a| a.get_d_subject().to_string()).unwrap_or_default();
        let s2 = s.clone();
        let s3 = s.clone();
        work(
            &w,
            "Připravuji přeposlání…",
            move || Ok(signed(&s2, &id, received).map(|z| (id, z)).ok()),
            move |a, zfo| {
                let mut g = s3.lock().unwrap();
                g.outgoing = files.clone();
                g.parents.clear();
                let note = match zfo {
                    Some((id, data)) => {
                        let prefix = received.prefix();
                        g.outgoing.push(Attachment { name: format!("{prefix}_{id}.zfo"), mime: ops::mime_for("x.zfo").into(), content: data });
                        "Přiloženy jsou dokumenty zprávy a původní podepsaná zpráva ZFO. Soubory můžete odebrat."
                    }
                    None => "Přiloženy jsou dokumenty zprávy. Původní podepsanou zprávu ZFO se nepodařilo stáhnout.",
                };
                a.set_n_files(file_rows(&g.outgoing));
                drop(g);
                let clean = subject.trim();
                let lower = clean.to_lowercase();
                let fwd = if ["fwd:", "fw:", "přeposláno:", "preposlano:"].iter().any(|p| lower.starts_with(p)) { clean.to_string() } else { format!("Fwd: {clean}") };
                a.set_n_subject(fwd.chars().take(255).collect::<String>().into());
                clear_selection(a, &s3);
                a.set_n_query(SharedString::new());
                a.set_n_scope(0);
                a.set_confirm_check(false);
                a.set_confirm_text("".into());
                a.set_n_to_hands(SharedString::new());
                a.set_n_personal(false);
                a.set_tab(2);
                a.set_page(2);
                a.set_status(note.into());
            },
        );
    });

    // Dotaz není výběr. Ruční ID musí uživatel výslovně potvrdit.
    let w = weak.clone();
    let s = st.clone();
    app.on_query_changed(move |text| {
        let Some(a) = w.upgrade() else { return };
        let q = fold(text.trim());
        clear_selection(&a, &s);
        a.set_can_use_id(ops::search_type(&text) == "DBID");
        if q.chars().count() < 2 {
            show_results(&a, &s, vec![], "", String::new());
            return;
        }
        let hits: Vec<ops::Found> = s
            .lock()
            .unwrap()
            .contacts
            .iter()
            .filter(|c| fold(&c.name).contains(&q) || c.id.contains(&q))
            .take(8)
            .cloned()
            .collect();
        show_results(&a, &s, hits, "kontakt", String::new());
    });

    // Hledání v seznamu datových schránek (ISDSSearch3), volitelně jen v jednom typu schránek.
    let w = weak.clone();
    let s = st.clone();
    app.on_search_isds(move || {
        let Some(a) = w.upgrade() else { return };
        if a.get_busy() { return; }
        clear_selection(&a, &s);
        let q = a.get_n_query().to_string();
        let scope = ["ALL", "PO", "FO", "OVM", "PFO"][a.get_n_scope().clamp(0, 4) as usize];
        let s2 = s.clone();
        let s3 = s.clone();
        work(
            &w,
            "Hledám v seznamu datových schránek…",
            move || ops::search_boxes(&*session(&s2)?, &q, scope, 0).map_err(err_text),
            move |a, (list, total, last)| {
                let note = if list.is_empty() {
                    "Žádná schránka nebyla nalezena. Zkuste jiný výraz nebo typ schránky.".to_string()
                } else if !last || total > list.len() as u64 {
                    format!("Nalezeno {total}, zobrazeno prvních {}. Upřesněte hledání.", list.len())
                } else {
                    format!("Nalezeno {total}.")
                };
                show_results(a, &s3, list, "ISDS", note);
            },
        );
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_use_id(move || {
        let Some(a) = w.upgrade() else { return };
        let q = a.get_n_query();
        if a.get_busy() || !a.get_can_use_id() || ops::search_type(&q) != "DBID" { return; }
        if let Some(id) = ops::valid_box_id(&q) {
            clear_selection(&a, &s);
            a.set_n_recipient(id.into());
            a.set_error("".into());
        }
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_pick_box(move |i| {
        let Some(a) = w.upgrade() else { return };
        if a.get_busy() { return; }
        let Some(f) = s.lock().unwrap().results.get(i as usize).cloned() else { return };
        if f.send_options == "NONE" {
            a.set_error("Do této schránky nelze dodat datovou zprávu (schránka je znepřístupněná nebo nepřijímá zprávy).".into());
            return;
        }
        let mut label = if f.name.is_empty() { f.id.clone() } else { f.name.clone() };
        if !f.address.is_empty() {
            label = format!("{label}, {}", f.address);
        }
        let ty = ops::type_label(&f.db_type);
        if !ty.is_empty() {
            label = format!("{label} · {ty}");
        }
        a.set_can_use_id(false);
        a.set_n_recipient(f.id.as_str().into());
        a.set_n_recipient_name(label.into());
        a.set_n_query(if f.name.is_empty() { f.id.as_str().into() } else { f.name.as_str().into() });
        a.set_error(SharedString::new());
        show_results(&a, &s, vec![], "", String::new());
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_add_files(move || {
        if w.upgrade().is_none_or(|a| a.get_busy()) { return; }
        let Some(paths) = rfd::FileDialog::new().set_title("Dokumenty k odeslání").pick_files() else { return };
        let total = paths.len();
        let s = s.clone();
        work(&w, "Načítám přílohy…", move || Ok(read_batch(paths)), move |a, (files, errors)| {
            if !errors.is_empty() {
                a.set_status(format!("Přidáno příloh: {} z {total}. Zkontrolujte seznam dokumentů.", files.len()).into());
            }
            a.set_error(errors.into());
            let mut g = s.lock().unwrap();
            g.outgoing.extend(files);
            a.set_n_files(file_rows(&g.outgoing));
        });
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_remove_file(move |i| {
        let Some(a) = w.upgrade() else { return };
        let mut g = s.lock().unwrap();
        if (i as usize) < g.outgoing.len() {
            g.outgoing.remove(i as usize);
        }
        a.set_n_files(file_rows(&g.outgoing));
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_review_send(move || {
        let Some(a) = w.upgrade() else { return };
        let Some(rec) = ops::valid_box_id(&a.get_n_recipient()) else {
            a.set_error("ID schránky adresáta má 7 znaků (a–z, 0–9).".into());
            return;
        };
        let g = s.lock().unwrap();
        let total: usize = g.outgoing.iter().map(|f| f.content.len()).sum();
        let files = g.outgoing.iter().map(|f| format!("  • {} ({})", f.name, size(f.content.len()))).collect::<Vec<_>>().join("\n");
        let name = a.get_n_recipient_name();
        let to_hands = a.get_n_to_hands();
        a.set_confirm_text(
            format!(
                "Z: {}\nAdresát: {rec}{}\nVěc: {}{}{}\nDokumenty ({}, celkem {}):\n{files}",
                a.get_box_label(),
                if name.is_empty() { " (neověřeno vyhledáním)".to_string() } else { format!(" – {name}") },
                a.get_n_subject().trim(),
                if to_hands.trim().is_empty() { String::new() } else { format!("\nK rukám: {}", to_hands.trim()) },
                if a.get_n_personal() { "\nDo vlastních rukou" } else { "" },
                g.outgoing.len(),
                size(total),
            )
            .into(),
        );
        a.set_confirm_check(false);
        a.set_error(SharedString::new());
        a.set_page(4);
    });

    // Jediné místo, které odesílá. Spustí se jen tlačítkem Odeslat po zaškrtnutí potvrzení.
    let w = weak.clone();
    let s = st.clone();
    app.on_send_confirmed(move || {
        let Some(a) = w.upgrade() else { return };
        if !a.get_confirm_check() {
            return;
        }
        let m = ops::Outgoing {
            recipient: a.get_n_recipient().to_string(),
            subject: a.get_n_subject().to_string(),
            to_hands: a.get_n_to_hands().to_string(),
            personal_delivery: a.get_n_personal(),
            files: s.lock().unwrap().outgoing.clone(),
        };
        let s2 = s.clone();
        work(
            &w,
            "Odesílám…",
            move || ops::send(&*session(&s2)?, &m).map_err(err_text),
            {
                let s = s.clone();
                move |a, id: String| {
                    s.lock().unwrap().outgoing.clear();
                    a.set_n_files(ModelRc::default());
                    clear_selection(a, &s);
                    a.set_n_query(SharedString::new());
                    a.set_n_subject(SharedString::new());
                    a.set_n_to_hands(SharedString::new());
                    a.set_n_personal(false);
                    a.set_confirm_check(false);
                    a.set_tab(1);
                    a.set_page(2);
                    let reader = s.clone();
                    // Potvrzené odeslání už neopakovat ani při chybě samostatného čtení.
                    work(&a.as_weak(), &format!("Zpráva odeslána, ID {id}. Obnovuji odeslané…"),
                        move || Ok(session(&reader).and_then(|ses| ops::list(&ses, false, 1000).map_err(err_text))),
                        move |a, result| finish_sent_refresh(a, &s, &id, result));
                }
            },
        );
    });

}

fn run_app(app: SchrankaApp, st: Shared,
    #[cfg(feature = "demo")] demo: Option<(std::rc::Rc<slint::platform::software_renderer::MinimalSoftwareWindow>, std::path::PathBuf)>,
) -> ExitCode {
    // Debug builds only: open a given page with sample data for screenshots (no network, no credentials).
    #[cfg(debug_assertions)]
    if let Some(p) = std::env::var("ISDS_SCHRANKA_DEBUG_PAGE").ok().and_then(|v| v.parse::<i32>().ok()) {
        let sample = |id: &str, t: &str, who: &str, subj: &str, st: i32| Envelope {
            dm_id: id.into(), delivery_time: t.into(), sender: who.into(), sender_box: "abc1234".into(),
            recipient: who.into(), recipient_box: "xyz7890".into(), subject: subj.into(), status: st, ..Default::default()
        };
        let inbox = vec![
            sample("1820090001", "2026-12-30T09:41:00", "Obvodní soud pro Prahu 5", "Usnesení – 12 C 345/2026", 6),
            sample("1820090002", "2026-12-29T14:05:00", "Finanční úřad pro hlavní město Prahu", "Výzva k podání vysvětlení", 7),
            sample("1820090003", "2026-12-22T08:12:00", "Česká správa sociálního zabezpečení", "Potvrzení o přijetí podání", 5),
        ];
        app.set_profiles(ModelRc::new(VecModel::from(vec![
            ProfileItem { name: "kancelar".into(), detail: "Ukázková kancelář s.r.o. (abc1234) · jméno a heslo".into() },
            ProfileItem { name: "osobni".into(), detail: "Jan Ukázka (def5678) · Mobilní klíč".into() },
        ])));
        app.set_box_label("Ukázková kancelář s.r.o. (abc1234)".into());
        app.set_received(rows(&inbox, true));
        app.set_sent(rows(&inbox, false));
        app.set_d_subject("Usnesení – 12 C 345/2026".into());
        app.set_d_meta("Odesílatel: Obvodní soud pro Prahu 5 (abc1234)\nDodáno: 30.12.2026 09:41   ID zprávy: 1820090001".into());
        app.set_d_received(true);
        let files = vec![
            Attachment { name: "usneseni.pdf".into(), mime: String::new(), content: vec![0; 156_148] },
            Attachment { name: "navrh-smlouvy.docx".into(), mime: String::new(), content: vec![0; 41_000] },
            Attachment { name: "fotografie.jpg".into(), mime: String::new(), content: vec![0; 812_000] },
            Attachment { name: "DZ_1820090001.zfo".into(), mime: String::new(), content: vec![0; 226_613] },
        ];
        app.set_d_files(file_rows(&files));
        app.set_n_recipient("xyz7890".into());
        app.set_n_query("Obvodní soud pro Prahu 5".into());
        app.set_n_recipient_name("Obvodní soud pro Prahu 5, Praha 5 (typ OVM)".into());
        app.set_n_subject("Návrh na vydání platebního rozkazu".into());
        app.set_n_files(file_rows(&files));
        app.set_confirm_text("Z: Ukázková kancelář s.r.o. (abc1234)\nAdresát: xyz7890 – Obvodní soud pro Prahu 5, Praha 5 (typ OVM)\nVěc: Návrh na vydání platebního rozkazu\nDokumenty (2, celkem 192 kB):\n  • usneseni.pdf (152 kB)\n  • pouceni.pdf (40 kB)".into());
        match p {
            6 => {
                let mut d = zfo::Parsed { dm_id: "1820090001".into(), subject: "Usnesení – 12 C 345/2026".into(), status: 6, message_type: "V".into(), ..Default::default() };
                d.sender = zfo::Party { name: "Obvodní soud pro Prahu 5".into(), box_id: "abc1234".into(), address: "Praha 5".into() };
                d.recipient = zfo::Party { name: "Ukázková kancelář s.r.o.".into(), box_id: "def5678".into(), address: "Praha 1".into() };
                d.delivery_time = "2026-12-30T09:41:00+01:00".into();
                d.acceptance_time = "2026-12-30T10:02:13+01:00".into();
                d.events = vec![("2026-12-30T09:41:00+01:00".into(), "EV5: Zpráva byla dodána.".into()), ("2026-12-30T10:02:13+01:00".into(), "EV4: Zpráva byla doručena přihlášením.".into())];
                d.files = files[..2].to_vec();
                if let Ok(pdf) = receipt::render(&d, true) {
                    if let Ok(r) = preview::pdf_pages(&pdf, "Čitelný opis doručenky. Právně relevantní je podepsaná doručenka ZFO. ") {
                        show_preview(&app, &st, "DD_1820090001.pdf", pdf, r, 3);
                    }
                }
            }
            20..=22 => {
                app.set_inbox_confirmed(true);
                app.set_tab(p - 20);
                app.set_page(2);
            }
            p => app.set_page(p),
        }
    }

    // Soubor ZFO předaný při spuštění (dvojklik ve Windows a Linuxu, „Otevřít v programu“).
    if let Some(path) = std::env::args_os().skip(1).map(std::path::PathBuf::from).find(|p| is_zfo(&p.to_string_lossy())) {
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if let Err(e) = read_limited(&path).and_then(|d| open_zfo_bytes(&app, &st, &name, d, 0)) {
            app.set_error(e.into());
        }
    }

    #[cfg(feature = "demo")]
    if let Some((win, dir)) = demo {
        demo_scenes::run(&app, &st, win, &dir);
        return ExitCode::SUCCESS;
    }

    let r = app.run();
    st.lock().unwrap().session = None;
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Okno aplikace selhalo ({e}).");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod regression;

#[cfg(test)]
mod live_prod {
    use super::*;

    /// Ostrá schránka, jen nedoručující operace (odeslané zprávy, jejich ZFO a doručenky).
    /// Vypisuje jen typy souborů, počty stran a velikosti. PNG ukládá jen u testovacího PDF a u opisu doručenky.
    /// ISDS_LIVE_PROFILE=<profil> cargo test live_prod -- --ignored --nocapture
    #[test]
    #[ignore]
    fn preview_sent_messages() {
        let name = std::env::var("ISDS_LIVE_PROFILE").expect("ISDS_LIVE_PROFILE");
        let data = profiles().unwrap();
        let p = data["profiles"][&name].clone();
        assert_eq!(p["method"], "password", "test je jen pro heslo");
        let key = format!("{name}:{}", p["revision"].as_str().unwrap());
        let user = Store::get(&format!("{key}:username")).unwrap();
        let secret = Store::get(&format!("{key}:secret")).unwrap();
        let st: Shared = Arc::new(Mutex::new(State::default()));
        st.lock().unwrap().session = Some(Arc::new(Session::password(&user, &secret, p["environment"] == "test")));
        let out = std::env::temp_dir().join("isds-schranka-nahled-test");
        std::fs::create_dir_all(&out).unwrap();
        let sent = ops::list(&session(&st).unwrap(), false, 5).unwrap();
        println!("odeslané: {} zpráv", sent.len());
        for m in &sent {
            let zfo_data = signed(&st, &m.dm_id, false).unwrap();
            let files = zfo::parse(&zfo_data).unwrap().files;
            for f in &files {
                let k = preview::kind(&f.name, &f.mime);
                let r = preview::render(&f.name, &f.mime, &f.content);
                match &r {
                    Ok(r) => println!("  zpráva {}: {:?} {} B → {} stran{}", m.dm_id, k, f.content.len(), r.pages.len(), if r.text.is_some() { " + text" } else { "" }),
                    Err(e) => println!("  zpráva {}: {:?} {} B → bez náhledu: {e}", m.dm_id, k, f.content.len()),
                }
                if f.name == "test-isds-schranka.pdf" {
                    if let Ok(r) = r {
                        let (w, h, px) = &r.pages[0];
                        let img = image::RgbaImage::from_raw(*w, *h, px.clone()).unwrap();
                        img.save(out.join(format!("priloha_{}.png", m.dm_id))).unwrap();
                    }
                }
            }
            let pdf = delivery_pdf(&st, &m.dm_id, false, &files).unwrap();
            let r = preview::pdf_pages(&pdf, "").unwrap();
            println!("  doručenka {}: PDF {} B, {} stran", m.dm_id, pdf.len(), r.pages.len());
            if files.iter().any(|f| f.name == "test-isds-schranka.pdf") {
                std::fs::write(out.join(format!("DD_{}.pdf", m.dm_id)), &pdf).unwrap();
            }
        }
        println!("testovací náhledy: {}", out.display());
    }

    /// Jen čtení: hledání v ISDS a otevření ZFO ze souboru. Nevypisuje obsah zpráv.
    /// ISDS_LIVE_PROFILE=<profil> cargo test live_prod::search_and_zfo -- --ignored --nocapture
    #[test]
    #[ignore]
    fn search_and_zfo() {
        let name = std::env::var("ISDS_LIVE_PROFILE").expect("ISDS_LIVE_PROFILE");
        let data = profiles().unwrap();
        let p = data["profiles"][&name].clone();
        assert_eq!(p["method"], "password", "test je jen pro heslo");
        let key = format!("{name}:{}", p["revision"].as_str().unwrap());
        let user = Store::get(&format!("{key}:username")).unwrap();
        let secret = Store::get(&format!("{key}:secret")).unwrap();
        let st: Shared = Arc::new(Mutex::new(State::default()));
        st.lock().unwrap().session = Some(Arc::new(Session::password(&user, &secret, p["environment"] == "test")));
        let ses = session(&st).unwrap();

        for (q, scope) in [("cfiuk4i", "ALL"), ("21006601", "ALL"), ("Obvodní soud Praha 5", "OVM"), ("Říha", "PFO")] {
            match ops::search_boxes(&ses, q, scope, 0) {
                Ok((r, total, last)) => {
                    println!("hledání „{q}“ ({scope}, {}): {} výsledků z {total}, poslední stránka {last}", ops::search_type(q), r.len());
                    for f in r.iter().take(3) {
                        println!("  {} {} [{}]", f.id, f.name, ops::type_label(&f.db_type));
                    }
                }
                Err(e) => println!("hledání „{q}“ selhalo: {e:?}"),
            }
        }

        let sent = ops::list(&ses, false, 1).unwrap();
        let m = sent.first().expect("žádná odeslaná zpráva");
        let dir = std::env::temp_dir().join("isds-schranka-zfo-test");
        std::fs::create_dir_all(&dir).unwrap();
        let dz = dir.join(format!("DZ_{}.zfo", m.dm_id));
        let dd = dir.join(format!("DD_{}.zfo", m.dm_id));
        std::fs::write(&dz, ops::signed_zfo(&ses, &m.dm_id, false).unwrap()).unwrap();
        std::fs::write(&dd, ops::signed_delivery_info(&ses, &m.dm_id).unwrap()).unwrap();

        let msg = zfo::parse(&read_limited(&dz).unwrap()).unwrap();
        assert!(!msg.delivery_info);
        println!("zpráva ze souboru {}: {} příloh, náhled u {}", msg.dm_id, msg.files.len(),
            msg.files.iter().filter(|f| preview::render(&f.name, &f.mime, &f.content).is_ok()).count());
        let rcpt = zfo::parse(&read_limited(&dd).unwrap()).unwrap();
        assert!(rcpt.delivery_info && rcpt.dm_id == msg.dm_id);
        st.lock().unwrap().offline = Some((msg.clone(), None));
        let a = offline_delivery_pdf(&st).unwrap().unwrap();
        println!("doručenka z obálky zprávy: PDF {} B, {} stran", a.len(), preview::pdf_pages(&a, "").unwrap().pages.len());
        st.lock().unwrap().offline = Some((msg, Some(rcpt.clone())));
        let b = offline_delivery_pdf(&st).unwrap().unwrap();
        println!("doručenka s načteným DD ZFO: PDF {} B, {} stran, {} událostí", b.len(), preview::pdf_pages(&b, "").unwrap().pages.len(), rcpt.events.len());
        let c = receipt::render(&rcpt, true).unwrap();
        println!("samotná doručenka ZFO otevřená jako soubor: PDF {} B", c.len());
        std::fs::remove_dir_all(&dir).unwrap();
        println!("hotovo, dočasné soubory smazány");
    }
}
