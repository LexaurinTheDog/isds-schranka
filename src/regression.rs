//! Skutečné callbacky Slintu, bez displeje, uložených profilů a spojení s ISDS.
use super::*;
use slint::platform::{
    software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    Platform, WindowAdapter,
};
use slint::Model;
use std::rc::Rc;

struct Headless;
impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
    }
}

fn fixture() -> (SchrankaApp, Shared) {
    thread_local! {
        static INIT: () = slint::platform::set_platform(Box::new(Headless)).unwrap();
    }
    INIT.with(|_| {});
    let app = SchrankaApp::new().unwrap();
    let st = Shared::default();
    bind_handlers(&app, &st);
    (app, st)
}

#[path = "regression_p2.rs"]
mod p2;

#[test]
fn logout_clears_profile_and_suggestions() {
    let (a, s) = fixture();
    s.lock().unwrap().contacts.push(ops::Found {
        name: "Prvni".into(),
        id: "abc1234".into(),
        ..Default::default()
    });
    s.lock().unwrap().offline = Some((Default::default(), None));
    a.set_n_scope(3);
    a.set_n_personal(true);
    a.invoke_query_changed("pr".into());
    assert_eq!(a.get_n_results().row_count(), 1);
    a.invoke_logout();
    assert_eq!(a.get_n_results().row_count(), 0);
    a.invoke_query_changed("pr".into());
    assert_eq!(a.get_n_results().row_count(), 0);
    assert!(!a.get_n_personal());
    assert_eq!(a.get_n_scope(), 0);
    assert!(s.lock().unwrap().offline.is_none());
}

#[test]
fn query_is_not_a_recipient() {
    let (a, s) = fixture();
    for q in ["1234567", "abc1234", "kancelar"] {
        a.set_n_query(q.into());
        a.invoke_query_changed(q.into());
        show_results(&a, &s, vec![], "ISDS", "Nic".into());
        assert!(a.get_n_recipient().is_empty());
    }
}

#[test]
fn forward_requires_permission_to_replace_draft() {
    let (a, s) = fixture();
    a.set_logged_in(true);
    a.set_page(3);
    a.set_n_subject("Koncept".into());
    s.lock().unwrap().outgoing.push(Attachment {
        name: "puvodni.pdf".into(),
        mime: "application/pdf".into(),
        content: vec![7],
    });
    s.lock().unwrap().detail = Some(("1".into(), Direction::Received, vec![]));
    s.lock().unwrap().zfo = Some(("1".into(), vec![1]));
    a.invoke_forward();
    assert_eq!(a.get_page(), 7);
    assert!(!a.get_busy());
    assert_eq!(a.get_n_subject(), "Koncept");
    assert_eq!(s.lock().unwrap().outgoing[0].content, [7]);
    a.set_n_subject("".into());
    assert!(has_draft(&a, &s));
    s.lock().unwrap().outgoing.clear();
    assert!(!has_draft(&a, &s));
}

#[test]
fn busy_rejects_second_job() {
    let (a, _) = fixture();
    a.set_busy(true);
    a.set_status("A".into());
    work(&a.as_weak(), "B", || Ok(()), |_, _| {});
    assert_eq!(a.get_status(), "A");
}

#[test]
fn offline_without_profile_does_not_claim_received() {
    let (a, s) = fixture();
    let data = zfo::fake::fake_zfo(b"<dmReturnedMessage><dmDm><dmID>1</dmID><dbIDSender>abc1234</dbIDSender></dmDm></dmReturnedMessage>");
    open_zfo_bytes(&a, &s, "ODZ_1.zfo", data, 0).unwrap();
    assert!(!a.get_d_received());
    assert_eq!(
        s.lock().unwrap().detail.as_ref().unwrap().1,
        Direction::Unknown
    );
    s.lock().unwrap().own_box = "abc1234".into();
    let data = signed(&s, "1", Direction::Unknown).unwrap();
    open_zfo_bytes(&a, &s, "DZ_prejmenovano.zfo", data, 2).unwrap();
    assert_eq!(s.lock().unwrap().detail.as_ref().unwrap().1.prefix(), "ODZ");
    assert!(offline_delivery_pdf(&s)
        .unwrap()
        .unwrap()
        .starts_with(b"%PDF"));
}

#[test]
fn explicit_id_and_pick_are_invalidated_on_edit() {
    let (a, s) = fixture();
    for q in ["1234567", "abc1234"] {
        a.set_n_query(q.into());
        a.invoke_query_changed(q.into());
        a.invoke_use_id();
        assert_eq!(a.get_n_recipient(), if q == "1234567" { "" } else { q });
    }
    a.invoke_query_changed("".into());
    assert!(a.get_n_recipient().is_empty());
    let mut f = ops::Found {
        name: "Kontakt".into(),
        id: "xyz5678".into(),
        send_options: "NONE".into(),
        ..Default::default()
    };
    show_results(&a, &s, vec![f.clone()], "ISDS", String::new());
    a.invoke_pick_box(0);
    assert!(a.get_n_recipient().is_empty());
    f.send_options = "ALL".into();
    show_results(&a, &s, vec![f], "ISDS", String::new());
    a.invoke_pick_box(0);
    assert_eq!(a.get_n_recipient(), "xyz5678");
    a.invoke_query_changed("nový".into());
    assert!(a.get_n_recipient().is_empty());
    assert!(a.get_n_recipient_name().is_empty());
}

#[test]
fn stale_completion_cannot_replace_new_detail_or_clear_busy() {
    let (a, s) = fixture();
    let old = a.get_work_id();
    reset_box(&a, &s);
    a.set_busy(true);
    a.set_status("B".into());
    complete_work(&a, old, Ok(()), |_, _| panic!("stará úloha"));
    complete_work(&a, old, Err("A".into()), |_, _: ()| unreachable!());
    assert_eq!(a.get_status(), "B");
    assert!(a.get_error().is_empty());
    assert!(a.get_busy());
    complete_work(&a, a.get_work_id(), Ok(()), |a, _| {
        a.set_d_subject("B".into())
    });
    assert!(!a.get_busy());
    assert_eq!(a.get_d_subject(), "B");
}
