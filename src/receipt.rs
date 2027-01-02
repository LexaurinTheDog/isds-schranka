//! Čitelný opis doručenky datové zprávy v PDF (A4). Vzhled podle lawoss
//! (apps/server/src/lawoss/datove-schranky/delivery-pdf.ts, MIT): modrá hlavička ISDS, odesílatel, adresát,
//! věc, údaje o doručení, události, otisk zprávy. Právně relevantní zůstává podepsané ZFO doručenky.

use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point, Rect};
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::{Fill, FillRule, LineCap, LineJoin, Stroke};
use krilla::surface::Surface;
use krilla::text::{Font, TextDirection};
use krilla::Document;

use crate::zfo::Parsed;

static REGULAR: &[u8] = include_bytes!("../assets/fonts/LiberationSans-Regular.ttf");
static BOLD: &[u8] = include_bytes!("../assets/fonts/LiberationSans-Bold.ttf");

const W: f32 = 595.28;
const H: f32 = 841.89;
const MX: f32 = 40.0;
const CW: f32 = W - 2.0 * MX;
const BANNER: f32 = 42.0;
const FOOTER_Y: f32 = 796.0;
const MAX_Y: f32 = 782.0;

const BLUE: (u8, u8, u8) = (0x23, 0x62, 0xA2);
const GOLD: (u8, u8, u8) = (0xFC, 0xB7, 0x13);
const INK: (u8, u8, u8) = (0x22, 0x22, 0x22);
const MUTED: (u8, u8, u8) = (0x68, 0x68, 0x68);
const RULE: (u8, u8, u8) = (0xC8, 0xCE, 0xD6);
const WHITE: (u8, u8, u8) = (0xFF, 0xFF, 0xFF);
const PALE: (u8, u8, u8) = (0xDC, 0xE8, 0xF5);

struct Fonts {
    regular: Font,
    bold: Font,
    reg_face: ttf_parser::Face<'static>,
    bold_face: ttf_parser::Face<'static>,
}

impl Fonts {
    fn load() -> Result<Fonts, String> {
        let f = |d: &'static [u8]| Font::new(d.to_vec().into(), 0).ok_or("Písmo nelze načíst.".to_string());
        let p = |d: &'static [u8]| ttf_parser::Face::parse(d, 0).map_err(|_| "Písmo nelze načíst.".to_string());
        Ok(Fonts { regular: f(REGULAR)?, bold: f(BOLD)?, reg_face: p(REGULAR)?, bold_face: p(BOLD)? })
    }

    fn width(&self, s: &str, size: f32, bold: bool) -> f32 {
        let face = if bold { &self.bold_face } else { &self.reg_face };
        let upem = face.units_per_em() as f32;
        s.chars()
            .map(|c| face.glyph_index(c).and_then(|g| face.glyph_hor_advance(g)).unwrap_or(upem as u16 / 2) as f32)
            .sum::<f32>()
            * size
            / upem
    }

    fn wrap(&self, text: &str, size: f32, bold: bool, max: f32) -> Vec<String> {
        let mut out = Vec::new();
        for para in text.replace("\r\n", "\n").split('\n') {
            let mut cur = String::new();
            for word in para.split_whitespace() {
                let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
                if self.width(&cand, size, bold) <= max {
                    cur = cand;
                    continue;
                }
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                // Dlouhé řetězce bez mezer (otisky, názvy souborů) se lámou po znacích.
                for ch in word.chars() {
                    let next = format!("{cur}{ch}");
                    if self.width(&next, size, bold) > max && !cur.is_empty() {
                        out.push(std::mem::replace(&mut cur, ch.to_string()));
                    } else {
                        cur = next;
                    }
                }
            }
            if !cur.is_empty() {
                out.push(cur);
            }
        }
        out
    }
}

fn fill(s: &mut Surface, c: (u8, u8, u8)) {
    s.set_fill(Some(Fill { paint: rgb::Color::new(c.0, c.1, c.2).into(), opacity: NormalizedF32::ONE, rule: FillRule::NonZero }));
}

fn rect(s: &mut Surface, x: f32, y: f32, w: f32, h: f32, c: (u8, u8, u8)) {
    let mut pb = PathBuilder::new();
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        pb.push_rect(r);
    }
    if let Some(p) = pb.finish() {
        fill(s, c);
        s.draw_path(&p);
    }
}

