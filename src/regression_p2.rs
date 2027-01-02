//! Offline regrese P2. Skutečná logika GUI, syntetické zprávy a lokální soubory.
use super::*;
use base64::Engine;
use slint::Model;

fn message(id: &str, nested: &[u8]) -> Vec<u8> {
    let encoded = base64::engine::general_purpose::STANDARD.encode(nested);
    zfo::fake::fake_zfo(format!(r#"<dmReturnedMessage><dmDm><dmID>{id}</dmID>
        <dmAnnotation>Detail {id}</dmAnnotation>
        <dmFiles><dmFile dmFileDescr="priloha.zfo"><dmEncodedContent>{encoded}</dmEncodedContent></dmFile></dmFiles>
        </dmDm></dmReturnedMessage>"#).as_bytes())
}

#[test]
fn nested_back_restores_envelope_receipt_files_and_original_bytes() {
    let (a, s) = fixture();
    let c = message("3", b"neni zfo");
    let b = message("2", &c);
    let original = message("1", &b);
    open_zfo_bytes(&a, &s, "a.zfo", original.clone(), 0).unwrap();
    let dd = zfo::Parsed {
        dm_id: "1".into(),
        delivery_info: true,
        ..Default::default()
    };
    s.lock().unwrap().offline.as_mut().unwrap().1 = Some(dd);
    let meta = a.get_d_meta();
    a.invoke_preview_file(0);
    assert_eq!(a.get_d_subject(), "Detail 2");
    a.invoke_preview_file(0);
    assert_eq!(a.get_d_subject(), "Detail 3");
    a.invoke_preview_file(0);
    assert!(!a.get_error().is_empty());
    assert_eq!(s.lock().unwrap().parents.len(), 2);
    a.invoke_back_detail();
    assert_eq!(a.get_d_subject(), "Detail 2");
    assert_eq!(s.lock().unwrap().detail.as_ref().unwrap().2[0].content, c);
    a.invoke_back_detail();
    assert_eq!(a.get_d_subject(), "Detail 1");
    assert_eq!(a.get_d_meta(), meta);
    assert_eq!(signed(&s, "1", Direction::Unknown).unwrap(), original);
    assert_eq!(
        s.lock()
            .unwrap()
            .offline
            .as_ref()
            .unwrap()
            .1
            .as_ref()
            .unwrap()
            .dm_id,
        "1"
    );
    a.invoke_back_detail();
    assert_eq!(a.get_page(), 0);
}

#[test]
fn nested_receipt_returns_to_online_message() {
    let (a, s) = fixture();
    let dd = zfo::fake::fake_zfo(b"<dmDelivery><dmDm><dmID>7</dmID></dmDm></dmDelivery>");
    a.set_page(3);
    a.set_d_subject("Původní".into());
    s.lock().unwrap().detail = Some((
        "7".into(),
        Direction::Sent,
        vec![Attachment {
            name: "dd.ZFO".into(),
            mime: String::new(),
            content: dd,
        }],
    ));
    a.invoke_preview_file(0);
    assert_eq!(a.get_page(), 6);
    assert_eq!(a.get_p_back(), 3);
    assert_eq!(a.get_d_subject(), "Původní");
    assert!(s.lock().unwrap().parents.is_empty());
}

#[test]
fn sent_refresh_keeps_confirmation_after_failure_or_delay() {
    let (a, s) = fixture();
    let item = |id: &str| Envelope {
        dm_id: id.into(),
        subject: "Test".into(),
        ..Default::default()
    };
    a.set_sent(rows(&[item("1")], false));
    finish_sent_refresh(&a, &s, "2", Err("offline".into()));
    assert!(a.get_status().contains("ID 2"));
    assert!(a.get_error().contains("neodesílejte"));
    assert_eq!(a.get_sent().row_data(0).unwrap().id, "1");
    finish_sent_refresh(&a, &s, "2", Ok(vec![item("1")]));
    assert!(a.get_status().contains("Obnovit"));
    finish_sent_refresh(&a, &s, "2", Ok(vec![item("2"), item("1")]));
    assert_eq!(a.get_sent().row_count(), 2);
    assert_eq!(a.get_sent().row_data(0).unwrap().id, "2");
    assert!(a.get_status().contains("ID 2"));
    assert!(a.get_error().is_empty());
}

#[test]
fn save_continues_after_errors_and_reports_every_failure() {
    let files: Vec<_> = ["a.pdf", "b.pdf", "c.pdf", "d.pdf"]
        .into_iter()
        .map(|name| Attachment {
            name: name.into(),
            mime: String::new(),
            content: vec![],
        })
        .collect();
    let mut calls = 0;
    let (status, errors) = save_batch(std::path::Path::new("ukazka"), "42", &files, |_, _| {
        calls += 1;
        if calls == 1 || calls == 3 {
            Err("zápis selhal".into())
        } else {
            Ok(())
        }
    });
    assert_eq!(calls, 4);
    assert!(status.contains("2 z 4"));
    assert_eq!(errors.lines().count(), 2);
    assert!(errors.contains("a.pdf") && errors.contains("c.pdf"));
}

#[test]
fn add_reports_all_unreadable_files_and_saves_without_overwrite() {
    let dir = std::env::temp_dir().join(format!(
        "isds-p2-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("ok.pdf"), b"obsah").unwrap();
    let (files, errors) = read_batch(vec![
        dir.join("a.pdf"),
        dir.join("ok.pdf"),
        dir.join("b.pdf"),
    ]);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].name, "ok.pdf");
    assert!(errors.contains("a.pdf") && errors.contains("b.pdf"));
    assert!(write_attachment(&dir.join("ok.pdf"), b"jiny").is_err());
    let (_, errors) = save_batch(&dir, "42", &files, write_attachment);
    assert!(errors.is_empty());
    for name in ["ok.pdf", "ok (2).pdf"] {
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), b"obsah");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn profile_names_match_hint() {
    assert!(valid_profile("Kancelar-1_A"));
    assert!(valid_profile(&"a".repeat(32)));
    for bad in ["", "á", "a b", "a/b", &"a".repeat(33)] {
        assert!(!valid_profile(bad));
    }
}

#[test]
fn incomplete_profile_explains_recovery() {
    for p in [
        json!({}),
        json!({"revision":null}),
        json!({"revision":""}),
        json!({"revision":"abc"}),
    ] {
        assert!(profile_revision(&p)
            .unwrap_err()
            .contains("Přidat schránku"));
    }
    assert!(profile_revision(&json!({"revision":"ab".repeat(16)})).is_ok());
}
