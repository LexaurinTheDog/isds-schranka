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

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel, Weak};
use zeroize::Zeroizing;

use ops::{Attachment, Envelope};
use profile::{delete_profile, free_name, read_profiles, save_profile, state_dir, valid_profile};
use store::Store;
use verify::{Session, VerifyError};

slint::include_modules!();

const NAMESPACE: &str = "isds-schranka";

#[derive(Default)]
struct State {
    session: Option<Arc<Session>>,
    cancel: Arc<AtomicBool>,
    detail: Option<(String, bool, Vec<Attachment>)>,
    /// podepsaná zpráva otevřeného detailu (ID, ZFO), stahuje se jen jednou
    zfo: Option<(String, Vec<u8>)>,
    /// zobrazený soubor (název, obsah) pro „Uložit…“ v náhledu
    preview: Option<(String, Vec<u8>)>,
    outgoing: Vec<Attachment>,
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
    if let Some(a) = weak.upgrade() {
        a.set_busy(true);
        a.set_error(SharedString::new());
        a.set_status(status.into());
    }
    let weak = weak.clone();
    std::thread::spawn(move || {
        let r = job();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(a) = weak.upgrade() {
                a.set_busy(false);
                a.set_status(SharedString::new());
                match r {
                    Ok(v) => done(&a, v),
                    Err(e) => a.set_error(e.into()),
                }
            }
        });
    });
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
                previewable: preview::kind(&f.name, &f.mime) != preview::Kind::None,
            }
        })
        .collect();
    ModelRc::new(VecModel::from(v))
}

/// Podepsaná zpráva otevřeného detailu; stáhne se nejvýš jednou.
fn signed(st: &Shared, id: &str, received: bool) -> Result<Vec<u8>, String> {
    if let Some((cid, d)) = st.lock().unwrap().zfo.as_ref() {
        if cid == id {
            return Ok(d.clone());
        }
    }
    let d = ops::signed_zfo(&*session(st)?, id, received).map_err(err_text)?;
    st.lock().unwrap().zfo = Some((id.to_string(), d.clone()));
    Ok(d)
}

