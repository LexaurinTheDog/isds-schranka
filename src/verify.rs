//! Ověření přihlášení do ISDS přímo v průvodci, bez Pythonu a bez spouštění dalších programů.
//!
//! Volá jen GetOwnerInfoFromLogin a GetUserInfoFromLogin (služba DsManage). Podle dokumentace webových služeb
//! ISDS tyto operace nezpůsobují doručení; doručení u aplikací třetích stran způsobí až stažení seznamu
//! došlých zpráv (Provozní řád ISDS, kap. II.4). Postup Mobilního klíče odpovídá src/isds_core/mobile_key.py.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::Engine;
use zeroize::Zeroizing;

const NS: &str = "http://isds.czechpoint.cz/v20";
const SOAP_NS: &str = "http://schemas.xmlsoap.org/soap/envelope/";
const MAX_BODY: u64 = 1 << 20;
pub const MOBILE_KEY_TIMEOUT: Duration = Duration::from_secs(120);

// userPrivils bit mask (src/isds_core/models.py)
pub const PRIVIL_READ_NON_PERSONAL: u32 = 1;
pub const PRIVIL_READ_ALL: u32 = 2;
pub const PRIVIL_CREATE_DM: u32 = 4;
pub const PRIVIL_VIEW_INFO: u32 = 8;
pub const PRIVIL_SEARCH_DB: u32 = 16;

#[derive(Debug, Clone, PartialEq)]
pub enum VerifyError {
    /// ISDS odmítl jméno, heslo nebo komunikační kód.
    Rejected(String),
    /// Síť, TLS, odstávka ISDS: údaje mohou být v pořádku.
    Unavailable(String),
    /// Mobilní klíč nebyl potvrzen včas nebo ho uživatel zamítl.
    NotConfirmed(String),
    Cancelled,
}

impl VerifyError {
    pub fn message(&self) -> String {
        match self {
            VerifyError::Rejected(m) | VerifyError::Unavailable(m) | VerifyError::NotConfirmed(m) => m.clone(),
            VerifyError::Cancelled => "Ověření bylo zrušeno.".into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Account {
    pub box_id: String,
    pub box_name: String,
    pub user_type: String,
    pub privileges: u32,
}

impl Account {
    pub fn can_read_received(&self) -> bool {
        self.privileges & (PRIVIL_READ_NON_PERSONAL | PRIVIL_READ_ALL) != 0
    }
    pub fn can_send(&self) -> bool {
        self.privileges & PRIVIL_CREATE_DM != 0
    }
    pub fn can_view_lists(&self) -> bool {
        self.privileges & PRIVIL_VIEW_INFO != 0
    }
    pub fn can_search(&self) -> bool {
        self.privileges & PRIVIL_SEARCH_DB != 0
    }
}

fn hosts(test: bool) -> (&'static str, &'static str) {
    if test {
        ("https://ws1.czebox.cz", "https://www.czebox.cz")
    } else {
        ("https://ws1.mojedatovaschranka.cz", "https://www.mojedatovaschranka.cz")
    }
}

#[allow(deprecated)] // ring provider: ISDS servers do not offer post-quantum key exchange anyway
#[allow(dead_code)]
fn agent() -> ureq::Agent {
    agent_with(30)
}

#[allow(deprecated)]
fn agent_with(secs: u64) -> ureq::Agent {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(secs)))
        .user_agent(concat!("isds-schranka/", env!("CARGO_PKG_VERSION"), " (+https://github.com/LexaurinTheDog/isds-schranka)"))
        .build()
        .new_agent()
}

fn basic(username: &str, secret: &str) -> Zeroizing<String> {
    let raw = Zeroizing::new(format!("{username}:{secret}"));
    Zeroizing::new(format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(raw.as_bytes())))
}

fn net(e: ureq::Error) -> VerifyError {
    VerifyError::Unavailable(format!("Spojení s ISDS selhalo ({e}). Zkontrolujte připojení k internetu a zkuste to později."))
}

fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Text of the first element with the given local name (namespace prefix ignored); unescapes basic entities.
fn tag(xml: &str, local: &str) -> Option<String> {
    let mut rest = xml;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        let end = rest.find(['>', ' ', '/'])?;
        let name = &rest[..end];
        let bare = name.rsplit(':').next().unwrap_or(name);
        if bare == local && !name.starts_with('/') {
            let gt = rest.find('>')?;
            if rest[..gt].ends_with('/') {
                return Some(String::new());
            }
            let body = &rest[gt + 1..];
            let close = body.find("</")?;
            let v = body[..close].trim();
            return Some(
                v.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"),
            );
        }
    }
    None
}

/// Value of the Set-Cookie with the given name.
fn cookie(resp: &ureq::http::Response<ureq::Body>, name: &str) -> Option<String> {
    resp.headers().get_all("set-cookie").iter().filter_map(|v| v.to_str().ok()).find_map(|v| {
        let pair = v.split(';').next()?.trim();
        let (k, val) = pair.split_once('=')?;
        (k == name && !val.is_empty()).then(|| val.to_string())
    })
}

fn soap(agent: &ureq::Agent, url: &str, auth: &[(&str, &str)], operation: &str) -> Result<String, VerifyError> {
    call(agent, url, auth, operation, "<v20:dbDummy/>", MAX_BODY, &["0000"]).map(|(b, _)| b)
}

/// One SOAP call. Returns the body and the ISDS status code (dmStatusCode or dbStatusCode).
pub(crate) fn call(
    agent: &ureq::Agent,
    url: &str,
    auth: &[(&str, &str)],
    operation: &str,
    body_xml: &str,
    limit: u64,
    ok: &[&str],
) -> Result<(String, String), VerifyError> {
    let envelope = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><soapenv:Envelope xmlns:soapenv=\"{SOAP_NS}\" xmlns:v20=\"{NS}\">\
         <soapenv:Header/><soapenv:Body><v20:{operation}>{body_xml}</v20:{operation}></soapenv:Body></soapenv:Envelope>"
    );
    let mut req = agent.post(url).header("Content-Type", "text/xml; charset=utf-8");
    for (k, v) in auth {
        req = req.header(*k, *v);
    }
    let mut resp = req.send(envelope.as_bytes()).map_err(net)?;
    let status = resp.status().as_u16();
    if status == 401 || (300..400).contains(&status) {
        return Err(VerifyError::Rejected(
            "ISDS přihlášení odmítl. Zkontrolujte přihlašovací jméno a heslo, případně zda heslo nevypršelo.".into(),
        ));
    }
    if status != 200 {
        return Err(VerifyError::Unavailable(format!("ISDS odpověděl chybou HTTP {status}. Zkuste to později.")));
    }
    let body = resp.body_mut().with_config().limit(limit).read_to_string().map_err(net)?;
    if body.contains("<!DOCTYPE") || body.contains("<!ENTITY") {
        return Err(VerifyError::Unavailable("ISDS vrátil neplatnou odpověď.".into()));
    }
    let code = tag(&body, "dmStatusCode").or_else(|| tag(&body, "dbStatusCode")).unwrap_or_default();
    if !ok.contains(&code.as_str()) {
        let msg = tag(&body, "dmStatusMessage").or_else(|| tag(&body, "dbStatusMessage")).unwrap_or_default();
        return Err(if code == "0001" || msg.to_lowercase().contains("authentic") {
            VerifyError::Rejected(format!("ISDS přihlášení odmítl: {msg}"))
        } else {
            VerifyError::Unavailable(format!("ISDS vrátil chybu {code}: {msg}"))
        });
    }
    Ok((body, code))
}

fn account(agent: &ureq::Agent, base: &str, auth: &[(&str, &str)]) -> Result<Account, VerifyError> {
    let url = format!("{base}/DS/DsManage");
    let owner = soap(agent, &url, auth, "GetOwnerInfoFromLogin")?;
    let user = soap(agent, &url, auth, "GetUserInfoFromLogin")?;
    let raw = tag(&user, "userPrivils").unwrap_or_default();
    let privileges = if !raw.is_empty() && raw.len() <= 10 && raw.bytes().all(|b| b.is_ascii_digit()) {
        raw.parse::<u64>().ok().filter(|v| *v <= u32::MAX as u64).map(|v| v as u32)
    } else {
        None
    }
    .ok_or_else(|| VerifyError::Unavailable("ISDS nevrátil platná oprávnění přihlášeného uživatele.".into()))?;
    let firm = tag(&owner, "firmName").filter(|s| !s.is_empty());
    let person = [tag(&owner, "pnFirstName"), tag(&owner, "pnLastName")]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    Ok(Account {
        box_id: tag(&owner, "dbID").unwrap_or_default(),
        box_name: firm.unwrap_or(person),
        user_type: tag(&user, "userType").unwrap_or_default(),
        privileges,
    })
}

