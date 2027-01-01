//! Čtení podepsaných souborů ZFO (datová zpráva, doručenka). Podpis se neověřuje; ZFO je CMS SignedData,
//! ze kterého se vyjme zapouzdřené XML. Postup převzat z lawoss (packages/isds/src/zfo.ts, MIT):
//! minimalistický průchod BER místo obecného parseru ASN.1, aby velikost přílohy neurčovala počet uzlů.

use base64::Engine;
use roxmltree::{Document, Node, ParsingOptions};

use crate::ops::Attachment;

const SIGNED_DATA_OID: [u8; 9] = [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x02];
const MAX_DEPTH: usize = 32;
const MIN_AVERAGE_PART_BYTES: usize = 64;

#[derive(Clone, Copy)]
struct Tlv {
    tag: u8,
    constructed: bool,
    start: usize,
    end: Option<usize>,
}

type R<T> = Result<T, String>;

fn bad<T>() -> R<T> {
    Err("Soubor není podepsaná zpráva ZFO.".into())
}

fn read_tlv(b: &[u8], pos: usize, limit: usize) -> R<Tlv> {
    if pos + 2 > limit {
        return bad();
    }
    let tag = b[pos];
    if tag & 0x1f == 0x1f {
        return bad();
    }
    let constructed = tag & 0x20 != 0;
    let first = b[pos + 1];
    if first == 0x80 {
        return if constructed { Ok(Tlv { tag, constructed, start: pos + 2, end: None }) } else { bad() };
    }
    if first < 0x80 {
        let end = pos + 2 + first as usize;
        return if end > limit { bad() } else { Ok(Tlv { tag, constructed, start: pos + 2, end: Some(end) }) };
    }
    let count = (first & 0x7f) as usize;
    if count > 4 || pos + 2 + count > limit {
        return bad();
    }
    let len = b[pos + 2..pos + 2 + count].iter().fold(0usize, |a, &x| a * 256 + x as usize);
    let end = pos + 2 + count + len;
    if end > limit {
        bad()
    } else {
        Ok(Tlv { tag, constructed, start: pos + 2 + count, end: Some(end) })
    }
}

/// Projde potomky složeného TLV; vrátí pozici za ním.
fn walk(b: &[u8], parent: Tlv, limit: usize, depth: usize, visit: &mut dyn FnMut(Tlv) -> R<()>) -> R<usize> {
    if depth > MAX_DEPTH || !parent.constructed {
        return bad();
    }
    let stop = parent.end.unwrap_or(limit);
    let mut pos = parent.start;
    loop {
        if parent.end.is_none() && pos + 1 < b.len() && b[pos] == 0 && b[pos + 1] == 0 {
            return Ok(pos + 2);
        }
        if Some(pos) == parent.end {
            return Ok(pos);
        }
        let child = read_tlv(b, pos, stop)?;
        visit(child)?;
        pos = match child.end {
            Some(e) => e,
            None => walk(b, child, stop, depth + 1, &mut |_| Ok(()))?,
        };
    }
}

fn first_children(b: &[u8], parent: Tlv, limit: usize, depth: usize, n: usize) -> R<Vec<Option<Tlv>>> {
    let mut items = Vec::new();
    walk(b, parent, limit, depth, &mut |c| {
        if items.len() < n {
            items.push(c);
        }
        Ok(())
    })?;
    Ok((0..n).map(|i| items.get(i).copied()).collect())
}

fn octets(b: &[u8], t: Tlv, limit: usize, depth: usize, out: &mut Vec<(usize, usize)>) -> R<()> {
    if t.tag & 0xdf != 0x04 {
        return bad();
    }
    if !t.constructed {
        let end = t.end.ok_or("ZFO: neplatná délka")?;
        if end > t.start {
            if out.len() > b.len() / MIN_AVERAGE_PART_BYTES + 16 {
                return bad();
            }
            out.push((t.start, end));
        }
        return Ok(());
    }
    let inner_limit = t.end.unwrap_or(limit);
    walk(b, t, limit, depth, &mut |p| octets(b, p, inner_limit, depth + 1, out))?;
    Ok(())
}

/// Vyjme zapouzdřený obsah (XML) z CMS SignedData.
pub fn unwrap_cms(b: &[u8]) -> R<Vec<u8>> {
    let limit = b.len();
    let ci = read_tlv(b, 0, limit)?;
    if ci.tag != 0x30 {
        return bad();
    }
    let v = first_children(b, ci, limit, 0, 2)?;
    let (Some(ty), Some(wrapped)) = (v[0], v[1]) else { return bad() };
    if ty.tag != 0x06 || ty.end.map(|e| &b[ty.start..e]) != Some(&SIGNED_DATA_OID[..]) || wrapped.tag != 0xa0 {
        return bad();
    }
    let Some(sd) = first_children(b, wrapped, limit, 1, 1)?[0] else { return bad() };
    if sd.tag != 0x30 {
        return bad();
    }
    let Some(encap) = first_children(b, sd, limit, 2, 3)?[2] else { return bad() };
    if encap.tag != 0x30 {
        return bad();
    }
    let Some(explicit) = first_children(b, encap, limit, 3, 2)?[1] else {
        return Err("ZFO neobsahuje zapouzdřený obsah.".into());
    };
    if explicit.tag != 0xa0 {
        return bad();
    }
    let Some(content) = first_children(b, explicit, limit, 4, 1)?[0] else {
        return Err("ZFO neobsahuje zapouzdřený obsah.".into());
    };
    let mut parts = Vec::new();
    octets(b, content, limit, 5, &mut parts)?;
    Ok(parts.iter().flat_map(|&(s, e)| b[s..e].iter().copied()).collect())
}

