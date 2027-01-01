//! Operace samostatné aplikace isds-schranka nad přihlášenou relací (bez MCP, bez agenta).
//! Tvar požadavků odpovídá src/isds_core/client.py.

use base64::Engine;
use roxmltree::{Document, Node, ParsingOptions};

use crate::verify::{Session, VerifyError};

#[cfg(test)]
const NS: &str = "http://isds.czechpoint.cz/v20";
/// Zpráva může mít až desítky MB příloh; base64 je o třetinu větší.
const MAX_MESSAGE: u64 = 100 << 20;
const MAX_LIST: u64 = 20 << 20;

#[derive(Clone, Debug, Default)]
pub struct Envelope {
    pub dm_id: String,
    pub subject: String,
    pub sender: String,
    pub sender_box: String,
    pub recipient: String,
    pub recipient_box: String,
    pub status: i32,
    pub delivery_time: String,
    #[allow(dead_code)]
    pub acceptance_time: String,
    pub to_hands: String,
    pub personal_delivery: bool,
}

#[derive(Clone, Debug)]
pub struct Attachment {
    pub name: String,
    pub mime: String,
    pub content: Vec<u8>,
}

pub fn status_text(code: i32) -> &'static str {
    match code {
        1 => "Podána",
        2 => "Označena časovým razítkem",
        3 => "Nedoručena (virus)",
        4 => "Dodána",
        5 => "Doručena fikcí",
        6 => "Doručena přihlášením",
        7 => "Přečtena",
        8 => "Nedoručitelná",
        9 => "Smazána",
        10 => "V datovém trezoru",
        _ => "?",
    }
}

fn esc(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(*c as u32, 0..=8 | 11 | 12 | 14..=31))
        .map(|c| match c {
            '&' => "&amp;".into(),
            '<' => "&lt;".into(),
            '>' => "&gt;".into(),
            '"' => "&quot;".into(),
            '\'' => "&apos;".into(),
            c => c.to_string(),
        })
        .collect()
}

fn el(tag: &str, v: &str) -> String {
    if v.is_empty() {
        String::new()
    } else {
        format!("<v20:{tag}>{}</v20:{tag}>", esc(v))
    }
}

fn parse(xml: &str) -> Result<Document<'_>, VerifyError> {
    Document::parse_with_options(xml, ParsingOptions { allow_dtd: false, nodes_limit: 5_000_000 })
        .map_err(|e| VerifyError::Unavailable(format!("Odpověď ISDS nelze přečíst ({e}).")))
}

fn child<'a>(n: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    n.children().find(|c| c.is_element() && c.tag_name().name() == name)
}

fn text(n: Node, name: &str) -> String {
    let own = n.children().find(|c| c.is_element() && c.tag_name().name() == name).and_then(|c| c.text());
    own.or_else(|| n.attribute(name)).map(|t| t.trim().to_string()).unwrap_or_default()
}

fn envelope(rec: Node) -> Envelope {
    let src = child(rec, "dmDm").unwrap_or(rec);
    Envelope {
        dm_id: text(src, "dmID"),
        subject: text(src, "dmAnnotation"),
        sender: text(src, "dmSender"),
        sender_box: text(src, "dbIDSender"),
        recipient: text(src, "dmRecipient"),
        recipient_box: text(src, "dbIDRecipient"),
        status: text(rec, "dmMessageStatus").parse().unwrap_or(0),
        delivery_time: text(rec, "dmDeliveryTime"),
        acceptance_time: text(rec, "dmAcceptanceTime"),
        to_hands: text(src, "dmToHands"),
        personal_delivery: matches!(text(src, "dmPersonalDelivery").as_str(), "true" | "1"),
    }
}

fn valid_dm_id(id: &str) -> Result<&str, VerifyError> {
    if !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit()) {
        Ok(id)
    } else {
        Err(VerifyError::Unavailable("Neplatné ID datové zprávy.".into()))
    }
}