/// Přihlášená relace pro další operace (samostatná aplikace isds-schranka).
pub struct Session {
    agent: ureq::Agent,
    base: String,
    header: (&'static str, Zeroizing<String>),
    logout: Option<String>,
}

impl Session {
    /// Heslo: každý požadavek nese Basic auth (nic se neposílá, dokud není volána operace).
    pub fn password(username: &str, password: &str, test: bool) -> Session {
        let (ws, _) = hosts(test);
        Session { agent: agent_with(600), base: ws.into(), header: ("Authorization", basic(username, password)), logout: None }
    }

    /// Mobilní klíč: potvrzení v telefonu, pak relace s cookie (platí 30 minut od posledního použití).
    pub fn mobile_key(
        username: &str,
        code: &str,
        test: bool,
        cancel: &AtomicBool,
        on_waiting: impl FnOnce(),
    ) -> Result<Session, VerifyError> {
        let (_, portal) = hosts(test);
        let agent = agent_with(600);
        let cookie = mobile_key_cookie(&agent, portal, username, code, cancel, on_waiting)?;
        let logout = format!("{portal}/as/processLogout?uri={}", pct(&format!("{portal}/apps/DS/dz")));
        Ok(Session { agent, base: format!("{portal}/apps"), header: ("Cookie", cookie), logout: Some(logout) })
    }

    pub fn account(&self) -> Result<Account, VerifyError> {
        account(&self.agent, &self.base, &[(self.header.0, self.header.1.as_str())])
    }

