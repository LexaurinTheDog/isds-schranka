//! Náhled příloh přímo v aplikaci. Vše běží lokálně a čistě v Rustu:
//! - PDF: hayro (vykreslení stránek na CPU, bez unsafe kódu),
//! - JPG, PNG, GIF, TIFF: image (omezená velikost dekódování proti „dekompresním bombám“),
//! - DOC, DOCX: převod na PDF přes LibreOffice (open source), je-li nainstalován;
//!   jinak u DOCX aspoň text dokumentu, vyčtený přímo z word/document.xml.
//!
//! Rozdělení podle typu převzato z lawoss (apps/app/src/lawoss/domains/integrations/data-box-message.ts).

use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;

pub const MAX_PAGES: usize = 30;
/// Šířka vykreslené stránky v pixelech (A4 při ~110 dpi).
const PAGE_PX: f32 = 900.0;
const MAX_IMAGE_PX: u32 = 2400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    Image,
    Word,
    Text,
    None,
}

pub fn kind(name: &str, mime: &str) -> Kind {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "pdf" => return Kind::Pdf,
        "jpg" | "jpeg" | "png" | "gif" | "tif" | "tiff" => return Kind::Image,
        "doc" | "docx" | "odt" | "rtf" => return Kind::Word,
        "txt" | "xml" | "isdoc" | "csv" => return Kind::Text,
        _ => {}
    }
    let m = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match m.as_str() {
        "application/pdf" => Kind::Pdf,
        "image/jpeg" | "image/jpg" | "image/png" | "image/gif" | "image/tiff" => Kind::Image,
        "application/msword" | "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => Kind::Word,
        m if m.starts_with("text/") || m == "application/xml" => Kind::Text,
        _ => Kind::None,
    }
}

/// Krátký štítek pro ikonu souboru a jeho barva (jako v lawoss: PDF červeně, dokumenty modře, tabulky zeleně).
pub fn badge(name: &str) -> (String, u32) {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_uppercase()).filter(|e| !e.is_empty() && e.len() <= 5);
    let ext = ext.unwrap_or_else(|| "SOUBOR".into());
    let color = match ext.as_str() {
        "PDF" => 0xC52A3A,
        "DOC" | "DOCX" | "ODT" | "RTF" | "TXT" => 0x2362A2,
        "XLS" | "XLSX" | "ODS" | "CSV" => 0x2E7D32,
        "JPG" | "JPEG" | "PNG" | "GIF" | "TIF" | "TIFF" => 0x8E44AD,
        "ZFO" => 0xB8860B,
        _ => 0x686868,
    };
    (ext, color)
}

/// Výsledek náhledu: obrázky stránek (RGBA8) nebo text, případně poznámka.
pub struct Rendered {
    pub pages: Vec<(u32, u32, Vec<u8>)>,
    pub text: Option<String>,
    pub note: String,
}

pub fn render(name: &str, mime: &str, data: &[u8]) -> Result<Rendered, String> {
    match kind(name, mime) {
        Kind::Pdf => pdf_pages(data, ""),
        Kind::Image => image_pages(data),
        Kind::Text => Ok(Rendered { pages: vec![], text: Some(String::from_utf8_lossy(&data[..data.len().min(2 << 20)]).into_owned()), note: String::new() }),
        Kind::Word => word(name, data),
        Kind::None => Err("Náhled tohoto formátu není k dispozici. Soubor uložte a otevřete v jiné aplikaci.".into()),
    }
}