/// Značka ISDS: žlutá obálka s chlopní (obrys, ne vyplněný obdélník), jako v hlavičce mojedatovaschranka.cz.
fn envelope(s: &mut Surface, x: f32, y: f32) {
    let (w, h) = (22.0, 15.0);
    let mut pb = PathBuilder::new();
    pb.move_to(x, y);
    pb.line_to(x + w, y);
    pb.line_to(x + w, y + h);
    pb.line_to(x, y + h);
    pb.close();
    pb.move_to(x, y + 0.6);
    pb.line_to(x + w / 2.0, y + h * 0.58);
    pb.line_to(x + w, y + 0.6);
    pb.move_to(x, y + h);
    pb.line_to(x + w * 0.38, y + h * 0.42);
    pb.move_to(x + w, y + h);
    pb.line_to(x + w * 0.62, y + h * 0.42);
    let Some(path) = pb.finish() else { return };
    s.set_fill(None);
    s.set_stroke(Some(Stroke {
        paint: rgb::Color::new(GOLD.0, GOLD.1, GOLD.2).into(),
        width: 1.8,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    }));
    s.draw_path(&path);
    s.set_stroke(None);
}

/// 2027-01-01T13:04:10.5+01:00 → 01. 01. 2027 13:04:10 (čas tak, jak ho uvádí ISDS)
pub fn format_time(t: &str) -> String {
    let b = t.as_bytes();
    if b.len() >= 19 && b[4] == b'-' && b[10] == b'T' {
        format!("{}. {}. {} {}", &t[8..10], &t[5..7], &t[0..4], &t[11..19])
    } else if t.is_empty() {
        "—".into()
    } else {
        t.to_string()
    }
}

fn size_text(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1 << 20 {
        format!("{:.2} kB", n as f64 / 1024.0).replace('.', ",")
    } else {
        format!("{:.2} MB", n as f64 / (1u64 << 20) as f64).replace('.', ",")
    }
}

fn type_text(code: &str) -> String {
    match code {
        "V" => "Veřejná datová zpráva (V)".into(),
        "I" => "Iniciační poštovní datová zpráva (I)".into(),
        "K" => "Poštovní datová zpráva (K)".into(),
        "O" => "Odpovědní poštovní datová zpráva (O)".into(),
        "" => String::new(),
        c => c.to_string(),
    }
}

/// Přidá úplné údaje z podepsané zprávy, pokud jsou k dispozici (doručenka nese jen obálku).
pub fn merge(mut d: Parsed, msg: Option<&Parsed>) -> Parsed {
    if let Some(m) = msg {
        let fill_in = |a: &mut String, b: &String| {
            if a.is_empty() {
                a.clone_from(b);
            }
        };
        fill_in(&mut d.subject, &m.subject);
        fill_in(&mut d.sender.name, &m.sender.name);
        fill_in(&mut d.sender.address, &m.sender.address);
        fill_in(&mut d.recipient.name, &m.recipient.name);
        fill_in(&mut d.recipient.address, &m.recipient.address);
        if d.files.is_empty() {
            d.files = m.files.iter().map(|f| crate::ops::Attachment { content: vec![0; f.content.len()], ..f.clone() }).collect();
        }
    }
    d
}

/// y, text, velikost, tučně, barva, zarovnat vpravo
type Line = (f32, String, f32, bool, (u8, u8, u8), bool);
type Bar = (f32, f32, f32, f32, (u8, u8, u8));

struct Writer<'a> {
    doc: Document,
    f: &'a Fonts,
    lines: Vec<Line>,
    rects: Vec<Bar>,
    pages: Vec<(Vec<Line>, Vec<Bar>)>,
    y: f32,
}