pub fn valid_box_id(id: &str) -> Option<String> {
    let id = id.trim().to_lowercase();
    (id.len() == 7 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())).then_some(id)
}

/// Seznam doručených nebo odeslaných zpráv. POZOR: u doručených zpráv stažení seznamu doručí dodané zprávy
/// (aplikace třetích stran, Provozní řád ISDS kap. II.4; § 17 odst. 3 zák. č. 300/2008 Sb.).
pub fn list(s: &Session, received: bool, limit: u32) -> Result<Vec<Envelope>, VerifyError> {
    let op = if received { "GetListOfReceivedMessages" } else { "GetListOfSentMessages" };
    let body = format!("{}{}{}", el("dmStatusFilter", "-1"), el("dmOffset", "1"), el("dmLimit", &limit.clamp(1, 1000).to_string()));
    let (xml, _) = s.call("/DS/dx", op, &body, MAX_LIST, &["0000"])?;
    let doc = parse(&xml)?;
    let mut v: Vec<Envelope> =
        doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "dmRecord").map(envelope).collect();
    v.sort_by(|a, b| b.delivery_time.cmp(&a.delivery_time).then(b.dm_id.cmp(&a.dm_id)));
    Ok(v)
}

fn b64(t: &str) -> Result<Vec<u8>, VerifyError> {
    let clean: String = t.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(clean)
        .map_err(|_| VerifyError::Unavailable("Příloha má neplatné kódování.".into()))
}

/// Stažení doručené zprávy s přílohami (MessageDownload).
pub fn download_received(s: &Session, dm_id: &str) -> Result<(Envelope, Vec<Attachment>), VerifyError> {
    let dm_id = valid_dm_id(dm_id)?;
    let (xml, _) = s.call("/DS/dz", "MessageDownload", &el("dmID", dm_id), MAX_MESSAGE, &["0000"])?;
    let doc = parse(&xml)?;
    let msg = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "dmReturnedMessage")
        .ok_or_else(|| VerifyError::Unavailable("Odpověď neobsahuje zprávu.".into()))?;
    let mut files = Vec::new();
    for f in msg.descendants().filter(|n| n.is_element() && n.tag_name().name() == "dmFile") {
        let name = f.attribute("dmFileDescr").unwrap_or("").to_string();
        let content = match child(f, "dmEncodedContent") {
            Some(e) => b64(e.text().unwrap_or(""))?,
            None => {
                let x = child(f, "dmXMLContent").ok_or_else(|| VerifyError::Unavailable(format!("Příloha {name} nemá obsah.")))?;
                xml[x.range()].as_bytes().to_vec()
            }
        };
        files.push(Attachment { name, mime: f.attribute("dmMimeType").unwrap_or("").into(), content });
    }
    Ok((envelope(msg), files))
}

/// Podepsaná zpráva ve formátu ZFO (právně relevantní archivní podoba).
pub fn signed_zfo(s: &Session, dm_id: &str, received: bool) -> Result<Vec<u8>, VerifyError> {
    let dm_id = valid_dm_id(dm_id)?;
    let op = if received { "SignedMessageDownload" } else { "SignedSentMessageDownload" };
    let (xml, _) = s.call("/DS/dz", op, &el("dmID", dm_id), MAX_MESSAGE, &["0000"])?;
    let doc = parse(&xml)?;
    let sig = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "dmSignature")
        .and_then(|n| n.text())
        .ok_or_else(|| VerifyError::Unavailable("Odpověď neobsahuje podepsanou zprávu.".into()))?;
    b64(sig)
}

/// Podepsaná doručenka (GetSignedDeliveryInfo) u odeslané zprávy.
pub fn signed_delivery_info(s: &Session, dm_id: &str) -> Result<Vec<u8>, VerifyError> {
    let dm_id = valid_dm_id(dm_id)?;
    let (xml, _) = s.call("/DS/dx", "GetSignedDeliveryInfo", &el("dmID", dm_id), MAX_LIST, &["0000"])?;
    let doc = parse(&xml)?;
    let sig = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "dmSignature")
        .and_then(|n| n.text())
        .ok_or_else(|| VerifyError::Unavailable("Odpověď neobsahuje doručenku.".into()))?;
    b64(sig)
}