pub fn pdf_pages(data: &[u8], note: &str) -> Result<Rendered, String> {
    use hayro::hayro_interpret::InterpreterSettings;
    use hayro::hayro_syntax::Pdf;
    use hayro::vello_cpu::color::palette::css::WHITE;
    use hayro::{PixmapSettings, RenderCache, RenderSettings};

    let pdf = Pdf::new(Arc::new(data.to_vec())).map_err(|_| "PDF nelze otevřít (poškozený nebo šifrovaný soubor).".to_string())?;
    let cache = RenderCache::new();
    let settings = InterpreterSettings::default();
    let pages = pdf.pages();
    let total = pages.len();
    let mut out = Vec::new();
    for page in pages.iter().take(MAX_PAGES) {
        let (w, h) = page.render_dimensions();
        if w <= 0.0 || h <= 0.0 {
            continue;
        }
        let scale = (PAGE_PX / w).clamp(0.2, 4.0).min(8000.0 / h);
        let px = hayro::render(page, &cache, &settings, &RenderSettings::default(), &PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE });
        let (pw, ph) = (px.width() as u32, px.height() as u32);
        // Bílé pozadí: premultiplikované RGBA se shoduje s nepremultiplikovaným.
        out.push((pw, ph, px.data_as_u8_slice().to_vec()));
    }
    let mut note = note.to_string();
    if total > MAX_PAGES {
        note = format!("{note}Zobrazeno prvních {MAX_PAGES} z {total} stran. Celý dokument uložte a otevřete v jiné aplikaci.").trim().into();
    }
    if out.is_empty() {
        return Err("PDF neobsahuje žádnou stránku.".into());
    }
    Ok(Rendered { pages: out, text: None, note })
}

fn image_pages(data: &[u8]) -> Result<Rendered, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .map_err(|_| "Obrázek nelze přečíst.".to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    limits.max_alloc = Some(300 << 20);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| format!("Obrázek nelze zobrazit ({e})."))?;
    let img = if img.width() > MAX_IMAGE_PX || img.height() > MAX_IMAGE_PX * 2 {
        img.resize(MAX_IMAGE_PX, MAX_IMAGE_PX * 2, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let note = if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") { "U vícestránkového TIFF je zobrazena první strana." } else { "" };
    Ok(Rendered { pages: vec![(rgba.width(), rgba.height(), rgba.into_raw())], text: None, note: note.into() })
}

/// Cesta k LibreOffice (soffice), pokud je nainstalován.
pub fn soffice() -> Option<PathBuf> {
    let mut c: Vec<PathBuf> = vec![];
    if cfg!(target_os = "macos") {
        c.push("/Applications/LibreOffice.app/Contents/MacOS/soffice".into());
    } else if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Ok(p) = std::env::var(var) {
                c.push(PathBuf::from(p).join(r"LibreOffice\program\soffice.exe"));
            }
        }
    } else {
        c.extend(["/usr/bin/soffice", "/usr/lib/libreoffice/program/soffice", "/opt/libreoffice/program/soffice", "/snap/bin/libreoffice"].map(PathBuf::from));
    }
    c.into_iter().find(|p| p.is_file())
}

fn word(name: &str, data: &[u8]) -> Result<Rendered, String> {
    if let Some(bin) = soffice() {
        match convert_to_pdf(&bin, name, data) {
            Ok(pdf) => return pdf_pages(&pdf, "Náhled vytvořen převodem v LibreOffice; vzhled se může od Wordu mírně lišit. "),
            Err(e) if !name.to_ascii_lowercase().ends_with(".docx") => return Err(e),
            Err(_) => {}
        }
    }
    if name.to_ascii_lowercase().ends_with(".docx") || data.starts_with(b"PK\x03\x04") {
        let text = docx_text(data)?;
        return Ok(Rendered {
            pages: vec![],
            text: Some(text),
            note: "Zobrazen jen text dokumentu. Pro náhled včetně vzhledu nainstalujte LibreOffice (libreoffice.org).".into(),
        });
    }
    Err("Náhled souborů DOC vyžaduje LibreOffice (libreoffice.org, zdarma). Soubor můžete uložit a otevřít jinde.".into())
}

/// Převod přes LibreOffice v odděleném dočasném profilu; makra se při převodu nespouštějí.
fn convert_to_pdf(bin: &std::path::Path, name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    let mut nonce = [0u8; 8];
    getrandom::getrandom(&mut nonce).map_err(|e| e.to_string())?;
    let dir = std::env::temp_dir().join(format!("isds-schranka-nahled-{:016x}", u64::from_be_bytes(nonce)));
    std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let _guard = RemoveDir(dir.clone());
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_else(|| "docx".into());
    let input = dir.join(format!("dokument.{ext}"));
    std::fs::write(&input, data).map_err(|e| e.to_string())?;
    let profile = dir.join("profil");
    let profile_url = format!("file:///{}", profile.display().to_string().replace('\\', "/").trim_start_matches('/'));
    let mut child = std::process::Command::new(bin)
        .arg(format!("-env:UserInstallation={profile_url}"))
        .args(["--headless", "--norestore", "--nologo", "--nodefault", "--convert-to", "pdf", "--outdir"])
        .arg(&dir)
        .arg(&input)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("LibreOffice nelze spustit ({e})."))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            break;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            return Err("Převod v LibreOffice trval příliš dlouho.".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    std::fs::read(dir.join("dokument.pdf")).map_err(|_| "LibreOffice dokument nepřevedl.".to_string())
}