#[derive(Clone, Debug, Default)]
pub struct Party {
    pub name: String,
    pub box_id: String,
    pub address: String,
}

#[derive(Clone, Debug, Default)]
pub struct Parsed {
    pub delivery_info: bool,
    pub dm_id: String,
    pub subject: String,
    pub sender: Party,
    pub recipient: Party,
    pub sender_ref: String,
    pub recipient_ref: String,
    pub sender_ident: String,
    pub recipient_ident: String,
    pub to_hands: String,
    pub personal_delivery: bool,
    pub message_type: String,
    pub delivery_time: String,
    pub acceptance_time: String,
    pub status: i32,
    pub hash_alg: String,
    pub hash: String,
    pub has_timestamp: bool,
    /// (čas, popis)
    pub events: Vec<(String, String)>,
    pub files: Vec<Attachment>,
}

fn child<'a>(n: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    n.children().find(|c| c.is_element() && c.tag_name().name() == name)
}

fn text(n: Option<Node>, name: &str) -> String {
    let Some(n) = n else { return String::new() };
    child(n, name).and_then(|c| c.text()).or_else(|| n.attribute(name)).map(|t| t.trim().to_string()).unwrap_or_default()
}

fn b64(t: &str) -> Option<Vec<u8>> {
    let clean: String = t.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD.decode(clean).ok()
}

/// Rozbalí ZFO datové zprávy (DZ/ODZ) nebo doručenky (DD).
pub fn parse(zfo: &[u8]) -> R<Parsed> {
    let raw = unwrap_cms(zfo)?;
    let xml = String::from_utf8(raw).map_err(|_| "ZFO neobsahuje text v UTF-8.".to_string())?;
    let doc = Document::parse_with_options(&xml, ParsingOptions { allow_dtd: false, nodes_limit: 5_000_000 })
        .map_err(|e| format!("Obsah ZFO nelze přečíst ({e})."))?;
    let find = |name: &str| doc.descendants().find(|n| n.is_element() && n.tag_name().name() == name);
    let returned = find("dmReturnedMessage");
    let holder = returned.or_else(|| find("dmDelivery")).ok_or("ZFO neobsahuje datovou zprávu.")?;
    let dm = child(holder, "dmDm");
    let pick = |name: &str| {
        let v = text(dm, name);
        if v.is_empty() { text(Some(holder), name) } else { v }
    };
    let hash_node = child(holder, "dmHash");
    let mut p = Parsed {
        delivery_info: returned.is_none(),
        dm_id: pick("dmID"),
        subject: pick("dmAnnotation"),
        sender: Party { name: pick("dmSender"), box_id: pick("dbIDSender"), address: pick("dmSenderAddress") },
        recipient: Party { name: pick("dmRecipient"), box_id: pick("dbIDRecipient"), address: pick("dmRecipientAddress") },
        sender_ref: pick("dmSenderRefNumber"),
        recipient_ref: pick("dmRecipientRefNumber"),
        sender_ident: pick("dmSenderIdent"),
        recipient_ident: pick("dmRecipientIdent"),
        to_hands: pick("dmToHands"),
        personal_delivery: matches!(pick("dmPersonalDelivery").as_str(), "true" | "1"),
        message_type: pick("dmType"),
        delivery_time: text(Some(holder), "dmDeliveryTime"),
        acceptance_time: text(Some(holder), "dmAcceptanceTime"),
        status: text(Some(holder), "dmMessageStatus").parse().unwrap_or(0),
        hash_alg: hash_node.and_then(|h| h.attribute("algorithm")).unwrap_or("").to_string(),
        hash: hash_node.and_then(|h| h.text()).map(|t| t.trim().to_string()).unwrap_or_default(),
        has_timestamp: !text(Some(holder), "dmQTimestamp").is_empty(),
        ..Default::default()
    };
    if let Some(events) = child(holder, "dmEvents") {
        for e in events.children().filter(|c| c.is_element() && c.tag_name().name() == "dmEvent") {
            p.events.push((text(Some(e), "dmEventTime"), text(Some(e), "dmEventDescr")));
        }
    }
    for f in holder.descendants().filter(|n| n.is_element() && n.tag_name().name() == "dmFile") {
        let name = f.attribute("dmFileDescr").unwrap_or("").to_string();
        let content = match child(f, "dmEncodedContent") {
            Some(e) => b64(e.text().unwrap_or("")).ok_or_else(|| format!("Příloha {name} v ZFO má neplatné kódování."))?,
            None => match child(f, "dmXMLContent") {
                Some(x) => xml[x.range()].as_bytes().to_vec(),
                None => continue,
            },
        };
        p.files.push(Attachment { name, mime: f.attribute("dmMimeType").unwrap_or("").into(), content });
    }
    Ok(p)
}