/// Název a typ schránky podle ID (FindDataBox vyžaduje typ, zkouší se postupně).
#[allow(dead_code)]
pub fn find_box(s: &Session, box_id: &str) -> Result<Option<(String, String)>, VerifyError> {
    let id = valid_box_id(box_id).ok_or_else(|| VerifyError::Unavailable("ID schránky má 7 znaků (a–z, 0–9).".into()))?;
    let mut no_pdz = None;
    for ty in ["OVM", "PO", "PFO", "FO"] {
        let body = format!("<v20:dbOwnerInfo>{}{}</v20:dbOwnerInfo>", el("dbID", &id), el("dbType", ty));
        // 0002 nenalezeno, 0003 příliš mnoho výsledků, 0009 schránka nepřijímá poštovní datové zprávy od odesílatele
        let (xml, code) = s.call("/DS/df", "FindDataBox", &body, MAX_LIST, &["0000", "0002", "0003", "0009"])?;
        if code == "0009" {
            no_pdz = Some(ty);
            continue;
        }
        if code != "0000" {
            continue;
        }
        let doc = parse(&xml)?;
        if let Some(info) = doc.descendants().find(|n| n.is_element() && n.tag_name().name() == "dbOwnerInfo") {
            let firm = text(info, "firmName");
            let person = [text(info, "pnFirstName"), text(info, "pnLastName")]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            let addr = [text(info, "adStreet"), text(info, "adCity")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
            let name = if firm.is_empty() { person } else { firm };
            // Skutečný typ z odpovědi (např. PFO_ADVOK); ISDS u hledání podle ID typ v dotazu nevynucuje.
            let real = Some(text(info, "dbType")).filter(|t| !t.is_empty()).unwrap_or_else(|| ty.to_string());
            return Ok(Some((if addr.is_empty() { name } else { format!("{name}, {addr}") }, real)));
        }
    }
    Ok(no_pdz.map(|ty| {
        ("Schránka existuje, ale ISDS hlásí, že do ní od vás nelze poslat poštovní datovou zprávu (kód 0009). Odeslání sem neprojde.".to_string(), ty.to_string())
    }))
}

/// Nalezená schránka (ISDSSearch3).
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub ico: String,
    pub address: String,
    pub db_type: String,
    #[allow(dead_code)]
    pub ovm: bool,
    pub send_options: String,
}

/// Druh hledání podle zadaného textu (jako lawoss liveSearchQuery): ID schránky, IČO, nebo volný text.
pub fn search_type(text: &str) -> &'static str {
    let t = text.trim();
    if t.len() == 7 && t.chars().all(|c| c.is_ascii_alphanumeric()) && t.chars().any(|c| c.is_ascii_alphabetic()) {
        "DBID"
    } else if (2..=8).contains(&t.len()) && t.chars().all(|c| c.is_ascii_digit()) {
        "ICO"
    } else {
        "GENERAL"
    }
}

pub const SEARCH_PAGE: u32 = 50;