impl Writer<'_> {
    fn text(&mut self, x_right: bool, y: f32, s: &str, size: f32, bold: bool, c: (u8, u8, u8)) {
        self.lines.push((y, s.to_string(), size, bold, c, x_right));
    }

    fn new_page(&mut self) {
        if !self.lines.is_empty() || !self.rects.is_empty() {
            self.pages.push((std::mem::take(&mut self.lines), std::mem::take(&mut self.rects)));
        }
        self.y = BANNER + 3.5 + 18.0;
    }

    fn ensure(&mut self, h: f32) {
        if self.y + h > MAX_Y {
            self.new_page();
        }
    }

    fn rule(&mut self) {
        let y = self.y;
        self.rects.push((MX, y, CW, 0.6, RULE));
        self.y += 9.0;
    }

    fn eyebrow(&mut self, s: &str) {
        self.ensure(24.0);
        let y = self.y + 8.0;
        self.text(false, y, s, 7.5, true, MUTED);
        self.y += 13.0;
    }

    fn para(&mut self, s: &str, size: f32, bold: bool, c: (u8, u8, u8)) {
        let lh = size * 1.3;
        for line in self.f.wrap(if s.is_empty() { "—" } else { s }, size, bold, CW) {
            self.ensure(lh);
            let y = self.y + size;
            self.text(false, y, &line, size, bold, c);
            self.y += lh;
        }
    }

    fn row(&mut self, label: &str, value: &str) {
        if value.is_empty() {
            return;
        }
        let lw = 150.0;
        let lines = self.f.wrap(value, 9.0, false, CW - lw);
        self.ensure(12.0 * lines.len() as f32);
        let y0 = self.y + 9.0;
        self.text(false, y0, label, 8.5, false, MUTED);
        for (i, l) in lines.iter().enumerate() {
            self.lines.push((y0 + 12.0 * i as f32, format!("\u{0}{l}"), 9.0, false, INK, false));
        }
        self.y += 12.0 * lines.len() as f32 + 1.0;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction { Received, Sent, Unknown }

impl From<bool> for Direction {
    fn from(received: bool) -> Self {
        if received { Self::Received } else { Self::Sent }
    }
}

impl Direction {
    pub fn resolve(d: &Parsed, own: &str) -> Self {
        if own.is_empty() { return Self::Unknown; }
        match (own.eq_ignore_ascii_case(&d.sender.box_id), own.eq_ignore_ascii_case(&d.recipient.box_id)) {
            (true, false) => Self::Sent,
            (false, true) => Self::Received,
            _ => Self::Unknown,
        }
    }

    pub fn prefix(self) -> &'static str {
        match self { Self::Received => "DZ", Self::Sent => "ODZ", Self::Unknown => "Zprava" }
    }

    fn references(self, d: &Parsed) -> [(&'static str, &str); 4] {
        match self {
            Self::Unknown => [
                ("Č. j. odesílatele", &d.sender_ref), ("Č. j. adresáta", &d.recipient_ref),
                ("Spis. zn. odesílatele", &d.sender_ident), ("Spis. zn. adresáta", &d.recipient_ident),
            ],
            Self::Sent => [
                ("Naše č. j.", &d.sender_ref), ("Vaše č. j.", &d.recipient_ref),
                ("Naše spis. zn.", &d.sender_ident), ("Vaše spis. zn.", &d.recipient_ident),
            ],
            Self::Received => [
                ("Naše č. j.", &d.recipient_ref), ("Vaše č. j.", &d.sender_ref),
                ("Naše spis. zn.", &d.recipient_ident), ("Vaše spis. zn.", &d.sender_ident),
            ],
        }
    }
}

pub fn render(d: &Parsed, direction: impl Into<Direction>) -> Result<Vec<u8>, String> {
    let direction = direction.into();
    let (folder, dir) = match direction {
        Direction::Received => ("PŘIJATÉ ZPRÁVY", "Přijatá datová zpráva"),
        Direction::Sent => ("ODESLANÉ ZPRÁVY", "Odeslaná datová zpráva"),
        Direction::Unknown => ("SOUBOR ZFO", "Datová zpráva"),
    };
    let fonts = Fonts::load()?;
    let mut w = Writer { doc: Document::new(), f: &fonts, lines: vec![], rects: vec![], pages: vec![], y: 0.0 };
    w.new_page();
    let dm = if d.dm_id.is_empty() { "—" } else { &d.dm_id };

    let crumb = format!("{folder}  ›  DETAIL ZPRÁVY {dm}");
    let y = w.y + 8.0;
    w.text(false, y, &crumb, 8.0, true, BLUE);
    w.y += 14.0;
    w.rule();

    for (label, p) in [("ODESÍLATEL", &d.sender), ("ADRESÁT", &d.recipient)] {
        w.eyebrow(label);
        w.para(if p.name.is_empty() { "Neuvedeno" } else { &p.name }, 11.5, false, INK);
        let mut meta = vec![format!("ID: {}", if p.box_id.is_empty() { "—" } else { &p.box_id })];
        if !p.address.is_empty() {
            meta.push(p.address.clone());
        }
        if label == "ADRESÁT" && !d.to_hands.is_empty() {
            meta.push(format!("K rukám: {}", d.to_hands));
        }
        w.para(&meta.join("  ·  "), 8.0, false, MUTED);
        w.y += 3.0;
        w.rule();
    }

    w.eyebrow("VĚC");
    w.para(&d.subject, 11.0, false, INK);
    w.y += 3.0;
    w.rule();

    w.eyebrow("ÚDAJE O ZPRÁVĚ");
    w.row("ID datové zprávy", dm);
    w.row("Typ zprávy", &type_text(&d.message_type));
    w.row("Stav", crate::ops::status_text(d.status));
    w.row("Dodáno", &format_time(&d.delivery_time));
    w.row("Doručeno", &if d.acceptance_time.is_empty() { String::new() } else { format_time(&d.acceptance_time) });
    for (label, value) in direction.references(d) {
        w.row(label, value);
    }
    w.row("Do vlastních rukou", if d.personal_delivery { "ano" } else { "" });
    w.y += 3.0;
    w.rule();

    if !d.events.is_empty() {
        w.eyebrow("UDÁLOSTI");
        for (t, e) in &d.events {
            w.row(&format_time(t), e);
        }
        w.y += 3.0;
        w.rule();
    }

    if !d.files.is_empty() {
        w.eyebrow("PÍSEMNOSTI");
        for (i, f) in d.files.iter().enumerate() {
            let kind = if i == 0 { "Hlavní písemnost" } else { "Příloha" };
            w.row(kind, &format!("{} ({})", f.name, size_text(f.content.len())));
        }
        w.y += 3.0;
        w.rule();
    }

    w.eyebrow("OTISK ZPRÁVY");
    w.row("Algoritmus", if d.hash_alg.is_empty() { "—" } else { &d.hash_alg });
    w.row("Hodnota", if d.hash.is_empty() { "—" } else { &d.hash });
    w.row("Časové razítko", if d.has_timestamp { "ano (kvalifikované časové razítko je v ZFO)" } else { "ne" });
    w.y += 6.0;
    w.para(
        "Tento dokument je čitelným opisem doručenky. Elektronickou pečeť ISDS a kvalifikované časové razítko nese \
         pouze podepsaný soubor ZFO; pro důkazní účely použijte ZFO.",
        8.0,
        false,
        MUTED,
    );
    w.new_page();

    let total = w.pages.len();
    let now = chrono_now();
    let pages = std::mem::take(&mut w.pages);
    let mut doc = std::mem::replace(&mut w.doc, Document::new());
    for (i, (lines, rects)) in pages.into_iter().enumerate() {
        let mut page = doc.start_page_with(PageSettings::from_wh(W, H).ok_or("Neplatná velikost stránky.")?);
        let mut s = page.surface();
        // hlavička
        rect(&mut s, 0.0, 0.0, W, BANNER, BLUE);
        rect(&mut s, 0.0, BANNER, W, 3.5, GOLD);
        envelope(&mut s, MX, 13.5);
        let t = |s: &mut Surface, x: f32, y: f32, txt: &str, size: f32, bold: bool, c: (u8, u8, u8)| {
            fill(s, c);
            let font = if bold { fonts.bold.clone() } else { fonts.regular.clone() };
            s.draw_text(Point::from_xy(x, y), font, size, txt, false, TextDirection::Auto);
        };
        t(&mut s, MX + 30.0, 20.0, "DATOVÉ SCHRÁNKY", 11.0, true, WHITE);
        t(&mut s, MX + 30.0, 32.0, if i == 0 { "DORUČENKA DATOVÉ ZPRÁVY" } else { "DORUČENKA DATOVÉ ZPRÁVY (pokračování)" }, 8.0, false, PALE);
        let idt = format!("ID: {dm}");
        t(&mut s, W - MX - fonts.width(&idt, 9.5, true), 20.0, &idt, 9.5, true, WHITE);
        t(&mut s, W - MX - fonts.width(dir, 8.0, false), 32.0, dir, 8.0, false, PALE);
        for (x, y, rw, rh, c) in rects {
            rect(&mut s, x, y, rw, rh, c);
        }
        for (y, txt, size, bold, c, right) in lines {
            let (x, txt) = match txt.strip_prefix('\u{0}') {
                Some(v) => (MX + 150.0, v.to_string()),
                None if right => (W - MX - fonts.width(&txt, size, bold), txt),
                None => (MX, txt),
            };
            t(&mut s, x, y, &txt, size, bold, c);
        }
        // patička
        rect(&mut s, MX, FOOTER_Y, CW, 0.7, RULE);
        t(&mut s, MX, FOOTER_Y + 12.0, &format!("Čitelný opis doručenky datové zprávy ISDS · ID {dm}"), 7.5, true, INK);
        t(&mut s, MX, FOOTER_Y + 23.0, &format!("Elektronickou pečeť a časové razítko nese soubor DD_{dm}.zfo."), 7.0, false, MUTED);
        let pg = format!("Strana {} / {total}", i + 1);
        t(&mut s, W - MX - fonts.width(&pg, 7.5, true), FOOTER_Y + 12.0, &pg, 7.5, true, INK);
        let pr = format!("Vytvořeno: {now}");
        t(&mut s, W - MX - fonts.width(&pr, 7.0, false), FOOTER_Y + 23.0, &pr, 7.0, false, MUTED);
        s.finish();
        page.finish();
    }
    doc.finish().map_err(|e| format!("PDF doručenky nelze vytvořit ({e:?})."))
}

/// Místní čas bez další závislosti: UTC z SystemTime; popisek uvádí UTC.
fn chrono_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // civil_from_days (H. Hinnant)
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{d:02}. {m:02}. {y} {:02}:{:02} UTC", rem / 3600, rem % 3600 / 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_czech_pdf() {
        let mut d = Parsed { dm_id: "1820090562".into(), subject: "Žluťoučký kůň úpěl ďábelské ódy".into(), status: 4, ..Default::default() };
        d.sender.name = "JUDr. Vojtěch Říha, Ph.D.".into();
        d.recipient.box_id = "cfiuk4i".into();
        d.hash = "x".repeat(300);
        d.events = (0..80).map(|i| (format!("2027-01-01T13:{:02}:00+01:00", i % 60), "EV5: Zpráva byla dodána do schránky.".into())).collect();
        let pdf = render(&d, false).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        if let Ok(dir) = std::env::var("ISDS_RECEIPT_SAMPLE") {
            let mut s = Parsed { dm_id: "1820090562".into(), subject: "Test aplikace isds-schranka – není třeba reagovat".into(), status: 4, message_type: "K".into(), ..Default::default() };
            s.sender = crate::zfo::Party { name: "JUDr. Vojtěch Říha, Ph.D.".into(), box_id: "jsifezt".into(), address: "Moulíkova 2239/3, 150 00 Praha 5".into() };
            s.recipient = crate::zfo::Party { name: "RIHA legal advokátní kancelář s.r.o.".into(), box_id: "cfiuk4i".into(), address: "Moulíkova 2239/3, 150 00 Praha 5".into() };
            s.delivery_time = "2027-01-01T13:04:11.123+01:00".into();
            s.hash_alg = "SHA-256".into();
            s.hash = "q8VZ3nJ1wA9cXo2m7tP4rYbE6fH0kLdS5gUiNzC3vBx=".into();
            s.has_timestamp = true;
            s.events = vec![
                ("2027-01-01T13:04:10+01:00".into(), "EV0: Zpráva byla podána.".into()),
                ("2027-01-01T13:04:11+01:00".into(), "EV5: Zpráva byla dodána do schránky adresáta.".into()),
            ];
            s.files = vec![crate::ops::Attachment { name: "test-isds-schranka.pdf".into(), mime: String::new(), content: vec![0; 612] }];
            std::fs::write(format!("{dir}/DD_sample.pdf"), render(&s, false).unwrap()).unwrap();
        }
        let doc = hayro::hayro_syntax::Pdf::new(pdf).unwrap();
        assert!(doc.pages().len() >= 2, "dlouhý seznam událostí musí pokračovat na další stránce");
    }

    #[test]
    fn time_format() {
        assert_eq!(format_time("2027-01-01T13:04:10.5+01:00"), "01. 01. 2027 13:04:10");
        assert_eq!(format_time(""), "—");
    }
}

