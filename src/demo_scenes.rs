//! Scénáře předváděcích videí (funkce `demo`). Vše jsou ukázková data; nic se neposílá ani nestahuje.

use std::path::Path;
use std::rc::Rc;

use base64::Engine;
use slint::platform::software_renderer::MinimalSoftwareWindow;
use slint::{ModelRc, SharedString, VecModel};

use super::*;
use crate::demo::Rec;

const ME: &str = "Ukázková advokátní kancelář s.r.o.";
const ME_BOX: &str = "uk4ak01";

struct Msg {
    id: &'static str,
    when: &'static str,
    who: &'static str,
    who_box: &'static str,
    subject: &'static str,
    status: i32,
}

const INBOX: &[Msg] = &[
    Msg { id: "1834500217", when: "2027-01-04T09:41:00", who: "Obvodní soud pro Prahu 5", who_box: "os5ukz1", subject: "Usnesení – 12 C 345/2026", status: 6 },
    Msg { id: "1834500198", when: "2027-01-03T14:05:00", who: "Finanční úřad pro hlavní město Prahu", who_box: "fupukz2", subject: "Výzva k podání vysvětlení", status: 7 },
    Msg { id: "1834500150", when: "2026-12-30T10:22:00", who: "Katastrální úřad pro hlavní město Prahu", who_box: "kupukz3", subject: "Vyrozumění o provedeném vkladu V-1234/2026", status: 7 },
    Msg { id: "1834500101", when: "2026-12-22T08:12:00", who: "Česká správa sociálního zabezpečení", who_box: "cssukz4", subject: "Potvrzení o přijetí podání", status: 7 },
    Msg { id: "1834500087", when: "2026-12-18T16:47:00", who: "Exekutorský úřad Praha 9", who_box: "euukz55", subject: "Vyrozumění o zahájení exekuce 120 EX 77/2026", status: 7 },
    Msg { id: "1834500052", when: "2026-12-15T11:30:00", who: "Městský soud v Praze", who_box: "mspukz6", subject: "Předvolání k jednání – 21 Co 88/2026", status: 7 },
];

const SENT: &[Msg] = &[
    Msg { id: "1834500230", when: "2027-01-04T11:15:00", who: "Obvodní soud pro Prahu 5", who_box: "os5ukz1", subject: "Vyjádření k usnesení – 12 C 345/2026", status: 5 },
    Msg { id: "1834500177", when: "2027-01-02T13:40:00", who: "Stavební firma Ukázka a.s.", who_box: "sfukz77", subject: "Výzva k plnění před podáním žaloby", status: 6 },
    Msg { id: "1834500120", when: "2026-12-28T09:05:00", who: "Krajský soud v Praze", who_box: "kspukz8", subject: "Odvolání proti rozsudku – 5 C 12/2026", status: 7 },
];

fn env(m: &Msg) -> Envelope {
    Envelope {
        dm_id: m.id.into(),
        subject: m.subject.into(),
        sender: m.who.into(),
        sender_box: m.who_box.into(),
        recipient: m.who.into(),
        recipient_box: m.who_box.into(),
        status: m.status,
        delivery_time: m.when.into(),
        ..Default::default()
    }
}