/// Plnotextové hledání v seznamu datových schránek (ISDSSearch3, služba /DS/df). Nic se nedoručuje ani neodesílá.
/// Vrací výsledky, celkový počet a zda jde o poslední stránku.
pub fn search_boxes(s: &Session, text: &str, scope: &str, page: u32) -> Result<(Vec<Found>, u64, bool), VerifyError> {
    let q = text.trim();
    let len = q.chars().count();
    if !(2..=200).contains(&len) {
        return Err(VerifyError::Unavailable("Zadejte 2 až 200 znaků: název, IČO nebo ID schránky.".into()));
    }
    let scope = if ["ALL", "OVM", "PO", "PFO", "FO"].contains(&scope) { scope } else { "ALL" };
    let ty = search_type(q);
    let q = if ty == "DBID" { q.to_lowercase() } else { q.to_string() };
    let body = format!(
        "{}{}{}{}{}{}",
        el("searchText", &q),
        el("searchType", ty),
        el("searchScope", scope),
        el("page", &page.to_string()),
        el("pageSize", &SEARCH_PAGE.to_string()),
        el("highlighting", "false")
    );
    // 0002 nic nenalezeno, 0003 příliš mnoho výsledků (upřesnit dotaz)
    let (xml, code) = s.call("/DS/df", "ISDSSearch3", &body, MAX_LIST, &["0000", "0002", "0003"])?;
    if code != "0000" {
        return Ok((vec![], 0, true));
    }
    let doc = parse(&xml)?;
    let results: Vec<Found> = doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "dbResult")
        .map(|r| {
            let db_type = text_of(r, "dbType");
            Found {
                id: text_of(r, "dbID"),
                name: text_of(r, "dbName"),
                ico: text_of(r, "dbICO"),
                address: text_of(r, "dbAddress"),
                ovm: !text_of(r, "dbIdOVM").is_empty() || db_type.starts_with("OVM") || text_of(r, "dbEffectiveOVM") == "true",
                db_type,
                send_options: text_of(r, "dbSendOptions"),
            }
        })
        .filter(|f| valid_box_id(&f.id).is_some())
        .collect();
    let total = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "totalCount")
        .and_then(|n| n.text())
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(results.len() as u64);
    let last = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "lastPage")
        .and_then(|n| n.text())
        .map(|t| t.trim() != "false")
        .unwrap_or(true)
        // ISDS může hlásit lastPage i u první stránky z mnoha; rozhoduje celkový počet
        && (u64::from(page) + 1) * u64::from(SEARCH_PAGE) >= total;
    Ok((results, total, last))
}

fn text_of(n: Node, name: &str) -> String {
    n.children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
        .and_then(|c| c.text())
        .map(|t| t.trim().to_string())
        .unwrap_or_default()
}

/// Popis typu schránky pro uživatele.
pub fn type_label(t: &str) -> &'static str {
    match t.split('_').next().unwrap_or("") {
        "OVM" => "úřad (OVM)",
        "PO" => "právnická osoba",
        "PFO" => "podnikající fyzická osoba",
        "FO" => "fyzická osoba",
        _ => "",
    }
}

pub struct Outgoing {
    pub recipient: String,
    pub subject: String,
    pub to_hands: String,
    pub personal_delivery: bool,
    pub files: Vec<Attachment>,
}

pub fn create_message_xml(m: &Outgoing) -> Result<String, VerifyError> {
    let rec = valid_box_id(&m.recipient).ok_or_else(|| VerifyError::Unavailable("Neplatné ID schránky adresáta.".into()))?;
    if m.subject.trim().is_empty() || m.subject.chars().count() > 255 {
        return Err(VerifyError::Unavailable("Věc je povinná a nesmí mít víc než 255 znaků.".into()));
    }
    if m.files.is_empty() {
        return Err(VerifyError::Unavailable("Datová zpráva musí obsahovat alespoň jeden dokument.".into()));
    }
    // Pořadí prvků podle XSD dmEnvelope.
    let env = format!(
        "{}{}{}{}",
        el("dbIDRecipient", &rec),
        el("dmToHands", m.to_hands.trim()),
        el("dmAnnotation", m.subject.trim()),
        el("dmPersonalDelivery", if m.personal_delivery { "true" } else { "false" })
    );
    let files: String = m
        .files
        .iter()
        .enumerate()
        .map(|(i, f)| {
            format!(
                "<v20:dmFile dmMimeType=\"{}\" dmFileMetaType=\"{}\" dmFileDescr=\"{}\"><v20:dmEncodedContent>{}</v20:dmEncodedContent></v20:dmFile>",
                esc(if f.mime.is_empty() { "application/octet-stream" } else { &f.mime }),
                if i == 0 { "main" } else { "enclosure" },
                esc(&f.name),
                base64::engine::general_purpose::STANDARD.encode(&f.content)
            )
        })
        .collect();
    Ok(format!("<v20:dmEnvelope>{env}</v20:dmEnvelope><v20:dmFiles>{files}</v20:dmFiles>"))
}