#[cfg(test)]
mod offline_tests {
    #[test]
    fn direction_and_references_follow_parties_not_filename() {
        use super::{Direction::*, Direction, Parsed};
        let mut m = Parsed { sender_ref: "A1".into(), recipient_ref: "B2".into(),
            sender_ident: "A3".into(), recipient_ident: "B4".into(), ..Default::default() };
        m.sender.box_id = "abc1234".into();
        m.recipient.box_id = "xyz5678".into();
        assert_eq!(Direction::resolve(&m, "ABC1234"), Sent);
        assert_eq!(Direction::resolve(&m, "xyz5678"), Received);
        assert_eq!(Direction::resolve(&m, "zzz0000"), Unknown);
        assert_eq!(Direction::resolve(&m, ""), Unknown);
        assert_eq!(Sent.references(&m).map(|r| r.1), ["A1","B2","A3","B4"]);
        assert_eq!(Received.references(&m).map(|r| r.1), ["B2","A1","B4","A3"]);
        assert_eq!(Unknown.references(&m)[0], ("Č. j. odesílatele", "A1"));
        assert_eq!(Unknown.references(&m)[3], ("Spis. zn. adresáta", "B4"));
        m.recipient.box_id.clone_from(&m.sender.box_id);
        assert_eq!(Direction::resolve(&m, "abc1234"), Unknown);
    }
    #[test]
    fn renders_from_message_envelope() {
        let m = crate::zfo::Parsed { dm_id: "1".into(), subject: "Věc".into(), delivery_time: "2026-01-01T10:00:00".into(), ..Default::default() };
        let pdf = super::render(&m, true).unwrap();
        assert!(pdf.starts_with(b"%PDF"));
    }
}