/// Nepodepsané ZFO pro testy a předváděcí videa (stejná struktura CMS jako skutečné ZFO).
#[cfg(any(test, feature = "demo"))]
pub mod fake {
    use super::SIGNED_DATA_OID;

    fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
        let mut v = vec![tag];
        let n = body.len();
        if n < 0x80 {
            v.push(n as u8);
        } else if n < 0x100 {
            v.extend([0x81, n as u8]);
        } else if n < 0x10000 {
            v.extend([0x82, (n >> 8) as u8, n as u8]);
        } else {
            v.extend([0x83, (n >> 16) as u8, (n >> 8) as u8, n as u8]);
        }
        v.extend(body);
        v
    }

    /// Minimální CMS SignedData s daným obsahem; obsah je rozdělen na části po 1000 B jako u skutečných ZFO.
    pub fn fake_zfo(content: &[u8]) -> Vec<u8> {
        let parts: Vec<u8> = content.chunks(1000).flat_map(|c| tlv(0x04, c)).collect();
        let octet = tlv(0x24, &parts);
        let encap = tlv(0x30, &[tlv(0x06, &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x01]), tlv(0xa0, &octet)].concat());
        let sd = tlv(0x30, &[tlv(0x02, &[1]), tlv(0x31, &[]), encap].concat());
        tlv(0x30, &[tlv(0x06, &SIGNED_DATA_OID), tlv(0xa0, &sd)].concat())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use super::fake::fake_zfo;

    #[test]
    fn parses_delivery_info() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?><q:GetDeliveryInfoResponse xmlns:q="http://isds.czechpoint.cz/v20"><q:dmDelivery>
          <q:dmDm><q:dmID>1820090562</q:dmID><q:dbIDSender>jsifezt</q:dbIDSender><q:dmSender>Jan Ukázka</q:dmSender>
          <q:dbIDRecipient>cfiuk4i</q:dbIDRecipient><q:dmRecipient>RIHA legal</q:dmRecipient><q:dmAnnotation>Věc &amp; test</q:dmAnnotation></q:dmDm>
          <q:dmHash algorithm="SHA-256">AbC=</q:dmHash><q:dmQTimestamp>MII=</q:dmQTimestamp>
          <q:dmDeliveryTime>2027-01-01T13:04:10.5+01:00</q:dmDeliveryTime><q:dmMessageStatus>4</q:dmMessageStatus>
          <q:dmEvents><q:dmEvent><q:dmEventTime>2027-01-01T13:04:10+01:00</q:dmEventTime><q:dmEventDescr>EV0: Zpráva byla podána.</q:dmEventDescr></q:dmEvent>
          <q:dmEvent><q:dmEventTime>2027-01-01T13:04:11+01:00</q:dmEventTime><q:dmEventDescr>EV5: Zpráva byla dodána.</q:dmEventDescr></q:dmEvent></q:dmEvents>
          </q:dmDelivery></q:GetDeliveryInfoResponse>"#;
        let p = parse(&fake_zfo(xml.as_bytes())).unwrap();
        assert!(p.delivery_info);
        assert_eq!(p.dm_id, "1820090562");
        assert_eq!(p.subject, "Věc & test");
        assert_eq!(p.recipient.box_id, "cfiuk4i");
        assert_eq!(p.events.len(), 2);
        assert_eq!(p.hash_alg, "SHA-256");
        assert!(p.has_timestamp);
    }

    #[test]
    fn parses_message_with_files() {
        let big = "A".repeat(5000);
        let xml = format!(
            r#"<q:MessageDownloadResponse xmlns:q="http://isds.czechpoint.cz/v20"><q:dmReturnedMessage><q:dmDm><q:dmID>7</q:dmID>
            <q:dmAnnotation>X</q:dmAnnotation><q:dmFiles><q:dmFile dmMimeType="application/pdf" dmFileMetaType="main" dmFileDescr="a.pdf">
            <q:dmEncodedContent>JVBERi0=</q:dmEncodedContent></q:dmFile><q:dmFile dmMimeType="text/plain" dmFileMetaType="enclosure" dmFileDescr="b.txt">
            <q:dmEncodedContent>{big}</q:dmEncodedContent></q:dmFile></q:dmFiles></q:dmDm></q:dmReturnedMessage></q:MessageDownloadResponse>"#
        );
        let p = parse(&fake_zfo(xml.as_bytes())).unwrap();
        assert!(!p.delivery_info);
        assert_eq!(p.files.len(), 2);
        assert_eq!(p.files[0].content, b"%PDF-");
        assert_eq!(p.files[1].name, "b.txt");
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse(b"%PDF-1.4 nothing").is_err());
        assert!(parse(&[0x30, 0x84, 0xff, 0xff, 0xff, 0xff]).is_err());
        assert!(parse(&[]).is_err());
    }
}