/// Odeslání (CreateMessage). Nevratný právní úkon; volat jen po výslovném potvrzení uživatelem.
pub fn send(s: &Session, m: &Outgoing) -> Result<String, VerifyError> {
    let body = create_message_xml(m)?;
    let (xml, code) = s.call("/DS/dz", "CreateMessage", &body, MAX_LIST, &["0000"])?;
    let doc = parse(&xml)?;
    let ids: Vec<_> = doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "dmID").collect();
    let id = ids.first().and_then(|n| n.text()).map(str::trim).unwrap_or("");
    if code != "0000" || ids.len() != 1 || valid_dm_id(id).is_err() {
        return Err(VerifyError::Unavailable(
            "ISDS nepotvrdil odeslání jednoznačně. Zprávu neposílejte znovu a nejdřív zkontrolujte odeslané zprávy.".into(),
        ));
    }
    Ok(id.to_string())
}

/// MIME typ podle přípony (ISDS povoluje jen vybrané formáty, nepovolené odmítne samo).
pub fn mime_for(name: &str) -> &'static str {
    match name.rsplit('.').next().map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("pdf") => "application/pdf",
        Some("doc") => "application/msword",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xls") => "application/vnd.ms-excel",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("odt") => "application/vnd.oasis.opendocument.text",
        Some("ods") => "application/vnd.oasis.opendocument.spreadsheet",
        Some("txt") => "text/plain",
        Some("rtf") => "application/rtf",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("tif" | "tiff") => "image/tiff",
        Some("xml") => "application/xml",
        Some("zfo") => "application/vnd.software602.filler.form-xml-zip",
        Some("isdoc") => "text/isdoc",
        Some("asice" | "sce") => "application/vnd.etsi.asic-e+zip",
        _ => "application/octet-stream",
    }
}

/// Bezpečný název souboru pro uložení přílohy (bez cest, řídicích znaků a rezervovaných jmen Windows).
pub fn safe_filename(name: &str, fallback: &str) -> String {
    let base = name.replace('\\', "/");
    let base = base.rsplit('/').next().unwrap_or("");
    let s: String = base.chars().take(200).map(|c| if c.is_alphanumeric() || "._- ".contains(c) { c } else { '_' }).collect();
    let s = s.trim_matches(|c| c == ' ' || c == '.').to_string();
    let s: String = s.chars().take(150).collect();
    let stem = s.split('.').next().unwrap_or("").trim().to_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.chars().count() == 4
            && stem.chars().last().is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c)));
    if s.is_empty() {
        fallback.to_string()
    } else if reserved {
        format!("{fallback}_{s}")
    } else {
        s
    }
}