struct RemoveDir(PathBuf);
impl Drop for RemoveDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Text dokumentu DOCX (odstavce a tabulky) bez externích nástrojů.
pub fn docx_text(data: &[u8]) -> Result<String, String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(data)).map_err(|_| "Soubor DOCX nelze otevřít.".to_string())?;
    let mut xml = String::new();
    zip.by_name("word/document.xml")
        .map_err(|_| "Soubor DOCX neobsahuje text dokumentu.".to_string())?
        .take(50 << 20)
        .read_to_string(&mut xml)
        .map_err(|_| "Text dokumentu DOCX nelze přečíst.".to_string())?;
    let doc = roxmltree::Document::parse_with_options(&xml, roxmltree::ParsingOptions { allow_dtd: false, nodes_limit: 5_000_000 })
        .map_err(|_| "Text dokumentu DOCX nelze přečíst.".to_string())?;
    let mut out = String::new();
    for p in doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "p") {
        for n in p.descendants().filter(|n| n.is_element()) {
            match n.tag_name().name() {
                "t" => out.push_str(n.text().unwrap_or("")),
                "tab" => out.push('\t'),
                "br" | "cr" => out.push('\n'),
                _ => {}
            }
        }
        out.push('\n');
    }
    Ok(out.trim_end().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert_eq!(kind("Usnesení.PDF", ""), Kind::Pdf);
        assert_eq!(kind("scan.tiff", ""), Kind::Image);
        assert_eq!(kind("x", "image/gif"), Kind::Image);
        assert_eq!(kind("smlouva.docx", ""), Kind::Word);
        assert_eq!(kind("a.zfo", ""), Kind::None);
        assert_eq!(badge("a.pdf"), ("PDF".into(), 0xC52A3A));
        assert_eq!(badge("bez_pripony").0, "SOUBOR");
    }

    #[test]
    fn renders_generated_pdf() {
        let d = crate::zfo::Parsed { dm_id: "1".into(), subject: "Test náhledu".into(), ..Default::default() };
        let pdf = crate::receipt::render(&d, true).unwrap();
        let r = render("doručenka.pdf", "", &pdf).unwrap();
        assert_eq!(r.pages.len(), 1);
        let (w, h, px) = &r.pages[0];
        assert_eq!(px.len(), (*w * *h * 4) as usize);
        // hlavička je modrá (#2362A2) – kontrola, že se opravdu kreslí
        let i = ((10 * *w + *w / 2) * 4) as usize;
        assert_eq!(&px[i..i + 3], &[0x23, 0x62, 0xA2]);
    }

    #[test]
    fn renders_png_and_rejects_bomb() {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(3, 2, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let r = render("a.png", "", &png).unwrap();
        assert_eq!((r.pages[0].0, r.pages[0].1), (3, 2));
        // PNG hlavička s rozměry 100000×100000
        let mut bomb = png.clone();
        bomb[16..24].copy_from_slice(&[0, 1, 0x86, 0xa0, 0, 1, 0x86, 0xa0]);
        assert!(render("b.png", "", &bomb).is_err());
    }

    #[test]
    fn docx_text_extraction() {
        let mut buf = Vec::new();
        {
            let mut z = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            z.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(
                &mut z,
                r#"<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>Žaloba</w:t></w:r></w:p><w:p><w:r><w:t>o zaplacení</w:t><w:tab/><w:t>100 Kč</w:t></w:r></w:p></w:body></w:document>"#.as_bytes(),
            )
            .unwrap();
            z.finish().unwrap();
        }
        assert_eq!(docx_text(&buf).unwrap(), "Žaloba\no zaplacení\t100 Kč");
        assert!(docx_text(b"not a zip").is_err());
    }
}