fn usneseni_pdf() -> Vec<u8> {
    receipt::sample_document(
        "OBVODNÍ SOUD PRO PRAHU 5\nnáměstí 14. října 2188/9, 150 00 Praha 5\nSp. zn.: 12 C 345/2026",
        "USNESENÍ",
        &[
            "Obvodní soud pro Prahu 5 rozhodl samosoudkyní Mgr. Janou Ukázkovou ve věci žalobce: Stavební firma Ukázka a.s., IČO 000 00 000, se sídlem Ukázková 1, 150 00 Praha 5, zastoupeného Ukázkovou advokátní kanceláří s.r.o., proti žalovanému: Jan Vzorový, nar. 1. 1. 1980, bytem Vzorová 2, 150 00 Praha 5, o zaplacení 125 000 Kč s příslušenstvím,",
            "takto:",
            "I. Žalobci se ukládá, aby ve lhůtě 15 dnů od doručení tohoto usnesení doplnil žalobu o označení důkazů k prokázání tvrzení uvedených v bodě 4 žaloby.",
            "II. Žalobce se poučuje, že nebude-li žaloba ve stanovené lhůtě řádně doplněna a nebude-li možné v řízení pro tento nedostatek pokračovat, soud žalobu odmítne.",
            "Odůvodnění:",
            "Žalobce se podanou žalobou domáhá zaplacení částky 125 000 Kč s příslušenstvím z titulu nezaplacené ceny díla. Soud při přezkoumání žaloby zjistil, že žaloba neobsahuje označení důkazů, jimiž žalobce hodlá prokázat svá tvrzení o převzetí díla žalovaným. Proto soud žalobce vyzval k odstranění vad žaloby, jak je uvedeno ve výroku tohoto usnesení.",
            "Tento text je ukázkový. Nejde o skutečné rozhodnutí ani o skutečné účastníky řízení.",
            "Poučení: Proti tomuto usnesení není odvolání přípustné.",
            "V Praze dne 4. ledna 2027",
            "Mgr. Jana Ukázková, samosoudkyně",
        ],
    )
    .expect("ukázkové PDF")
}