/// Čitelný opis doručenky v PDF z podepsané doručenky ZFO, doplněný o seznam písemností zprávy.
fn delivery_pdf(st: &Shared, id: &str, received: bool, files: &[Attachment]) -> Result<Vec<u8>, String> {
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

fn session(st: &Shared) -> Result<Arc<Session>, String> {
    st.lock().unwrap().session.clone().ok_or_else(|| "Nejste přihlášeni.".to_string())
}

fn enter_box(a: &SchrankaApp, st: &Shared, s: Session, label: String) {
    st.lock().unwrap().session = Some(Arc::new(s));
    a.set_box_label(label.into());
    a.set_tab(0);
    a.set_inbox_confirmed(false);
    a.set_received(ModelRc::default());
    a.set_sent(ModelRc::default());
    a.set_secret(SharedString::new());
    a.set_page(2);
}

fn save_dialog(name: &str) -> Option<std::path::PathBuf> {
    rfd::FileDialog::new().set_file_name(ops::safe_filename(name, "zprava")).save_file()
}

fn write_file(path: &std::path::Path, data: &[u8]) -> Result<(), String> {
    std::fs::write(path, data).map_err(|e| format!("Soubor {} nelze uložit: {e}", path.display()))
}

fn main() -> ExitCode {
    store::set_namespace(NAMESPACE);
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
            Err(e) => a.set_error(format!("Smazání selhalo: {e}").into()),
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
                    .map_err(|e| format!("Přihlášení je v pořádku, ale uložení selhalo: {e}"))?;
                Ok((session, format!("{} ({})", acc.box_name, acc.box_id)))
            },
            {
                let s = s.clone();
                move |a, (session, label)| {
                    refresh_profiles(a);
                    enter_box(a, &s, session, label);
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
        let Some(rev) = prof["revision"].as_str().map(String::from) else { return };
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
                session.account().map_err(err_text)?;
                Ok(session)
            },
            {
                let s = s.clone();
                move |a, session| enter_box(a, &s, session, label)
            },
        );
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_logout(move || {
        let mut g = s.lock().unwrap();
        g.session = None; // Drop odhlásí relaci Mobilního klíče
        g.detail = None;
        g.zfo = None;
        g.preview = None;
        g.outgoing.clear();
        drop(g);
        if let Some(a) = w.upgrade() {
            a.set_received(ModelRc::default());
            a.set_sent(ModelRc::default());
            a.set_n_files(ModelRc::default());
            a.set_n_recipient(SharedString::new());
            a.set_n_recipient_name(SharedString::new());
            a.set_n_subject(SharedString::new());
            a.set_n_to_hands(SharedString::new());
            a.set_status(SharedString::new());
            a.set_error(SharedString::new());
            a.set_page(0);
        }
    });

    for received in [true, false] {
        let w = weak.clone();
        let s = st.clone();
        let f = move || {
            let s = s.clone();
            work(
                &w,
                "Načítám seznam zpráv…",
                move || ops::list(&*session(&s)?, received, 1000).map_err(err_text),
                move |a, list| {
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
                    let mut g = s.lock().unwrap();
                    g.zfo = signed.map(|d| (id.clone(), d));
                    g.detail = Some((id, received, files));
                    drop(g);
                    a.set_page(3);
                }
            },
        );
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_save_files(move || {
        let Some(a) = w.upgrade() else { return };
        let g = s.lock().unwrap();
        let Some((id, _, files)) = g.detail.as_ref() else { return };
        let Some(dir) = rfd::FileDialog::new().set_title("Složka pro přílohy").pick_folder() else { return };
        let mut n = 0;
        for (i, f) in files.iter().enumerate() {
            let name = ops::safe_filename(&f.name, &format!("{id}_priloha_{}", i + 1));
            match write_file(&ops::unique_path(&dir, &name), &f.content) {
                Ok(()) => n += 1,
                Err(e) => {
                    a.set_error(e.into());
                    return;
                }
            }
        }
        a.set_status(format!("Uloženo {n} příloh do {}.", dir.display()).into());
    });

    for delivery in [false, true] {
        let w = weak.clone();
        let s = st.clone();
        let f = move || {
            let Some((id, received, _)) = s.lock().unwrap().detail.as_ref().map(|d| (d.0.clone(), d.1, ())) else { return };
            let name = if delivery { format!("DD_{id}.zfo") } else { format!("{}_{id}.zfo", if received { "DZ" } else { "ODZ" }) };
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
    app.on_preview_file(move |i| {
        let Some(f) = s.lock().unwrap().detail.as_ref().and_then(|d| d.2.get(i as usize).cloned()) else { return };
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
                let note = match zfo {
                    Some((id, data)) => {
                        let prefix = if received { "DZ" } else { "ODZ" };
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
                a.set_n_recipient(SharedString::new());
                a.set_n_recipient_name(SharedString::new());
                a.set_n_to_hands(SharedString::new());
                a.set_n_personal(false);
                a.set_tab(2);
                a.set_page(2);
                a.set_status(note.into());
            },
        );
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_lookup_recipient(move || {
        let Some(a) = w.upgrade() else { return };
        let id = a.get_n_recipient().to_string();
        let s = s.clone();
        work(
            &w,
            "Hledám schránku…",
            move || ops::find_box(&*session(&s)?, &id).map_err(err_text),
            |a, r| match r {
                Some((name, ty)) => a.set_n_recipient_name(format!("{name} (typ {ty})").into()),
                None => a.set_error("Schránka s tímto ID nebyla nalezena nebo není dostupná.".into()),
            },
        );
    });

    let w = weak.clone();
    let s = st.clone();
    app.on_add_files(move || {
        let Some(a) = w.upgrade() else { return };
        let Some(paths) = rfd::FileDialog::new().set_title("Dokumenty k odeslání").pick_files() else { return };
        let mut g = s.lock().unwrap();
        for p in paths {
            match std::fs::read(&p) {
                Ok(content) => {
                    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    g.outgoing.push(Attachment { mime: ops::mime_for(&name).into(), name, content });
                }
                Err(e) => a.set_error(format!("Soubor {} nelze přečíst: {e}", p.display()).into()),
            }
        }
        a.set_n_files(file_rows(&g.outgoing));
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
                move |a, id| {
                    s.lock().unwrap().outgoing.clear();
                    a.set_n_files(ModelRc::default());
                    a.set_n_recipient(SharedString::new());
                    a.set_n_recipient_name(SharedString::new());
                    a.set_n_subject(SharedString::new());
                    a.set_n_to_hands(SharedString::new());
                    a.set_n_personal(false);
                    a.set_confirm_check(false);
                    a.set_sent(ModelRc::default());
                    a.set_tab(1);
                    a.set_page(2);
                    a.set_status(format!("Zpráva odeslána, ID {id}.").into());
                }
            },
        );
    });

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
}