/// Ukázkový dokument pro předváděcí videa (ladicí sestavení): nadpis, podnadpis a odstavce na stránkách A4.
#[cfg(feature = "demo")]
type DocPages = Vec<Vec<(f32, f32, String, f32, bool)>>;

#[cfg(feature = "demo")]
pub fn sample_document(head: &str, title: &str, paras: &[&str]) -> Result<Vec<u8>, String> {
    let fonts = Fonts::load()?;
    let mut doc = Document::new();
    let mut pages: DocPages = vec![vec![]];
    let mut y = 70.0;
    let push = |pages: &mut DocPages, y: &mut f32, x: f32, s: String, size: f32, bold: bool, lh: f32| {
        if *y + lh > H - 60.0 {
            pages.push(vec![]);
            *y = 70.0;
        }
        pages.last_mut().unwrap().push((x, *y, s, size, bold));
        *y += lh;
    };
    for l in fonts.wrap(head, 10.0, true, CW) {
        push(&mut pages, &mut y, MX, l, 10.0, true, 14.0);
    }
    y += 24.0;
    let tw = fonts.width(title, 15.0, true);
    push(&mut pages, &mut y, (W - tw) / 2.0, title.to_string(), 15.0, true, 30.0);
    for p in paras {
        for l in fonts.wrap(p, 10.5, false, CW) {
            push(&mut pages, &mut y, MX, l, 10.5, false, 15.0);
        }
        y += 8.0;
    }
    let total = pages.len();
    for (i, lines) in pages.into_iter().enumerate() {
        let mut page = doc.start_page_with(PageSettings::from_wh(W, H).ok_or("Neplatná velikost stránky.")?);
        let mut s = page.surface();
        fill(&mut s, INK);
        for (x, y, t, size, bold) in lines {
            let font = if bold { fonts.bold.clone() } else { fonts.regular.clone() };
            s.draw_text(Point::from_xy(x, y), font, size, &t, false, TextDirection::Auto);
        }
        let pg = format!("{} / {total}", i + 1);
        fill(&mut s, MUTED);
        s.draw_text(Point::from_xy(W - MX - fonts.width(&pg, 8.0, false), H - 30.0), fonts.regular.clone(), 8.0, &pg, false, TextDirection::Auto);
        s.finish();
        page.finish();
    }
    doc.finish().map_err(|e| format!("PDF nelze vytvořit ({e:?})."))
}