/// Název, který v cílové složce ještě neexistuje (soubor.pdf, soubor (2).pdf, …).
pub fn unique_path(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (2..).map(|i| dir.join(format!("{stem} ({i}){ext}"))).find(|p| !p.exists()).expect("name")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filenames() {
        assert_eq!(safe_filename("../../etc/passwd", "f"), "passwd");
        assert_eq!(safe_filename("C:\\x\\Žaloba č. 1.pdf", "f"), "Žaloba č. 1.pdf");
        assert_eq!(safe_filename("CON.txt", "f"), "f_CON.txt");
        assert_eq!(safe_filename("COM¹.pdf", "f"), "f_COM¹.pdf");
        assert_eq!(safe_filename("...", "f"), "f");
    }

    #[test]
    fn create_message_escapes_and_orders() {
        let m = Outgoing {
            recipient: "ABC1234".into(),
            subject: "Věc <a> & \"b\"".into(),
            to_hands: String::new(),
            personal_delivery: false,
            files: vec![
                Attachment { name: "podání.pdf".into(), mime: "application/pdf".into(), content: b"%PDF".to_vec() },
                Attachment { name: "plna\"moc.pdf".into(), mime: String::new(), content: vec![1] },
            ],
        };
        let x = create_message_xml(&m).unwrap();
        assert!(x.starts_with("<v20:dmEnvelope><v20:dbIDRecipient>abc1234</v20:dbIDRecipient><v20:dmAnnotation>Věc &lt;a&gt; &amp; &quot;b&quot;</v20:dmAnnotation>"));
        assert!(x.contains("dmFileMetaType=\"main\" dmFileDescr=\"podání.pdf\""));
        assert!(x.contains("dmMimeType=\"application/octet-stream\" dmFileMetaType=\"enclosure\" dmFileDescr=\"plna&quot;moc.pdf\""));
        assert!(create_message_xml(&Outgoing { files: vec![], ..m }).is_err());
    }

    #[test]
    fn search_types() {
        assert_eq!(search_type("cfiuk4i"), "DBID");
        assert_eq!(search_type("21006601"), "ICO");
        assert_eq!(search_type("1234567"), "ICO");
        assert_eq!(search_type("Obvodní soud Praha 5"), "GENERAL");
        assert_eq!(type_label("PFO_ADVOK"), "podnikající fyzická osoba");
    }

    #[test]
    fn parses_list() {
        let xml = format!(
            "<s:Envelope xmlns:s=\"x\"><s:Body><q:GetListOfReceivedMessagesResponse xmlns:q=\"{NS}\"><q:dmRecords>\
             <q:dmRecord><q:dmID>1</q:dmID><q:dmAnnotation>A</q:dmAnnotation><q:dmMessageStatus>4</q:dmMessageStatus>\
             <q:dmDeliveryTime>2026-01-01T10:00:00</q:dmDeliveryTime></q:dmRecord>\
             <q:dmRecord><q:dmID>2</q:dmID><q:dmAnnotation>B &amp; C</q:dmAnnotation><q:dmMessageStatus>6</q:dmMessageStatus>\
             <q:dmDeliveryTime>2026-02-01T10:00:00</q:dmDeliveryTime></q:dmRecord></q:dmRecords>\
             <q:dmStatus><q:dmStatusCode>0000</q:dmStatusCode></q:dmStatus></q:GetListOfReceivedMessagesResponse></s:Body></s:Envelope>"
        );
        let doc = parse(&xml).unwrap();
        let v: Vec<Envelope> = doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "dmRecord").map(envelope).collect();
        assert_eq!(v.len(), 2);
        assert_eq!(v[1].subject, "B & C");
        assert_eq!(v[1].status, 6);
        assert!(parse("<!DOCTYPE x [<!ENTITY a \"b\">]><x>&a;</x>").is_err());
    }
}

#[cfg(test)]
mod live {
    use super::*;

    /// czebox s náhodnými údaji: ISDS musí odmítnout přihlášení u seznamu (nic se nedoručí, nic se neodesílá).
    #[test]
    #[ignore]
    fn czebox_rejects_random_credentials() {
        let mut n = [0u8; 8];
        getrandom::getrandom(&mut n).unwrap();
        let user = format!("x{:016x}", u64::from_be_bytes(n));
        let s = Session::password(&user, "Neplatne-heslo-1", true);
        match list(&s, false, 1) {
            Err(VerifyError::Rejected(_)) => {}
            other => panic!("čekáno odmítnutí, přišlo {:?}", other.map(|v| v.len())),
        }
        assert!(matches!(find_box(&s, "abc1234"), Err(VerifyError::Rejected(_))));
    }
}