    /// SOAP operace na službě `path` (/DS/dz, /DS/dx, /DS/df, /DS/DsManage).
    #[allow(dead_code)]
    pub fn call(&self, path: &str, operation: &str, body_xml: &str, limit: u64, ok: &[&str]) -> Result<(String, String), VerifyError> {
        let url = format!("{}{path}", self.base);
        call(&self.agent, &url, &[(self.header.0, self.header.1.as_str())], operation, body_xml, limit, ok)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(url) = &self.logout {
            let _ = self.agent.get(url).header(self.header.0, self.header.1.as_str()).call();
        }
    }
}

/// Ověření jménem a heslem (Basic auth na ws1.*).
pub fn password(username: &str, password: &str, test: bool) -> Result<Account, VerifyError> {
    Session::password(username, password, test).account()
}

/// Ověření Mobilním klíčem. `on_waiting` se zavolá, jakmile ISDS odeslal notifikaci do telefonu.
pub fn mobile_key(
    username: &str,
    code: &str,
    test: bool,
    cancel: &AtomicBool,
    on_waiting: impl FnOnce(),
) -> Result<Account, VerifyError> {
    let session = Session::mobile_key(username, code, test, cancel, on_waiting)?;
    session.account() // Drop odhlásí relaci
}

fn mobile_key_cookie(
    agent: &ureq::Agent,
    portal: &str,
    username: &str,
    code: &str,
    cancel: &AtomicBool,
    on_waiting: impl FnOnce(),
) -> Result<Zeroizing<String>, VerifyError> {
    let auth = basic(username, code);
    let login_url = format!(
        "{portal}/as/processLogin?type=mep-ws&applicationName=isds-schranka&uri={}",
        pct(&format!("{portal}/apps/DS/dz"))
    );
    let r = agent.post(&login_url).header("Authorization", auth.as_str()).send_empty().map_err(net)?;
    if r.status().as_u16() == 401 {
        return Err(VerifyError::Rejected("Mobilní klíč: neplatné přihlašovací jméno nebo komunikační kód.".into()));
    }
    let s_cookie = match (r.status().as_u16(), cookie(&r, "S-COOKIE")) {
        (302 | 303, Some(c)) => Zeroizing::new(c),
        (st, _) => return Err(VerifyError::Unavailable(format!("Mobilní klíč: ISDS nezahájil přihlášení (HTTP {st})."))),
    };
    on_waiting();
    let jar = Zeroizing::new(format!("S-COOKIE={}", s_cookie.as_str()));
    let deadline = Instant::now() + MOBILE_KEY_TIMEOUT;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(VerifyError::Cancelled);
        }
        let state_url = format!("{portal}/as/mepWsStateUpdate");
        let mut s = agent.get(&state_url).header("Cookie", jar.as_str()).call().map_err(net)?;
        if s.status().as_u16() == 405 {
            s = agent.post(&state_url).header("Cookie", jar.as_str()).send_empty().map_err(net)?;
        }
        let st = s.status().as_u16();
        let text = s.body_mut().with_config().limit(1024).read_to_string().unwrap_or_default();
        match text.trim().trim_matches('"') {
            "2" => break,
            "3" => return Err(VerifyError::NotConfirmed("Požadavek na přihlášení vypršel. Zkuste to znovu.".into())),
            "-1" => return Err(VerifyError::NotConfirmed("ISDS požadavek nerozpoznal. Zkuste přihlášení znovu.".into())),
            _ if st >= 400 => return Err(VerifyError::Unavailable(format!("ISDS odpověděl chybou HTTP {st}."))),
            "0" | "1" | "" => {}
            _ => return Err(VerifyError::Unavailable("ISDS vrátil neočekávaný stav přihlášení.".into())),
        }
        if Instant::now() >= deadline {
            return Err(VerifyError::NotConfirmed("Přihlášení nebylo v telefonu potvrzeno včas.".into()));
        }
        for _ in 0..10 {
            if cancel.load(Ordering::Relaxed) {
                return Err(VerifyError::Cancelled);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let r = agent
        .post(&login_url)
        .header("Authorization", auth.as_str())
        .header("Cookie", jar.as_str())
        .send_empty()
        .map_err(net)?;
    let session = cookie(&r, "IPCZ-X-COOKIE")
        .map(Zeroizing::new)
        .ok_or_else(|| VerifyError::Unavailable("ISDS po potvrzení nevrátil přihlašovací relaci.".into()))?;
    Ok(Zeroizing::new(format!("IPCZ-X-COOKIE={}", session.as_str())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_ignores_prefix_and_unescapes() {
        let xml = "<p:Body><q:dbUserInfo><q:userType>PRIMARY_USER</q:userType><q:userPrivils>28</q:userPrivils>\
                   </q:dbUserInfo><firmName>A &amp; B</firmName><dbIDX>x</dbIDX><dbID>abc1234</dbID></p:Body>";
        assert_eq!(tag(xml, "userPrivils").as_deref(), Some("28"));
        assert_eq!(tag(xml, "firmName").as_deref(), Some("A & B"));
        assert_eq!(tag(xml, "dbID").as_deref(), Some("abc1234"));
        assert_eq!(tag(xml, "missing"), None);
    }

    #[test]
    fn privileges() {
        let a = Account { box_id: String::new(), box_name: String::new(), user_type: String::new(), privileges: 28 };
        assert!(a.can_send() && a.can_view_lists() && a.can_search() && !a.can_read_received());
    }

    #[test]
    fn percent_encoding() {
        assert_eq!(pct("https://x.cz/a b"), "https%3A%2F%2Fx.cz%2Fa%20b");
    }
}

#[cfg(test)]
mod live {
    //! Network tests against the public test environment with random, non-existent credentials; run with --ignored.

    fn random() -> String {
        let mut b = [0u8; 12];
        getrandom::getrandom(&mut b).expect("random");
        format!("t{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
    }

    #[test]
    #[ignore]
    fn czebox_rejects_unknown_password_login() {
        let r = super::password(&random(), &random(), true);
        assert!(matches!(r, Err(super::VerifyError::Rejected(_))));
    }

    #[test]
    #[ignore]
    fn czebox_rejects_unknown_mobile_key_login() {
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let r = super::mobile_key(&random(), &random(), true, &cancel, || {});
        assert!(matches!(r, Err(super::VerifyError::Rejected(_)) | Err(super::VerifyError::Unavailable(_))));
    }
}