fn foto_jpg() -> Vec<u8> {
    let (w, h) = (1200u32, 800u32);
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
        let ground = fy > 0.68 + 0.04 * (fx * 6.0).sin();
        let wall = (0.3..0.7).contains(&fx) && (0.38..0.78).contains(&fy);
        let roof = fy < 0.38 && fy > 0.18 && (fx - 0.5).abs() < (fy - 0.18) * 1.1;
        let window = wall && ((0.36..0.44).contains(&fx) || (0.56..0.64).contains(&fx)) && (0.46..0.58).contains(&fy);
        let door = wall && (0.46..0.54).contains(&fx) && fy > 0.6;
        let sun = ((fx - 0.82).powi(2) + (fy - 0.16).powi(2) * 2.25).sqrt() < 0.06;
        let c = if window { [170, 205, 235] } else if door { [110, 70, 40] } else if wall { [236, 224, 200] } else if roof { [168, 58, 44] } else if sun { [250, 214, 90] } else if ground { [92 + (fy * 40.0) as u8, 150, 70] } else { [120 + (fy * 90.0) as u8, 175 + (fy * 50.0) as u8, 230] };
        image::Rgb(c)
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

fn smlouva_docx() -> Vec<u8> {
    use std::io::Write as _;
    let paras = [
        ("SMLOUVA O DÍLO", true),
        ("uzavřená podle § 2586 a násl. zákona č. 89/2012 Sb., občanský zákoník", false),
        ("1. Smluvní strany", true),
        ("Objednatel: Jan Vzorový, bytem Vzorová 2, 150 00 Praha 5", false),
        ("Zhotovitel: Stavební firma Ukázka a.s., se sídlem Ukázková 1, 150 00 Praha 5", false),
        ("2. Předmět smlouvy", true),
        ("Zhotovitel se zavazuje provést rekonstrukci koupelny v bytě objednatele a objednatel se zavazuje dílo převzít a zaplatit cenu 125 000 Kč včetně DPH.", false),
        ("3. Doba plnění", true),
        ("Dílo bude dokončeno nejpozději do 30. 9. 2026.", false),
        ("Tento text je ukázkový a neobsahuje skutečné údaje.", false),
    ];
    let body: String = paras
        .iter()
        .map(|(t, b)| format!("<w:p><w:r>{}<w:t xml:space=\"preserve\">{t}</w:t></w:r></w:p>", if *b { "<w:rPr><w:b/></w:rPr>" } else { "" }))
        .collect();
    let files = [
        ("[Content_Types].xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#.to_string()),
        ("_rels/.rels", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.to_string()),
        ("word/document.xml", format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#)),
    ];
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (n, c) in files {
        z.start_file(n, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(c.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}

fn attachments() -> Vec<Attachment> {
    vec![
        Attachment { name: "usneseni-12C345-2026.pdf".into(), mime: "application/pdf".into(), content: usneseni_pdf() },
        Attachment { name: "smlouva-o-dilo.docx".into(), mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document".into(), content: smlouva_docx() },
        Attachment { name: "fotodokumentace.jpg".into(), mime: "image/jpeg".into(), content: foto_jpg() },
    ]
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Ukázková datová zpráva jako ZFO (nepodepsaná, stejná struktura jako skutečné ZFO).
fn message_zfo(m: &Msg, files: &[Attachment]) -> Vec<u8> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let f: String = files
        .iter()
        .enumerate()
        .map(|(i, a)| format!(r#"<q:dmFile dmMimeType="{}" dmFileMetaType="{}" dmFileDescr="{}"><q:dmEncodedContent>{}</q:dmEncodedContent></q:dmFile>"#, a.mime, if i == 0 { "main" } else { "enclosure" }, esc(&a.name), b64.encode(&a.content)))
        .collect();
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><q:MessageDownloadResponse xmlns:q="http://isds.czechpoint.cz/v20"><q:dmReturnedMessage><q:dmDm><q:dmID>{id}</q:dmID><q:dbIDSender>{sb}</q:dbIDSender><q:dmSender>{s}</q:dmSender><q:dmSenderAddress>Praha</q:dmSenderAddress><q:dbIDRecipient>{ME_BOX}</q:dbIDRecipient><q:dmRecipient>{ME}</q:dmRecipient><q:dmRecipientAddress>Ukázková 10, 110 00 Praha 1</q:dmRecipientAddress><q:dmSenderIdent>12 C 345/2026</q:dmSenderIdent><q:dmAnnotation>{subj}</q:dmAnnotation><q:dmType>V</q:dmType><q:dmFiles>{f}</q:dmFiles></q:dmDm><q:dmHash algorithm="SHA-256">Ukazka0Otisku1Zpravy2Neni3Skutecny4Podpis5=</q:dmHash><q:dmQTimestamp>MII=</q:dmQTimestamp><q:dmDeliveryTime>{t}+01:00</q:dmDeliveryTime><q:dmAcceptanceTime>2027-01-04T10:02:13+01:00</q:dmAcceptanceTime><q:dmMessageStatus>6</q:dmMessageStatus></q:dmReturnedMessage></q:MessageDownloadResponse>"#,
        id = m.id, sb = m.who_box, s = esc(m.who), subj = esc(m.subject), t = m.when
    );
    zfo::fake::fake_zfo(xml.as_bytes())
}

fn delivery_zfo(m: &Msg) -> Vec<u8> {
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><q:GetDeliveryInfoResponse xmlns:q="http://isds.czechpoint.cz/v20"><q:dmDelivery><q:dmDm><q:dmID>{id}</q:dmID><q:dbIDSender>{sb}</q:dbIDSender><q:dmSender>{s}</q:dmSender><q:dbIDRecipient>{ME_BOX}</q:dbIDRecipient><q:dmRecipient>{ME}</q:dmRecipient><q:dmAnnotation>{subj}</q:dmAnnotation><q:dmType>V</q:dmType></q:dmDm><q:dmHash algorithm="SHA-256">Ukazka0Otisku1Zpravy2Neni3Skutecny4Podpis5=</q:dmHash><q:dmQTimestamp>MII=</q:dmQTimestamp><q:dmDeliveryTime>{t}+01:00</q:dmDeliveryTime><q:dmAcceptanceTime>2027-01-04T10:02:13+01:00</q:dmAcceptanceTime><q:dmMessageStatus>6</q:dmMessageStatus><q:dmEvents><q:dmEvent><q:dmEventTime>{t}+01:00</q:dmEventTime><q:dmEventDescr>EV5: Zpráva byla dodána do schránky adresáta.</q:dmEventDescr></q:dmEvent><q:dmEvent><q:dmEventTime>2027-01-04T10:02:13+01:00</q:dmEventTime><q:dmEventDescr>EV4: Zpráva byla doručena přihlášením oprávněné osoby.</q:dmEventDescr></q:dmEvent></q:dmEvents></q:dmDelivery></q:GetDeliveryInfoResponse>"#,
        id = m.id, sb = m.who_box, s = esc(m.who), subj = esc(m.subject), t = m.when
    );
    zfo::fake::fake_zfo(xml.as_bytes())
}

fn setup(a: &SchrankaApp, st: &Shared) {
    a.set_profiles(ModelRc::new(VecModel::from(vec![
        ProfileItem { name: "kancelar".into(), detail: format!("{ME} ({ME_BOX}) · jméno a heslo").into() },
        ProfileItem { name: "osobni".into(), detail: "JUDr. Jan Ukázka (uk4jan2) · Mobilní klíč".into() },
    ])));
    a.set_store_label("Klíčenka macOS".into());
    let mut g = st.lock().unwrap();
    *g = State::default();
}

fn reset(a: &SchrankaApp, st: &Shared) {
    a.set_page(0);
    a.set_tab(0);
    a.set_inbox_confirmed(false);
    a.set_logged_in(false);
    a.set_busy(false);
    a.set_status(SharedString::new());
    a.set_error(SharedString::new());
    a.set_received(ModelRc::default());
    a.set_sent(ModelRc::default());
    a.set_n_query(SharedString::new());
    a.set_n_recipient(SharedString::new());
    a.set_n_recipient_name(SharedString::new());
    a.set_n_subject(SharedString::new());
    a.set_n_to_hands(SharedString::new());
    a.set_n_scope(0);
    a.set_n_files(ModelRc::default());
    a.set_n_results(ModelRc::default());
    a.set_n_search_note(SharedString::new());
    a.set_confirm_check(false);
    a.set_demo_caption(SharedString::new());
    setup(a, st);
}

/// Přihlášení bez sítě: stejné kroky jako `enter_box`, bez relace.
fn login(a: &SchrankaApp) {
    a.set_box_label(format!("{ME} ({ME_BOX})").into());
    a.set_logged_in(true);
    a.set_tab(0);
    a.set_page(2);
}

fn load_lists(a: &SchrankaApp, st: &Shared) {
    let inbox: Vec<Envelope> = INBOX.iter().map(env).collect();
    let sent: Vec<Envelope> = SENT.iter().map(env).collect();
    remember_contacts(st, &inbox, true);
    remember_contacts(st, &sent, false);
    a.set_received(rows(&inbox, true));
    a.set_sent(rows(&sent, false));
    a.set_inbox_confirmed(true);
}

fn open_detail(a: &SchrankaApp, st: &Shared, m: &Msg) {
    let files = attachments();
    a.set_d_subject(m.subject.into());
    a.set_d_meta(format!("Odesílatel: {} ({})\nDodáno: {}   ID zprávy: {}", m.who, m.who_box, when(m.when), m.id).into());
    a.set_d_files(file_rows(&files));
    a.set_d_received(true);
    a.set_d_offline(false);
    a.set_d_back(2);
    let mut g = st.lock().unwrap();
    g.zfo = Some((m.id.into(), message_zfo(m, &files)));
    g.detail = Some((m.id.into(), Direction::Received, files));
    drop(g);
    a.set_page(3);
}

fn busy(r: &mut Rec, text: &str, secs: f32) {
    r.app.set_busy(true);
    r.app.set_status(text.into());
    r.hold(secs);
    r.app.set_busy(false);
    r.app.set_status(SharedString::new());
}

fn receipt_preview(a: &SchrankaApp, st: &Shared, m: &Msg) {
    let mut d = zfo::parse(&delivery_zfo(m)).unwrap();
    let msg = zfo::parse(&message_zfo(m, &attachments())).unwrap();
    d = receipt::merge(d, Some(&msg));
    let pdf = receipt::render(&d, true).unwrap();
    let r = preview::pdf_pages(&pdf, "Čitelný opis doručenky. Právně relevantní je podepsaná doručenka ZFO. ").unwrap();
    show_preview(a, st, &format!("DD_{}.pdf", m.id), pdf, r, 3);
}

pub fn run(app: &SchrankaApp, st: &Shared, win: Rc<MinimalSoftwareWindow>, dir: &Path) {
    // pojistka: v ukázce se nic neodesílá
    app.on_send_confirmed(|| {});
    reset(app, st);
    let mut r = Rec::new(win, app, dir);
    let only = std::env::var("ISDS_DEMO_ONLY").ok();
    let want = |n: &str| only.as_deref().is_none_or(|o| o.split(',').any(|x| x == n));

    if want("01-prihlaseni-a-dorucene") {
        reset(app, st);
        r.start("01-prihlaseni-a-dorucene");
        r.title("Datové schránky", "Samostatná aplikace pro datové schránky: doručené a odeslané zprávy, náhledy příloh, doručenky a odesílání.", 3.0);
        r.caption("Na úvodní stránce jsou uložené schránky. Přihlašovací údaje leží jen v úložišti systému.");
        r.hold(2.5);
        r.shot("01-profily");
        r.touch("Přihlásit", |a| a.set_busy(true));
        r.caption("Přihlášení jménem a heslem, nebo Mobilním klíčem eGovernmentu.");
        busy(&mut r, "Přihlašuji…", 1.2);
        login(app);
        r.caption("Před načtením doručených zpráv aplikace upozorní, že se tím zprávy doručí a začnou běžet lhůty.");
        r.hold(3.5);
        r.shot("02-upozorneni");
        r.touch("Rozumím, načíst doručené", |_| {});
        busy(&mut r, "Načítám doručené zprávy…", 1.0);
        load_lists(app, st);
        r.caption("Doručené zprávy: čas dodání, věc, odesílatel a stav doručení.");
        r.move_to(430.0, 190.0, 1.0);
        r.hold(1.5);
        r.move_to(430.0, 280.0, 1.2);
        r.hold(1.5);
        r.shot("03-dorucene");
        r.caption("Odeslané zprávy jsou na vedlejší kartě.");
        r.click("Odeslané");
        r.hold(2.5);
        r.shot("04-odeslane");
        r.click("Doručené");
        r.caption("Kliknutím na zprávu se otevře její detail.");
        r.move_to(400.0, 140.0, 0.9);
        r.hold(0.3);
        let m = &INBOX[0];
        r.touch(m.subject, |_| {});
        busy(&mut r, "Stahuji zprávu…", 1.0);
        open_detail(app, st, m);
        r.caption("Detail zprávy s přílohami. Ikona ukazuje typ souboru.");
        r.hold(3.5);
        r.shot("05-detail");
        r.finish();
    }

    if want("02-nahled-priloh") {
        reset(app, st);
        login(app);
        load_lists(app, st);
        open_detail(app, st, &INBOX[0]);
        r.start("02-nahled-priloh");
        r.title("Náhled příloh", "PDF, Word, obrázky a vnořené zprávy ZFO přímo v aplikaci, bez dalších programů.", 2.5);
        r.caption("Kliknutím na název souboru se otevře náhled.");
        r.hold(1.5);
        r.click("usneseni-12C345-2026.pdf");
        r.wait_busy(0.8);
        r.caption("PDF se vykreslí přímo v aplikaci, stránku po stránce.");
        r.hold(2.0);
        r.shot("06-nahled-pdf");
        r.move_to(430.0, 380.0, 0.6);
        r.scroll(-900.0, 2.5);
        r.hold(1.0);
        r.caption("Tlačítkem Uložit… soubor uložíte, tlačítkem Zpět se vrátíte ke zprávě.");
        r.move_to(r.at("Uložit…").0, r.at("Uložit…").1, 0.8);
        r.hold(1.2);
        r.click("Zpět");
        r.click("smlouva-o-dilo.docx");
        r.wait_busy(1.2);
        r.caption("Dokument Word: s LibreOffice jako stránky, jinak jako čitelný text.");
        r.hold(3.0);
        r.shot("07-nahled-docx");
        r.click("Zpět");
        r.click("fotodokumentace.jpg");
        r.wait_busy(0.8);
        r.caption("Obrázky JPEG, PNG, GIF a TIFF.");
        r.hold(3.0);
        r.shot("08-nahled-jpg");
        r.click("Zpět");
        r.hold(1.0);
        r.finish();
    }

    if want("03-dorucenka") {
        reset(app, st);
        login(app);
        load_lists(app, st);
        open_detail(app, st, &INBOX[0]);
        r.start("03-dorucenka");
        r.title("Doručenka", "Doručenku uložíte jako podepsané ZFO i jako čitelné PDF.", 2.5);
        r.caption("Řádek Doručenka: náhled, uložení podepsané doručenky ZFO a uložení PDF.");
        r.hold(2.0);
        r.touch("Náhled", |_| {});
        busy(&mut r, "Stahuji doručenku…", 1.0);
        receipt_preview(app, st, &INBOX[0]);
        r.caption("Čitelný opis doručenky: odesílatel, adresát, věc, časy dodání a doručení a průběh doručení.");
        r.hold(3.0);
        r.shot("09-dorucenka-pdf");
        r.move_to(430.0, 380.0, 0.6);
        r.scroll(-330.0, 2.5);
        r.hold(1.5);
        r.caption("Právně relevantní je podepsaná doručenka ZFO; PDF slouží ke čtení a do spisu.");
        r.hold(2.5);
        r.click("Zpět");
        r.hold(1.0);
        r.finish();
    }

    if want("04-nova-zprava") {
        reset(app, st);
        login(app);
        load_lists(app, st);
        r.start("04-nova-zprava");
        r.title("Nová zpráva a hledání adresátů", "Adresáta najdete podle názvu, IČO nebo ID schránky v celém seznamu datových schránek.", 2.5);
        r.caption("Na kartě Nová zpráva začněte psát název adresáta.");
        r.click("Nová zpráva");
        r.hold(1.0);
        let q = r.find("Název soudu, úřadu, firmy, IČO nebo ID schránky…", 0).unwrap_or((330.0, 110.0));
        r.click_at(q);
        r.keys("obvodní", 7.0);
        r.caption("Hned se nabízejí schránky, se kterými jste si psali. Na diakritice nezáleží.");
        r.hold(3.0);
        r.shot("10-navrhy");
        r.caption("Pro ostatní adresáty hledejte v ISDS, případně jen mezi úřady, firmami nebo osobami.");
        r.backspace(7, 14.0);
        r.keys("krajský soud", 8.0);
        r.hold(0.6);
        let (hx, hy) = r.at("Hledat v ISDS");
        r.touch_at((hx - 170.0, hy), |a| a.set_n_scope(3));
        r.hold(1.2);
        r.touch("Hledat v ISDS", |_| {});
        busy(&mut r, "Hledám v seznamu datových schránek…", 1.3);
        let found = |id: &str, name: &str, addr: &str| ops::Found {
            id: id.into(), name: name.into(), ico: String::new(), address: addr.into(), db_type: "OVM".into(), ovm: true, send_options: "ALL".into(),
        };
        let list = vec![
            found("kspukz8", "Krajský soud v Praze", "náměstí Kinských 234/5, 150 00 Praha 5"),
            found("ksbukz9", "Krajský soud v Brně", "Rooseveltova 648/16, 601 95 Brno"),
            found("kspukza", "Krajský soud v Plzni", "Veleslavínova 21/40, 306 17 Plzeň"),
            found("ksoukzb", "Krajský soud v Ostravě", "Havlíčkovo nábřeží 1835/34, 728 81 Ostrava"),
            found("kscukzc", "Krajský soud v Českých Budějovicích", "Zátkovo nábřeží 10/2, 370 84 České Budějovice"),
        ];
        show_results(app, st, list, "ISDS", "Nalezeno 8, zobrazeno prvních 5. Upřesněte hledání.".into());
        r.caption("Výsledky hledání s adresou a typem schránky. Schránku, která nepřijímá zprávy, nelze vybrat.");
        r.hold(3.0);
        r.shot("11-vysledky");
        r.click("Krajský soud v Praze");
        r.caption("Vybraný adresát je zobrazen zeleně i s ID schránky.");
        r.hold(2.5);
        let subj = r.find("Věc", 0).map(|(x, y)| (x + 300.0, y)).unwrap_or((400.0, 300.0));
        r.click_at(subj);
        r.keys("Odvolání proti rozsudku – 5 C 12/2026", 14.0);
        r.hold(0.5);
        r.caption("Soubory přidáte tlačítkem Přidat soubory…; první dokument je hlavní.");
        r.touch("Přidat soubory…", |_| {});
        let files = attachments();
        st.lock().unwrap().outgoing = vec![files[0].clone(), files[2].clone()];
        app.set_n_files(file_rows(&st.lock().unwrap().outgoing));
        r.hold(2.5);
        r.shot("12-nova-zprava");
        r.caption("Před odesláním aplikace vše shrne a vyžádá si výslovné potvrzení.");
        r.click("Zkontrolovat a odeslat…");
        r.hold(2.5);
        r.click("Zkontroloval(a) jsem adresáta, věc i přílohy.");
        r.caption("Odeslání je nevratné. V této ukázce se nic neodesílá.");
        r.move_to(r.at("Odeslat").0, r.at("Odeslat").1, 1.0);
        r.hold(3.0);
        r.shot("13-potvrzeni");
        r.click("Zpět k úpravám");
        r.hold(1.0);
        r.finish();
    }

    if want("05-preposlani") {
        reset(app, st);
        login(app);
        load_lists(app, st);
        open_detail(app, st, &INBOX[0]);
        r.start("05-preposlani");
        r.title("Přeposlání zprávy", "Dokumenty zprávy i původní podepsaná zpráva ZFO se přiloží automaticky.", 2.5);
        r.caption("V detailu zprávy zvolte Přeposlat…");
        r.hold(1.5);
        r.click("Přeposlat…");
        r.hold(0.5);
        r.caption("Věc dostane předponu Fwd:, přílohy i původní ZFO jsou připravené. Zbývá vybrat adresáta.");
        r.hold(3.5);
        r.shot("14-preposlani");
        let q = r.find("Název soudu, úřadu, firmy, IČO nebo ID schránky…", 0).unwrap_or((330.0, 110.0));
        r.click_at(q);
        r.keys("stavební", 7.0);
        r.hold(1.0);
        r.click("Stavební firma Ukázka a.s.");
        r.caption("Adresát vybrán. Dál stejně jako u nové zprávy: kontrola a potvrzení.");
        r.hold(3.0);
        r.finish();
    }

    if want("06-otevreni-zfo") {
        reset(app, st);
        r.start("06-otevreni-zfo");
        r.title("Otevření souboru ZFO", "Uloženou datovou zprávu nebo doručenku otevřete i bez přihlášení.", 2.5);
        r.caption("Na úvodní stránce zvolte Otevřít soubor ZFO… a vyberte soubor .zfo.");
        r.hold(1.5);
        let m = &INBOX[0];
        let data = message_zfo(m, &attachments());
        r.touch("Otevřít soubor ZFO…", |_| {});
        r.hold(0.6);
        open_zfo_bytes(app, st, &format!("DZ_{}.zfo", m.id), data, 0).unwrap();
        r.caption("Zpráva ze souboru: odesílatel, adresát, čas dodání a přílohy.");
        r.hold(3.5);
        r.shot("15-zfo-detail");
        r.caption("Přílohy si prohlédnete a uložíte stejně jako u zprávy ze schránky.");
        r.click("usneseni-12C345-2026.pdf");
        r.wait_busy(0.8);
        r.hold(2.5);
        r.click("Zpět");
        r.caption("Doručenka: bez dalšího souboru z obálky zprávy…");
        r.click("Náhled");
        r.hold(3.0);
        r.shot("16-zfo-dorucenka-obalka");
        r.click("Zpět");
        r.caption("…nebo úplná, po načtení doručenky ZFO. Aplikace ověří, že patří ke stejné zprávě.");
        r.touch("Načíst doručenku ZFO…", |_| {});
        if let Some(o) = st.lock().unwrap().offline.as_mut() {
            o.1 = Some(zfo::parse(&delivery_zfo(m)).unwrap());
        }
        app.set_status("Doručenka načtena. Zobrazíte ji tlačítkem Náhled.".into());
        r.hold(2.5);
        r.click("Náhled");
        r.hold(2.0);
        r.move_to(430.0, 380.0, 0.6);
        r.scroll(-330.0, 2.0);
        r.hold(2.0);
        r.shot("17-zfo-dorucenka-uplna");
        r.caption("Podpis ZFO aplikace neověřuje, jen zobrazí obsah.");
        r.hold(2.5);
        r.finish();
    }
}
