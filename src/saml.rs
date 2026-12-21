//! Signing in with SAML 2.0, with us as the service provider (SP) and another service as the identity
//! provider (IdP), such as Okta, Microsoft Entra ID, Google Workspace, Keycloak or Shibboleth.
//!
//! - `metadata(xml)` reads what an IdP publishes about itself. `manual(entity, sso, certs)` builds the same
//!   `Idp` from what an admin pastes instead: its entity ID, sign-in address and PEM certificate(s).
//! - `request(sp_entity, acs, idp, id, now)` writes the AuthnRequest. The caller sends it base64-encoded in a
//!   form that the browser posts to `idp.sso` (the HTTP-POST binding), and keeps `id` for the answer.
//! - `verify(saml_response, idp, expect)` checks the SAMLResponse that the browser posts back to `acs` and
//!   says who signed in. The caller should remember `Who::assertion_id` until `Who::not_on_or_after`, and
//!   refuse it a second time, and use each request ID only once.
//!
//! Only answers to our own requests are taken, never ones the IdP starts by itself, since those can't be
//! tied to the browser that receives them. The XML parser, canonical XML, base64 and DER reading are all
//! here, so this needs nothing but std and ring. They read only what SAML needs, and refuse the rest.

use ring::{digest, signature::{self, UnparsedPublicKey, VerificationAlgorithm}};

const PROTOCOL: &str = "urn:oasis:names:tc:SAML:2.0:protocol";
const ASSERTION: &str = "urn:oasis:names:tc:SAML:2.0:assertion";
const METADATA: &str = "urn:oasis:names:tc:SAML:2.0:metadata";
const DS: &str = "http://www.w3.org/2000/09/xmldsig#";
const EXC: &str = "http://www.w3.org/2001/10/xml-exc-c14n#";
const XML: &str = "http://www.w3.org/XML/1998/namespace";
const POST: &str = "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST";
const REDIRECT: &str = "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect";
const SUCCESS: &str = "urn:oasis:names:tc:SAML:2.0:status:Success";
const BEARER: &str = "urn:oasis:names:tc:SAML:2.0:cm:bearer";
const EMAIL: &str = "urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress";
const UNSPECIFIED: &str = "urn:oasis:names:tc:SAML:1.1:nameid-format:unspecified";
/// Attributes that IdPs commonly put the email address in, best first.
const EMAILS: [&str; 5] = ["email", "mail", "emailaddress", "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/emailaddress", "urn:oid:0.9.2342.19200300.100.1.3"];
/// Largest XML, after base64. Real answers are a few KB, rarely more than 50.
const LARGEST: usize = 256 * 1024;
const DEEPEST: usize = 64;
const MOST_ELEMENTS: usize = 5000;
const MOST_ATTRIBUTES: usize = 64;
/// Namespace declarations in the whole document; each lookup walks them, so many would be slow.
const MOST_DECLARATIONS: usize = 256;
/// How far apart our clock and the IdP's may be, in seconds.
const SKEW: i64 = 120;
const BAD: &str = "malformed XML";
const ENCRYPTED: &str = "encrypted assertions aren't supported; turn off assertion encryption for this app at the IdP";
const SHA1: &str = "the IdP signs with SHA-1, which isn't safe; set it to SHA-256 at the IdP";

/// An identity provider. It can be read from metadata, or filled in by hand.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Idp {
    /// Its entity ID, which is the Issuer of its answers.
    pub entity: String,
    /// Where the browser goes to sign in.
    pub sso: String,
    /// Whether `sso` takes the HTTP-POST binding; if not, only HTTP-Redirect.
    pub post: bool,
    /// Its signing certificates as DER. Only these are trusted, never keys inside an answer.
    pub certs: Vec<Vec<u8>>,
}

/// What an answer must match.
pub struct Expect<'a> {
    pub sp_entity: &'a str,
    /// Our Assertion Consumer Service URL, where the browser posts the answer.
    pub acs: &'a str,
    /// The ID of the request we sent.
    pub request_id: &'a str,
    /// Unix seconds.
    pub now: i64,
}

/// Who signed in.
#[derive(Debug, PartialEq)]
pub struct Who {
    pub name_id: String,
    pub name_id_format: String,
    /// From the NameID if it is an email address, else from an attribute such as `mail`.
    pub email: Option<String>,
    pub assertion_id: String,
    /// Unix seconds until which this assertion could be accepted, so how long to remember its ID.
    pub not_on_or_after: i64,
}

/// Reads IdP metadata: one EntityDescriptor, or an EntitiesDescriptor with exactly one IdP in it.
pub fn metadata(xml: &str) -> Result<Idp, String> {
    let d = parse(xml)?;
    if !d.is(0, METADATA, "EntityDescriptor") && !d.is(0, METADATA, "EntitiesDescriptor") { return Err("this isn't SAML metadata".into()) }
    let idps: Vec<usize> = d.all(METADATA, "IDPSSODescriptor").collect();
    let i = match idps[..] { [i] => i, [] => return Err("the metadata has no identity provider".into()), _ => return Err("the metadata has more than one identity provider; use the metadata of one".into()) };
    let e = d.el(i).parent.filter(|&p| d.is(p, METADATA, "EntityDescriptor")).ok_or(BAD)?;
    let services: Vec<(&str, &str)> = d.find(i, METADATA, "SingleSignOnService").filter_map(|s| Some((d.attr(s, "Binding")?, d.attr(s, "Location")?))).collect();
    let pick = |b: &str| services.iter().find(|s| s.0 == b).map(|s| s.1);
    let (sso, post) = pick(POST).map(|l| (l, true)).or_else(|| pick(REDIRECT).map(|l| (l, false))).ok_or("the metadata has no sign-in address for HTTP-POST or HTTP-Redirect")?;
    let mut certs = vec![];
    for k in d.find(i, METADATA, "KeyDescriptor").filter(|&k| matches!(d.attr(k, "use"), None | Some("signing"))) {
        for x in d.find(k, DS, "KeyInfo").flat_map(|i| d.find(i, DS, "X509Data")).flat_map(|x| d.find(x, DS, "X509Certificate")) {
            if let Some(c) = base64(&d.text(x)).filter(|c| key(c).is_some() && !certs.contains(c)) { certs.push(c) }
        }
    }
    if certs.is_empty() { return Err("the metadata has no usable signing certificate (RSA of 2048 bits or more, or EC P-256 or P-384)".into()) }
    idp(d.attr(e, "entityID").unwrap_or(""), sso, post, certs)
}

/// What an admin pastes instead of metadata. `certs` holds PEM certificates, or one in plain base64.
/// The sign-in address is taken to accept HTTP-POST, which nearly all IdPs do.
pub fn manual(entity: &str, sso: &str, certs: &str) -> Result<Idp, String> {
    let blocks: Vec<&str> = if certs.contains("-----BEGIN") { certs.split("-----BEGIN CERTIFICATE-----").skip(1).map(|b| b.split("-----END").next().unwrap_or("")).collect() } else { vec![certs] };
    if blocks.is_empty() { return Err("paste the certificate, which begins with -----BEGIN CERTIFICATE-----".into()) }
    let mut list = vec![];
    for b in blocks { list.push(base64(b).filter(|c| key(c).is_some()).ok_or("the certificate is unreadable or has an unsupported key (RSA of 2048 bits or more, or EC P-256 or P-384)")?) }
    idp(entity, sso, true, list)
}

fn idp(entity: &str, sso: &str, post: bool, certs: Vec<Vec<u8>>) -> Result<Idp, String> {
    let (entity, sso) = (entity.trim(), sso.trim());
    if entity.is_empty() || entity.len() > 1024 { return Err("the IdP entity ID is missing or too long".into()) }
    // It ends up as the target of a form, so nothing like javascript: may get there.
    let web = (sso.starts_with("https://") || sso.starts_with("http://")) && sso.len() <= 2048 && !sso.chars().any(|c| c.is_whitespace() || c.is_control() || "\"'<>".contains(c));
    if !web { return Err("the IdP sign-in address must be an http(s) URL".into()) }
    Ok(Idp { entity: entity.into(), sso: sso.into(), post, certs })
}

/// The AuthnRequest, for the HTTP-POST binding. `id` must begin with a letter or `_`, such as `_` and
/// random hex, and be kept to check the answer. `now` is in Unix seconds.
pub fn request(sp_entity: &str, acs: &str, idp: &Idp, id: &str, now: i64) -> String {
    format!(r#"<samlp:AuthnRequest xmlns:samlp="{PROTOCOL}" xmlns:saml="{ASSERTION}" ID="{}" Version="2.0" IssueInstant="{}" Destination="{}" AssertionConsumerServiceURL="{}" ProtocolBinding="{POST}"><saml:Issuer>{}</saml:Issuer><samlp:NameIDPolicy Format="{UNSPECIFIED}" AllowCreate="true"/></samlp:AuthnRequest>"#,
        escape(id), stamp(now), escape(&idp.sso), escape(acs), escape(sp_entity))
}

/// Checks the base64 SAMLResponse that the browser posted, and says who signed in.
pub fn verify(saml_response: &str, idp: &Idp, x: &Expect) -> Result<Who, String> {
    if x.request_id.is_empty() || x.acs.is_empty() || x.sp_entity.is_empty() { return Err("there is no sign-in request to answer".into()) }
    if saml_response.len() > LARGEST * 3 / 2 { return Err("the SAML response is too large".into()) }
    let raw = base64(saml_response).ok_or("the SAML response isn't base64")?;
    let d = parse(std::str::from_utf8(&raw).map_err(|_| "the SAML response isn't UTF-8")?)?;
    let r = 0;
    if !d.is(r, PROTOCOL, "Response") { return Err("this isn't a SAML response".into()) }
    if d.all(ASSERTION, "EncryptedAssertion").next().is_some() { return Err(ENCRYPTED.into()) }
    // A refused sign-in has no assertion, so this comes first. The message is only reported.
    status(&d, r)?;

    // Against signature wrapping: there is exactly one assertion, in its usual place, and each signature
    // covers its own parent, which is either the response or that assertion. So whatever is read below
    // is what was signed.
    let a = match d.all(ASSERTION, "Assertion").collect::<Vec<_>>()[..] { [a] => a, [] => return Err("the response has no assertion".into()), _ => return Err("the response has more than one assertion".into()) };
    if d.el(a).parent != Some(r) { return Err("the assertion isn't directly inside the response".into()) }
    let mut ids: Vec<&str> = d.0.iter().flat_map(|e| &e.attrs).filter(|t| t.ns.is_empty() && matches!(t.local.as_str(), "ID" | "Id" | "id")).map(|t| t.value.as_str()).collect();
    ids.sort_unstable();
    if ids.windows(2).any(|w| w.first() == w.last()) { return Err("the response has the same ID twice".into()) }
    if d.all(DS, "Signature").any(|s| d.el(s).parent != Some(r) && d.el(s).parent != Some(a)) { return Err("the response has a signature in an unexpected place".into()) }
    let signature_of = |e| match d.find(e, DS, "Signature").collect::<Vec<_>>()[..] { [] => Ok(None), [s] => Ok(Some(s)), _ => Err("an element has more than one signature".to_owned()) };
    let (rs, sa) = (signature_of(r)?, signature_of(a)?);
    if rs.is_none() && sa.is_none() { return Err("neither the response nor the assertion is signed".into()) }
    if idp.certs.is_empty() { return Err("no IdP certificate is set up".into()) }
    if let Some(s) = rs { check(&d, r, s, &idp.certs).map_err(|e| format!("response signature: {e}"))? }
    if let Some(s) = sa { check(&d, a, s, &idp.certs).map_err(|e| format!("assertion signature: {e}"))? }

    // The response itself may be unsigned, but where it says something, it must fit too.
    if let Some(i) = d.find(r, ASSERTION, "Issuer").next() { if d.text(i).trim() != idp.entity { return Err(format!("the response comes from {}, not from the IdP {}", shown(&d.text(i)), shown(&idp.entity))) } }
    if let Some(t) = d.attr(r, "Destination") { if t != x.acs { return Err(format!("the response is meant for {}, not for {}", shown(t), shown(x.acs))) } }
    if d.attr(r, "InResponseTo").is_some_and(|t| t != x.request_id) { return Err("the response answers another sign-in request".into()) }

    let assertion_id = d.attr(a, "ID").filter(|i| !i.is_empty()).ok_or("the assertion has no ID")?;
    if d.attr(a, "Version") != Some("2.0") { return Err("the assertion isn't SAML 2.0".into()) }
    let issuer = d.text(d.one(a, ASSERTION, "Issuer")?);
    if issuer.trim() != idp.entity { return Err(format!("the assertion comes from {}, not from the IdP {}", shown(&issuer), shown(&idp.entity))) }
    if d.find(a, ASSERTION, "AuthnStatement").next().is_none() { return Err("the assertion has no AuthnStatement".into()) }
    let subject = d.one(a, ASSERTION, "Subject")?;
    if d.find(subject, ASSERTION, "EncryptedID").next().is_some() { return Err("encrypted NameIDs aren't supported; turn off NameID encryption for this app at the IdP".into()) }
    let n = d.one(subject, ASSERTION, "NameID")?;
    if d.kids(n).next().is_some() { return Err("the NameID has elements in it".into()) }
    // All of its text, so a comment can't cut it short.
    let name_id = d.text(n).trim().to_owned();
    if name_id.is_empty() { return Err("the NameID is empty".into()) }
    let mut why = "the assertion has no bearer subject confirmation".to_owned();
    let mut until = None;
    for c in d.find(subject, ASSERTION, "SubjectConfirmation").filter(|&c| d.attr(c, "Method") == Some(BEARER)) {
        match confirm(&d, c, x) { Ok(t) => { until = Some(t); break } Err(e) => why = e }
    }
    let mut until = until.ok_or(why)?;
    let c = d.one(a, ASSERTION, "Conditions")?;
    if let Some(t) = d.attr(c, "NotBefore") { if time(t)? > x.now.saturating_add(SKEW) { return Err("the assertion isn't valid yet; check the clocks of both servers".into()) } }
    if let Some(t) = d.attr(c, "NotOnOrAfter") {
        let t = time(t)?;
        if t <= x.now.saturating_sub(SKEW) { return Err("the assertion has expired".into()) }
        until = until.min(t.saturating_add(SKEW));
    }
    let mut audiences = 0;
    for k in d.kids(c) {
        if d.is(k, ASSERTION, "AudienceRestriction") {
            audiences += 1;
            if !d.find(k, ASSERTION, "Audience").any(|u| d.text(u).trim() == x.sp_entity) { return Err(format!("the assertion is for {}, not for {}", shown(&d.find(k, ASSERTION, "Audience").next().map(|u| d.text(u)).unwrap_or_default()), shown(x.sp_entity))) }
        } else if !d.is(k, ASSERTION, "OneTimeUse") && !d.is(k, ASSERTION, "ProxyRestriction") {
            return Err("the assertion has a condition this server doesn't understand".into());
        }
    }
    if audiences == 0 { return Err("the assertion has no audience restriction".into()) }
    let format = d.attr(n, "Format").unwrap_or(UNSPECIFIED);
    let email = if format == EMAIL { email(&name_id) } else { None }.or_else(|| {
        let values = || d.find(a, ASSERTION, "AttributeStatement").flat_map(|s| d.find(s, ASSERTION, "Attribute"));
        EMAILS.iter().find_map(|w| values().filter(|&t| d.attr(t, "Name").is_some_and(|n| n.eq_ignore_ascii_case(w))).flat_map(|t| d.find(t, ASSERTION, "AttributeValue")).find_map(|v| email(&d.text(v))))
    });
    Ok(Who { name_id, name_id_format: format.into(), email, assertion_id: assertion_id.into(), not_on_or_after: until })
}

fn status(d: &Doc, r: usize) -> Result<(), String> {
    let s = d.one(r, PROTOCOL, "Status")?;
    let c = d.one(s, PROTOCOL, "StatusCode")?;
    let v = d.attr(c, "Value").unwrap_or("");
    if v == SUCCESS { return Ok(()) }
    let last = |v: &str| shown(v.rsplit(':').next().unwrap_or(v));
    let sub = d.find(c, PROTOCOL, "StatusCode").next().and_then(|s| d.attr(s, "Value")).map_or(String::new(), |v| format!(" / {}", last(v)));
    let message = d.find(s, PROTOCOL, "StatusMessage").next().map_or(String::new(), |m| format!(": {}", shown(d.text(m).trim())));
    Err(format!("the IdP refused the sign-in: {}{sub}{message}", last(v)))
}

/// Checks one bearer SubjectConfirmation, and gives until when it holds.
fn confirm(d: &Doc, c: usize, x: &Expect) -> Result<i64, String> {
    let s = d.one(c, ASSERTION, "SubjectConfirmationData")?;
    let recipient = d.attr(s, "Recipient").unwrap_or("");
    if recipient != x.acs { return Err(format!("the assertion is meant for {}, not for {}", shown(recipient), shown(x.acs))) }
    if d.attr(s, "InResponseTo") != Some(x.request_id) { return Err("the assertion doesn't answer our sign-in request".into()) }
    let until = time(d.attr(s, "NotOnOrAfter").ok_or("the subject confirmation has no NotOnOrAfter")?)?;
    if until <= x.now { return Err("the assertion has expired".into()) }
    if let Some(t) = d.attr(s, "NotBefore") { if time(t)? > x.now.saturating_add(SKEW) { return Err("the assertion isn't valid yet; check the clocks of both servers".into()) } }
    Ok(until)
}

fn email(s: &str) -> Option<String> {
    let s = s.trim();
    let fine = |b: u8| b.is_ascii_alphanumeric() || b"@.!#$%&'*+-/=?^_`{|}~".contains(&b);
    (s.len() <= 254 && s.split('@').count() == 2 && !s.starts_with('@') && !s.ends_with('@') && s.bytes().all(fine)).then(|| s.to_owned())
}

/// For error messages, which go into the log.
fn shown(s: &str) -> String { s.chars().filter(|c| !c.is_control()).take(100).collect() }

fn escape(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;") }

// Signatures

const ENVELOPED: &str = "http://www.w3.org/2000/09/xmldsig#enveloped-signature";

#[derive(Clone, Copy)]
enum Kind { Rsa, P256, P384 }

/// Checks the XML signature `s` of element `e`, with one of the IdP certificates.
fn check(d: &Doc, e: usize, s: usize, certs: &[Vec<u8>]) -> Result<(), String> {
    let only = |p: usize, names: &[&str]| d.kids(p).all(|k| names.iter().any(|n| d.is(k, DS, n)));
    if !only(s, &["SignedInfo", "SignatureValue", "KeyInfo"]) { return Err("unexpected element in the signature".into()) }
    let info = d.one(s, DS, "SignedInfo")?;
    if !only(info, &["CanonicalizationMethod", "SignatureMethod", "Reference"]) { return Err("unexpected element in SignedInfo".into()) }
    let info_list = exclusive(d, d.one(info, DS, "CanonicalizationMethod")?)?;
    let method = d.one(info, DS, "SignatureMethod")?;
    let (rsa, bits) = match d.attr(method, "Algorithm").unwrap_or("") {
        "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256" => (true, 256),
        "http://www.w3.org/2001/04/xmldsig-more#rsa-sha384" => (true, 384),
        "http://www.w3.org/2001/04/xmldsig-more#rsa-sha512" => (true, 512),
        "http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha256" => (false, 256),
        "http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha384" => (false, 384),
        "http://www.w3.org/2000/09/xmldsig#rsa-sha1" | "http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha1" => return Err(SHA1.into()),
        a => return Err(format!("unsupported signature method {}", shown(a))),
    };
    if d.kids(method).next().is_some() { return Err("unexpected element in SignatureMethod".into()) }
    let r = d.one(info, DS, "Reference")?;
    if !only(r, &["Transforms", "DigestMethod", "DigestValue"]) { return Err("unexpected element in Reference".into()) }
    let id = d.attr(e, "ID").unwrap_or("");
    if id.is_empty() || d.attr(r, "URI").and_then(|u| u.strip_prefix('#')) != Some(id) { return Err("the signature is for another element".into()) }
    let [t1, t2] = d.kids(d.one(r, DS, "Transforms")?).collect::<Vec<_>>()[..] else { return Err("unsupported transforms; only enveloped-signature then exclusive canonicalization".into()) };
    if !d.is(t1, DS, "Transform") || d.attr(t1, "Algorithm") != Some(ENVELOPED) || d.kids(t1).next().is_some() || !d.is(t2, DS, "Transform") { return Err("unsupported transforms; only enveloped-signature then exclusive canonicalization".into()) }
    let list = exclusive(d, t2)?;
    let dm = d.one(r, DS, "DigestMethod")?;
    let hash = match d.attr(dm, "Algorithm").unwrap_or("") {
        "http://www.w3.org/2001/04/xmlenc#sha256" => &digest::SHA256,
        "http://www.w3.org/2001/04/xmldsig-more#sha384" => &digest::SHA384,
        "http://www.w3.org/2001/04/xmlenc#sha512" => &digest::SHA512,
        "http://www.w3.org/2000/09/xmldsig#sha1" => return Err(SHA1.into()),
        a => return Err(format!("unsupported digest {}", shown(a))),
    };
    let want = base64(&d.text(d.one(r, DS, "DigestValue")?)).ok_or("the digest isn't base64")?;
    let mut out = Vec::new();
    c14n(d, e, s, &list, &mut vec![], &mut out);
    if digest::digest(hash, &out).as_ref() != want.as_slice() { return Err("the signed content was changed (wrong digest)".into()) }
    out.clear();
    c14n(d, info, usize::MAX, &info_list, &mut vec![], &mut out);
    let value = base64(&d.text(d.one(s, DS, "SignatureValue")?)).ok_or("the signature value isn't base64")?;
    let algorithm = |k: Kind| -> Option<&'static dyn VerificationAlgorithm> {
        Some(match (rsa, bits, k) {
            (true, 256, Kind::Rsa) => &signature::RSA_PKCS1_2048_8192_SHA256,
            (true, 384, Kind::Rsa) => &signature::RSA_PKCS1_2048_8192_SHA384,
            (true, 512, Kind::Rsa) => &signature::RSA_PKCS1_2048_8192_SHA512,
            (false, 256, Kind::P256) => &signature::ECDSA_P256_SHA256_FIXED,
            (false, 384, Kind::P384) => &signature::ECDSA_P384_SHA384_FIXED,
            _ => return None,
        })
    };
    // KeyInfo in the answer is ignored: anybody can put a key there.
    let good = certs.iter().filter_map(|c| key(c)).any(|(k, b)| algorithm(k).is_some_and(|a| UnparsedPublicKey::new(a, b).verify(&out, &value).is_ok()));
    if good { Ok(()) } else { Err("the signature doesn't match the IdP certificate".into()) }
}

/// Checks that `e` names exclusive canonicalization without comments, and gives the prefixes it lists
/// to treat inclusively. `#default` stands for the default namespace, here "".
fn exclusive(d: &Doc, e: usize) -> Result<Vec<String>, String> {
    if d.attr(e, "Algorithm") != Some(EXC) { return Err(format!("unsupported canonicalization {}; only exclusive without comments", shown(d.attr(e, "Algorithm").unwrap_or("")))) }
    let mut list = vec![];
    for k in d.kids(e) {
        if !d.is(k, EXC, "InclusiveNamespaces") { return Err("unexpected element in a canonicalization method".into()) }
        list.extend(d.attr(k, "PrefixList").unwrap_or("").split_ascii_whitespace().map(|p| if p == "#default" { "" } else { p }.to_owned()));
    }
    // Each is looked up at every element, so a long list would take long.
    if list.len() > 16 { return Err("too many prefixes in InclusiveNamespaces".into()) }
    Ok(list)
}

/// Exclusive XML Canonicalization 1.0 without comments of element `e`, leaving out element `skip`, the
/// enveloped signature. `shown` holds the namespaces that the elements around have written out.
fn c14n(d: &Doc, e: usize, skip: usize, list: &[String], shown: &mut Vec<(String, String)>, out: &mut Vec<u8>) {
    // What the listed prefixes stand for, looked up once here and then kept up to date on the way down.
    let mut scope: Vec<(String, Option<String>)> = list.iter().map(|p| (p.clone(), d.lookup(e, p).map(str::to_owned))).collect();
    walk(d, e, skip, &mut scope, shown, out)
}

fn walk(d: &Doc, e: usize, skip: usize, scope: &mut Vec<(String, Option<String>)>, shown: &mut Vec<(String, String)>, out: &mut Vec<u8>) {
    if e == skip { return }
    let el = d.el(e);
    let saved = (!el.decls.is_empty()).then(|| scope.clone());
    for s in scope.iter_mut() { if let Some(v) = el.decls.iter().find(|x| x.0 == s.0) { s.1 = Some(v.1.clone()) } }
    // Namespaces that the element or its attributes use (resolved while parsing), and those listed.
    let mut want: Vec<(&str, &str)> = el.attrs.iter().filter(|a| !a.prefix.is_empty()).map(|a| (a.prefix.as_str(), a.ns.as_str()))
        .chain([(el.prefix.as_str(), el.ns.as_str())])
        .chain(scope.iter().filter_map(|(p, v)| Some((p.as_str(), v.as_deref().or(p.is_empty().then_some(""))?))))
        .filter(|w| w.0 != "xml").collect();
    want.sort_unstable();
    want.dedup_by(|a, b| a.0 == b.0);
    let mark = shown.len();
    let qname = |p: &str, l: &str| if p.is_empty() { l.to_owned() } else { format!("{p}:{l}") };
    out.push(b'<');
    out.extend(qname(&el.prefix, &el.local).as_bytes());
    for (p, v) in want {
        if shown.iter().rev().find(|s| s.0 == p).map(|s| s.1.as_str()).or(p.is_empty().then_some("")) == Some(v) { continue }
        out.extend(if p.is_empty() { " xmlns=\"".to_owned() } else { format!(" xmlns:{p}=\"") }.as_bytes());
        attribute(v, out);
        out.push(b'"');
        shown.push((p.to_owned(), v.to_owned()));
    }
    let mut attrs: Vec<&Attr> = el.attrs.iter().collect();
    attrs.sort_by(|a, b| (&a.ns, &a.local).cmp(&(&b.ns, &b.local)));
    for a in attrs {
        out.push(b' ');
        out.extend(qname(&a.prefix, &a.local).as_bytes());
        out.extend(b"=\"");
        attribute(&a.value, out);
        out.push(b'"');
    }
    out.push(b'>');
    for k in &el.kids {
        match k {
            Kid::El(k) => walk(d, *k, skip, scope, shown, out),
            Kid::Text(t) => for c in t.chars() { match c { '&' => out.extend(b"&amp;"), '<' => out.extend(b"&lt;"), '>' => out.extend(b"&gt;"), '\r' => out.extend(b"&#xD;"), c => out.extend(c.encode_utf8(&mut [0; 4]).as_bytes()) } },
        }
    }
    out.extend(b"</");
    out.extend(qname(&el.prefix, &el.local).as_bytes());
    out.push(b'>');
    shown.truncate(mark);
    if let Some(s) = saved { *scope = s }
}

fn attribute(v: &str, out: &mut Vec<u8>) {
    for c in v.chars() { match c { '&' => out.extend(b"&amp;"), '<' => out.extend(b"&lt;"), '"' => out.extend(b"&quot;"), '\t' => out.extend(b"&#x9;"), '\n' => out.extend(b"&#xA;"), '\r' => out.extend(b"&#xD;"), c => out.extend(c.encode_utf8(&mut [0; 4]).as_bytes()) } }
}

// Certificates

/// The public key in an X.509 certificate: for RSA the RSAPublicKey, for EC the point, as ring wants them.
fn key(cert: &[u8]) -> Option<(Kind, &[u8])> {
    let (0x30, c, _) = der(cert)? else { return None };
    let (0x30, mut t, _) = der(c)? else { return None };
    if t.first() == Some(&0xa0) { t = der(t)?.2 }
    // Serial number, signature algorithm, issuer, validity and subject come first.
    for _ in 0..5 { t = der(t)?.2 }
    let (0x30, spki, _) = der(t)? else { return None };
    let (0x30, algorithm, rest) = der(spki)? else { return None };
    let (0x06, oid, parameters) = der(algorithm)? else { return None };
    let (0x03, bits, _) = der(rest)? else { return None };
    let (0, k) = bits.split_first()? else { return None };
    match oid {
        // rsaEncryption, with a modulus of at least 2048 bits, which ring needs.
        [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01] => {
            let (0x30, s, _) = der(k)? else { return None };
            let (0x02, n, _) = der(s)? else { return None };
            (n.iter().skip_while(|b| **b == 0).count() >= 256).then_some((Kind::Rsa, k))
        }
        // ecPublicKey, on P-256 or P-384.
        [0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01] => match der(parameters)? {
            (0x06, [0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07], _) => Some((Kind::P256, k)),
            (0x06, [0x2b, 0x81, 0x04, 0x00, 0x22], _) => Some((Kind::P384, k)),
            _ => None,
        },
        _ => None,
    }
}

/// One DER item: its tag, what is inside, and what comes after it.
fn der(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, b) = b.split_first()?;
    let (&first, b) = b.split_first()?;
    let (n, b) = match first {
        0..=0x7f => (usize::from(first), b),
        0x81..=0x84 => { let w = usize::from(first - 0x80); (b.get(..w)?.iter().fold(0, |n, &x| n << 8 | usize::from(x)), b.get(w..)?) }
        _ => return None,
    };
    Some((tag, b.get(..n)?, b.get(n..)?))
}

/// Standard base64. Line breaks and spaces are skipped, as IdPs wrap long values.
fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut n, mut bits, mut end) = (0u32, 0, false);
    for c in s.bytes() {
        let v = match c { b'A'..=b'Z' => c - b'A', b'a'..=b'z' => c - b'a' + 26, b'0'..=b'9' => c - b'0' + 52, b'+' => 62, b'/' => 63, b'=' => { end = true; continue } b' ' | b'\t' | b'\n' | b'\r' => continue, _ => return None };
        if end { return None }
        n = (n << 6 | u32::from(v)) & 0xff_ffff;
        bits += 6;
        if bits >= 8 { bits -= 8; out.push((n >> bits) as u8) }
    }
    (bits < 6).then_some(out)
}

// Time

/// Reads an xs:dateTime such as `2026-01-01T12:00:00.123Z` into Unix seconds.
fn time(s: &str) -> Result<i64, String> { seconds(s.trim()).ok_or_else(|| format!("unreadable time {}", shown(s))) }

fn seconds(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let n = |from: usize, to: usize| { let t = b.get(from..to)?; t.iter().all(u8::is_ascii_digit).then(|| t.iter().fold(0, |n, d| n * 10 + i64::from(d - b'0'))) };
    let at = |i: usize, c: u8| b.get(i) == Some(&c);
    if !(at(4, b'-') && at(7, b'-') && at(10, b'T') && at(13, b':') && at(16, b':')) { return None }
    let (y, mo, d, h, mi, se) = (n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?, n(17, 19)?);
    let month = [31, if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(1..=12).contains(&mo) || d < 1 || d > month[(mo - 1) as usize] || h > 23 || mi > 59 || se > 60 { return None }
    let mut rest = s.get(19..)?;
    if let Some(r) = rest.strip_prefix('.') { let digits = r.bytes().take_while(u8::is_ascii_digit).count(); if digits == 0 { return None } rest = r.get(digits..)? }
    let offset = match rest.as_bytes() {
        [] | [b'Z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let o = s.len() - 6;
            let (oh, om) = (n(o + 1, o + 3)?, n(o + 4, o + 6)?);
            if oh > 14 || om > 59 { return None }
            (oh * 3600 + om * 60) * if *sign == b'-' { -1 } else { 1 }
        }
        _ => return None,
    };
    Some(days(y, mo, d) * 86400 + h * 3600 + mi * 60 + se - offset)
}

/// Days since 1970-01-01 (Howard Hinnant's days_from_civil).
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}

/// Unix seconds as `2026-01-01T12:00:00Z`.
fn stamp(t: i64) -> String {
    let (z, s) = (t.div_euclid(86400) + 719468, t.rem_euclid(86400));
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    format!("{:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", yoe + era * 400 + i64::from(m <= 2), s / 3600, s / 60 % 60, s % 60)
}

// XML

/// A whole document, kept as canonicalization needs it. Elements are in document order, the root first.
struct Doc(Vec<El>);

struct El { prefix: String, local: String, ns: String, attrs: Vec<Attr>, decls: Vec<(String, String)>, kids: Vec<Kid>, parent: Option<usize> }

struct Attr { prefix: String, local: String, ns: String, value: String }

/// Comments are left out while reading, as canonicalization without comments does.
enum Kid { El(usize), Text(String) }

static NONE: El = El { prefix: String::new(), local: String::new(), ns: String::new(), attrs: Vec::new(), decls: Vec::new(), kids: Vec::new(), parent: None };

impl Doc {
    fn el(&self, e: usize) -> &El { self.0.get(e).unwrap_or(&NONE) }
    fn is(&self, e: usize, ns: &str, local: &str) -> bool { let el = self.el(e); el.ns == ns && el.local == local }
    fn kids(&self, e: usize) -> impl Iterator<Item = usize> + '_ { self.el(e).kids.iter().filter_map(|k| match k { Kid::El(k) => Some(*k), Kid::Text(_) => None }) }
    fn find<'a>(&'a self, e: usize, ns: &'a str, local: &'a str) -> impl Iterator<Item = usize> + 'a { self.kids(e).filter(move |&k| self.is(k, ns, local)) }
    fn all<'a>(&'a self, ns: &'a str, local: &'a str) -> impl Iterator<Item = usize> + 'a { (0..self.0.len()).filter(move |&e| self.is(e, ns, local)) }
    /// The one child with this name.
    fn one(&self, e: usize, ns: &str, local: &str) -> Result<usize, String> {
        match self.find(e, ns, local).collect::<Vec<_>>()[..] { [k] => Ok(k), [] => Err(format!("{} has no {local}", self.el(e).local)), _ => Err(format!("{} has more than one {local}", self.el(e).local)) }
    }
    /// An attribute without a namespace.
    fn attr(&self, e: usize, local: &str) -> Option<&str> { self.el(e).attrs.iter().find(|a| a.ns.is_empty() && a.local == local).map(|a| a.value.as_str()) }
    /// All the text directly inside, comments left out.
    fn text(&self, e: usize) -> String { self.el(e).kids.iter().filter_map(|k| match k { Kid::Text(t) => Some(t.as_str()), Kid::El(_) => None }).collect() }
    /// The namespace that a prefix stands for at element `e`. "" is the default namespace.
    fn lookup(&self, mut e: usize, prefix: &str) -> Option<&str> {
        if prefix == "xml" { return Some(XML) }
        loop {
            let el = self.0.get(e)?;
            if let Some(d) = el.decls.iter().find(|d| d.0 == prefix) { return Some(&d.1) }
            e = el.parent?;
        }
    }
}

const SPACE: [char; 4] = [' ', '\t', '\n', '\r'];

/// Reads a whole document. No DOCTYPE, entity declarations or processing instructions, so nothing can
/// expand or fetch anything.
fn parse(s: &str) -> Result<Doc, String> {
    let s = s.strip_prefix('\u{feff}').unwrap_or(s);
    if s.len() > LARGEST { return Err("the XML is too large".into()) }
    // Line ends become \n before anything else (XML 1.0, section 2.11).
    let s = s.replace("\r\n", "\n").replace('\r', "\n");
    let mut rest = s.as_str();
    if let Some(r) = rest.strip_prefix("<?xml") { if !r.starts_with(SPACE) { return Err("processing instructions aren't allowed".into()) } rest = r.split_once("?>").ok_or(BAD)?.1 }
    let mut d = Doc(vec![]);
    let mut open: Vec<usize> = vec![];
    let mut declarations = 0;
    while !rest.is_empty() {
        let Some(r) = rest.strip_prefix('<') else {
            let (t, r) = rest.split_at(rest.find('<').unwrap_or(rest.len()));
            match open.last() { Some(&e) => { let t = unescape(t, false)?; push(&mut d, e, Kid::Text(t)) } None if t.trim_matches(SPACE).is_empty() => {} None => return Err(BAD.into()) }
            rest = r;
            continue;
        };
        if let Some(r) = r.strip_prefix("!--") { rest = r.split_once("-->").ok_or(BAD)?.1; continue }
        if let Some(r) = r.strip_prefix("![CDATA[") {
            let (t, r) = r.split_once("]]>").ok_or(BAD)?;
            if !t.chars().all(allowed) { return Err(BAD.into()) }
            push(&mut d, *open.last().ok_or(BAD)?, Kid::Text(t.into()));
            rest = r;
            continue;
        }
        if r.starts_with('!') { return Err("DOCTYPE and entity declarations aren't allowed".into()) }
        if r.starts_with('?') { return Err("processing instructions aren't allowed".into()) }
        if let Some(r) = r.strip_prefix('/') {
            let (n, r) = r.split_once('>').ok_or(BAD)?;
            let el = d.el(open.pop().ok_or(BAD)?);
            if n.trim_end_matches(SPACE) != if el.prefix.is_empty() { el.local.clone() } else { format!("{}:{}", el.prefix, el.local) } { return Err(BAD.into()) }
            rest = r;
            continue;
        }
        if open.is_empty() && !d.0.is_empty() { return Err(BAD.into()) }
        let (name, mut r) = r.split_at(r.find(|c: char| SPACE.contains(&c) || c == '/' || c == '>').ok_or(BAD)?);
        let mut raw = vec![];
        let closed = loop {
            let t = r.trim_start_matches(SPACE);
            let spaced = t.len() < r.len();
            if let Some(t) = t.strip_prefix("/>") { r = t; break true }
            if let Some(t) = t.strip_prefix('>') { r = t; break false }
            let (n, t) = t.split_once('=').filter(|_| spaced).ok_or(BAD)?;
            let t = t.trim_start_matches(SPACE);
            let q = t.chars().next().filter(|q| *q == '"' || *q == '\'').ok_or(BAD)?;
            let (v, t) = t.get(1..).and_then(|t| t.split_once(q)).ok_or(BAD)?;
            raw.push((n.trim_end_matches(SPACE), v));
            r = t;
        };
        rest = r;
        if raw.len() > MOST_ATTRIBUTES || d.0.len() >= MOST_ELEMENTS || open.len() >= DEEPEST { return Err("the XML is too large or too deep".into()) }
        let (prefix, local) = qname(name)?;
        let i = d.0.len();
        let mut el = El { prefix: prefix.into(), local: local.into(), ns: String::new(), attrs: vec![], decls: vec![], kids: vec![], parent: open.last().copied() };
        for (k, &(n, v)) in raw.iter().enumerate() {
            if raw.iter().take(k).any(|o| o.0 == n) { return Err(BAD.into()) }
            let (p, l) = qname(n)?;
            let v = unescape(v, true)?;
            if (p, l) == ("", "xmlns") { el.decls.push((String::new(), v)) } else if p == "xmlns" {
                if l == "xmlns" || v.is_empty() || (l == "xml") != (v == XML) { return Err("malformed XML namespace".into()) }
                if l != "xml" { el.decls.push((l.into(), v)) }
            } else { el.attrs.push(Attr { prefix: p.into(), local: l.into(), ns: String::new(), value: v }) }
        }
        declarations += el.decls.len();
        if declarations > MOST_DECLARATIONS { return Err("the XML has too many namespace declarations".into()) }
        d.0.push(el);
        let ns = match d.lookup(i, prefix) { Some(n) => n.to_owned(), None if prefix.is_empty() => String::new(), None => return Err("unknown namespace prefix".into()) };
        let mut names = vec![];
        for a in &d.el(i).attrs { names.push((if a.prefix.is_empty() { String::new() } else { d.lookup(i, &a.prefix).ok_or("unknown namespace prefix")?.to_owned() }, a.local.clone())) }
        if names.iter().enumerate().any(|(k, n)| names.iter().take(k).any(|o| o == n)) { return Err(BAD.into()) }
        if let Some(el) = d.0.get_mut(i) { el.ns = ns; for (a, n) in el.attrs.iter_mut().zip(names) { a.ns = n.0 } }
        if let Some(p) = open.last() { push(&mut d, *p, Kid::El(i)) }
        if !closed { open.push(i) }
    }
    if !open.is_empty() || d.0.is_empty() { return Err(BAD.into()) }
    Ok(d)
}

fn push(d: &mut Doc, e: usize, k: Kid) { if let Some(el) = d.0.get_mut(e) { el.kids.push(k) } }

/// A name, split into prefix and local part.
fn qname(n: &str) -> Result<(&str, &str), String> {
    let ok = |s: &str| s.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_' || !c.is_ascii()) && s.chars().all(|c| c.is_alphanumeric() || !c.is_ascii() || "_-.".contains(c));
    match n.split_once(':') { Some((p, l)) if ok(p) && ok(l) => Ok((p, l)), None if ok(n) => Ok(("", n)), _ => Err(BAD.into()) }
}

fn allowed(c: char) -> bool { matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && c != '\u{fffe}' && c != '\u{ffff}') }

/// Turns `&amp;`, `&#x5e9;` and the like into letters. In attributes, tabs and line ends become spaces
/// (XML 1.0, section 3.3.3), unless they were written as references.
fn unescape(s: &str, attribute: bool) -> Result<String, String> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    loop {
        let (plain, r) = rest.split_at(rest.find(['&', '<']).unwrap_or(rest.len()));
        for c in plain.chars() { if !allowed(c) { return Err(BAD.into()) } out.push(if attribute && matches!(c, '\t' | '\n') { ' ' } else { c }) }
        if r.is_empty() { return Ok(out) }
        let (name, r) = r.strip_prefix('&').and_then(|r| r.split_once(';')).filter(|(n, _)| n.len() <= 10).ok_or(BAD)?;
        let number = |n: &str, radix| (!n.is_empty() && n.chars().all(|c| c.is_digit(radix))).then(|| u32::from_str_radix(n, radix).ok()).flatten().and_then(char::from_u32);
        let c = match name { "amp" => Some('&'), "lt" => Some('<'), "gt" => Some('>'), "quot" => Some('"'), "apos" => Some('\''), n => n.strip_prefix("#x").map_or_else(|| n.strip_prefix('#').and_then(|n| number(n, 10)), |n| number(n, 16)) };
        out.push(c.filter(|c| allowed(*c)).ok_or("unknown XML entity")?);
        rest = r;
    }
}

/// An identity provider for tests elsewhere, with the test key of `EC_CERT` in the tests below.
#[cfg(test)]
pub mod fake_idp {
    use super::*;
    pub const CERT: &str = "-----BEGIN CERTIFICATE-----
MIIBaTCCAQ6gAwIBAgIUcJJZd2aHu0ga2qibjwfuQLqnVS8wCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwOZWMuZXhhbXBsZS5vcmcwIBcNMjYxMjIwMjMwODQ2WhgPMjEy
NjExMjYyMzA4NDZaMBkxFzAVBgNVBAMMDmVjLmV4YW1wbGUub3JnMFkwEwYHKoZI
zj0CAQYIKoZIzj0DAQcDQgAEJ2wnCV93hI0/YDT9OgT6F5f3pQXEY7Qr4m29Xd9O
ojdtHgEbI/h3hd4gKg2U+cZstNtI7W8xFooIC6yQVap+T6MyMDAwHQYDVR0OBBYE
FBqHYfrLtEM8oO/8vB3f8SG63dIyMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0E
AwIDSQAwRgIhALU9gmFoFwu+edJqI5A0iHepSH4N7wm/0VJHR0JKI8qcAiEA/xYu
ugCUG2nhGwxf26TLb7Y5ZqWZtJSTpiiHiIcxY1s=
-----END CERTIFICATE-----";
    const KEY: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgEHMu7NvM3uSV9PMr
9soM+oCKE6w9WB+iIrPbJDMoR2ehRANCAAQnbCcJX3eEjT9gNP06BPoXl/elBcRj
tCvibb1d306iN20eARsj+HeF3iAqDZT5xmy020jtbzEWiggLrJBVqn5P
-----END PRIVATE KEY-----";
    /// Goes where the assertion is to be signed: as its child, after its Issuer.
    pub fn signature(id: &str) -> String {
        format!(r##"<ds:Signature xmlns:ds="{DS}"><ds:SignedInfo><ds:CanonicalizationMethod Algorithm="{EXC}"/><ds:SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha256"/><ds:Reference URI="#{id}"><ds:Transforms><ds:Transform Algorithm="{ENVELOPED}"/><ds:Transform Algorithm="{EXC}"/></ds:Transforms><ds:DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><ds:DigestValue></ds:DigestValue></ds:Reference></ds:SignedInfo><ds:SignatureValue></ds:SignatureValue></ds:Signature>"##)
    }
    /// Fills in the one `signature` in `xml`.
    pub fn sign(xml: &str) -> String {
        let b64 = |b: &[u8]| crate::files::base64(b);
        let d = parse(xml).unwrap();
        let s = d.all(DS, "Signature").next().unwrap();
        let mut out = vec![];
        c14n(&d, d.el(s).parent.unwrap(), s, &[], &mut vec![], &mut out);
        let xml = xml.replacen("<ds:DigestValue></ds:DigestValue>", &format!("<ds:DigestValue>{}</ds:DigestValue>", b64(digest::digest(&digest::SHA256, &out).as_ref())), 1);
        let d = parse(&xml).unwrap();
        let info = d.one(d.all(DS, "Signature").next().unwrap(), DS, "SignedInfo").unwrap();
        let mut out = vec![];
        c14n(&d, info, usize::MAX, &[], &mut vec![], &mut out);
        let der = base64(&KEY.lines().filter(|l| !l.starts_with("-----")).collect::<String>()).unwrap();
        let rng = ring::rand::SystemRandom::new();
        let key = signature::EcdsaKeyPair::from_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, &der, &rng).unwrap();
        xml.replacen("<ds:SignatureValue></ds:SignatureValue>", &format!("<ds:SignatureValue>{}</ds:SignatureValue>", b64(key.sign(&rng, &out).unwrap().as_ref())), 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RSA_CERT: &str = "-----BEGIN CERTIFICATE-----
MIIC9jCCAd6gAwIBAgIUYiRe/GI2PyQRKejrrDhwBU4M+9MwDQYJKoZIhvcNAQEL
BQAwGjEYMBYGA1UEAwwPaWRwLmV4YW1wbGUub3JnMCAXDTI2MTIyMDIzMDg0NloY
DzIxMjYxMTI2MjMwODQ2WjAaMRgwFgYDVQQDDA9pZHAuZXhhbXBsZS5vcmcwggEi
MA0GCSqGSIb3DQEBAQUAA4IBDwAwggEKAoIBAQDTLms5tgf3NlBh4xe4gZ6G88oN
Nm8DkfssxiZrKKSofhbPY9pdaL6UDfkVzBdeSVLI8Mur34XGT5f9c68VzHG1Uaw4
bngtA3KOdenpPjtl22OMlCw0Kyxg1z+OjJKZDa2GqLg3KwyevPmPcUygFKsm1tlD
zQQ/2HtoBfPTY5IbIyPIp4Y5IPM+HB0MYT6n+beESQz/+grDGTpC+DIcI55KrJ53
tIy83vzcoKkCNZ98HRo4Go81pzkrxC/v5WvSjp7QEl0gnt7rC59pegiMa3Xla27F
4LaJN9+rBZn2Ro+Qjkiclkq2RkYak3NViVJC2qVgTXUhNYJoqSej4xrHWhQfAgMB
AAGjMjAwMB0GA1UdDgQWBBTnUF3x29Co+hxqryu2gCd9iiobgTAPBgNVHRMBAf8E
BTADAQH/MA0GCSqGSIb3DQEBCwUAA4IBAQB6+q+zkPbO5EOud+ILBiiXMVBHToiU
mHyHLEp+Tsw5ZtVaWbjqeo7BiZ8fDbemHcupUmM1oNcStv57dpP+BczS7SZtWOH7
bQtsf1hkHhzAv0P5EdLXefb83080lZHK1dmGK1bO7+KEaWyDf6j6ChssbyIwGce3
B+OI7hP801A7rcT5KmsKvBDUq0W6l1iXtY2LdNzQzYVw7EAJaYHe31ur3DdCc+CQ
u2lLkLVpzxOUHOS9SmlfRaFP3QXRtVhCuFej5CzvQTko2L6LV4XYtPvSjEwNw4w5
5PaKnfCCo+goAFJo0kFWYkRjzAGtSz2SAp/I6I6AK09iH76GFHhlEC7k
-----END CERTIFICATE-----";
    const OTHER_CERT: &str = "-----BEGIN CERTIFICATE-----
MIIC+jCCAeKgAwIBAgIUGv48XZFYAAs3g5DX0sKKZ5O/E+cwDQYJKoZIhvcNAQEL
BQAwHDEaMBgGA1UEAwwRb3RoZXIuZXhhbXBsZS5vcmcwIBcNMjYxMjIwMjMwODQ2
WhgPMjEyNjExMjYyMzA4NDZaMBwxGjAYBgNVBAMMEW90aGVyLmV4YW1wbGUub3Jn
MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAr0a3rOKMyASJ0OKtt9aY
8sl94ErtMN4locDXIUkv1t1DAqqSsLUAgxh7hb6cWvhH46DNVH1qSzveyd2LvjPC
14hsMe5Ba6z5y6K31n78aRFFMGsdhCXTq8IGuYvhimmmDjmYHeJZV3cU2cHVN9YP
nJkCWZomyg3YGKmgBl0RuwO6v9LjIux2/rh62LA3itN3G4eiXrpttLmBm24KeOCl
/iHKIL8G5FwmIZKXZYRFuwVQeLehyyoZmX/A3QdGZwTWikKpIhK4uVRrvrA7uLxj
5TLGZ1FbSRj29S/uX4Do5oDPWKVzVPcWFo2IxTdpUuNbKW1ZSszgF4n8NMTPK2pK
nwIDAQABozIwMDAdBgNVHQ4EFgQUYM/tURuYAlLAEdsZyBhVD0MoSxUwDwYDVR0T
AQH/BAUwAwEB/zANBgkqhkiG9w0BAQsFAAOCAQEAoLDlV5r05ZaxdzD0W/gaM6Bh
9jL/TeRPGUrb4ZwBiDpL1gw/BevoSomQUbPAWGXpPIXyLzHSfzmh6+xRBFiYQWm2
QgozOXJJk1h6phocOoNaBpSl4e4z7sDCqTmrREf+qtJcjRIysTe8EiAzp38Hk0wk
P0qS3Jgj41tWLHNLNGyTLjMwsbU3tL8COnzw2KMsch/c/rys/iZ1g2XHgBIPw4XO
y5i/BWum8EfyE5+akGEYIZfi2XGD+NeIZeAMDBraVosbreOA1D60HDCBZfk29rXo
/kyyt8visoOYbMoDCo9cR8W4NdWHN/vJwbP2IKGSv2mwFw0SisFkblpF8G1DZg==
-----END CERTIFICATE-----";
    const EC_CERT: &str = "-----BEGIN CERTIFICATE-----
MIIBaTCCAQ6gAwIBAgIUcJJZd2aHu0ga2qibjwfuQLqnVS8wCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwOZWMuZXhhbXBsZS5vcmcwIBcNMjYxMjIwMjMwODQ2WhgPMjEy
NjExMjYyMzA4NDZaMBkxFzAVBgNVBAMMDmVjLmV4YW1wbGUub3JnMFkwEwYHKoZI
zj0CAQYIKoZIzj0DAQcDQgAEJ2wnCV93hI0/YDT9OgT6F5f3pQXEY7Qr4m29Xd9O
ojdtHgEbI/h3hd4gKg2U+cZstNtI7W8xFooIC6yQVap+T6MyMDAwHQYDVR0OBBYE
FBqHYfrLtEM8oO/8vB3f8SG63dIyMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0E
AwIDSQAwRgIhALU9gmFoFwu+edJqI5A0iHepSH4N7wm/0VJHR0JKI8qcAiEA/xYu
ugCUG2nhGwxf26TLb7Y5ZqWZtJSTpiiHiIcxY1s=
-----END CERTIFICATE-----";
    /// Signed by xmlsec1.
    const SIGNED_ASSERTION: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" ID="_r1" Version="2.0" IssueInstant="2026-01-01T00:00:00Z" Destination="https://chat.example.com/api/saml/acs" InResponseTo="_req1">
  <saml:Issuer>https://idp.example.org/</saml:Issuer>
  <samlp:Status><samlp:StatusCode Value="urn:oasis:names:tc:SAML:2.0:status:Success"/></samlp:Status>
  <saml:Assertion ID="_a1" Version="2.0" IssueInstant="2026-01-01T00:00:00Z">
    <saml:Issuer>https://idp.example.org/</saml:Issuer><ds:Signature xmlns:ds="http://www.w3.org/2000/09/xmldsig#"><ds:SignedInfo><ds:CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/><ds:SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"/><ds:Reference URI="#_a1"><ds:Transforms><ds:Transform Algorithm="http://www.w3.org/2000/09/xmldsig#enveloped-signature"/><ds:Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"><ec:InclusiveNamespaces xmlns:ec="http://www.w3.org/2001/10/xml-exc-c14n#" PrefixList="xs"/></ds:Transform></ds:Transforms><ds:DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><ds:DigestValue>gSsoFkyWylvAvbr5VAHZQ1iVBdveUYqyWl3RlCNdJiU=</ds:DigestValue></ds:Reference></ds:SignedInfo><ds:SignatureValue>yJNItZhxSblKENlSTjwiUFLYIrKFy5rZiKrcAPQmylXy/sSDByO05LLMBYu8RV/m
elHuqNfjTIJSCVPTNm4qi680e/sAwLpqSl0bDdJ9EiCvkuLpBCNoRPMNxrdQ6WTs
g6HXa7yesZxhiuA+y0IBbW3shNwbTZxd7nftWPOi87qYf9x8bytil3UViie5PJpD
/CtnPYE75jEzV/b9LQ0Y6YEpUchbRDCLfdhI1fN9qHdsSp8dlSDbZ8IlfMlpu5Rn
EKVuiH3jdZduot9JiP79f6/Pog24ZgbghREn1UaAD4ebJKzdKKAGajctcd9LtgnI
eCw5a1M00l6l/qm4AZfvxQ==</ds:SignatureValue><ds:KeyInfo><ds:X509Data><ds:X509Certificate>
MIIC9jCCAd6gAwIBAgIUYiRe/GI2PyQRKejrrDhwBU4M+9MwDQYJKoZIhvcNAQEL
BQAwGjEYMBYGA1UEAwwPaWRwLmV4YW1wbGUub3JnMCAXDTI2MTIyMDIzMDg0NloY
DzIxMjYxMTI2MjMwODQ2WjAaMRgwFgYDVQQDDA9pZHAuZXhhbXBsZS5vcmcwggEi
MA0GCSqGSIb3DQEBAQUAA4IBDwAwggEKAoIBAQDTLms5tgf3NlBh4xe4gZ6G88oN
Nm8DkfssxiZrKKSofhbPY9pdaL6UDfkVzBdeSVLI8Mur34XGT5f9c68VzHG1Uaw4
bngtA3KOdenpPjtl22OMlCw0Kyxg1z+OjJKZDa2GqLg3KwyevPmPcUygFKsm1tlD
zQQ/2HtoBfPTY5IbIyPIp4Y5IPM+HB0MYT6n+beESQz/+grDGTpC+DIcI55KrJ53
tIy83vzcoKkCNZ98HRo4Go81pzkrxC/v5WvSjp7QEl0gnt7rC59pegiMa3Xla27F
4LaJN9+rBZn2Ro+Qjkiclkq2RkYak3NViVJC2qVgTXUhNYJoqSej4xrHWhQfAgMB
AAGjMjAwMB0GA1UdDgQWBBTnUF3x29Co+hxqryu2gCd9iiobgTAPBgNVHRMBAf8E
BTADAQH/MA0GCSqGSIb3DQEBCwUAA4IBAQB6+q+zkPbO5EOud+ILBiiXMVBHToiU
mHyHLEp+Tsw5ZtVaWbjqeo7BiZ8fDbemHcupUmM1oNcStv57dpP+BczS7SZtWOH7
bQtsf1hkHhzAv0P5EdLXefb83080lZHK1dmGK1bO7+KEaWyDf6j6ChssbyIwGce3
B+OI7hP801A7rcT5KmsKvBDUq0W6l1iXtY2LdNzQzYVw7EAJaYHe31ur3DdCc+CQ
u2lLkLVpzxOUHOS9SmlfRaFP3QXRtVhCuFej5CzvQTko2L6LV4XYtPvSjEwNw4w5
5PaKnfCCo+goAFJo0kFWYkRjzAGtSz2SAp/I6I6AK09iH76GFHhlEC7k
</ds:X509Certificate></ds:X509Data></ds:KeyInfo></ds:Signature>
    <saml:Subject>
      <saml:NameID Format="urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress">alice@example.com</saml:NameID>
      <saml:SubjectConfirmation Method="urn:oasis:names:tc:SAML:2.0:cm:bearer">
        <saml:SubjectConfirmationData InResponseTo="_req1" Recipient="https://chat.example.com/api/saml/acs" NotOnOrAfter="2026-01-01T00:05:00Z"/>
      </saml:SubjectConfirmation>
    </saml:Subject>
    <saml:Conditions NotBefore="2025-12-31T23:59:30Z" NotOnOrAfter="2026-01-01T00:05:00.500Z">
      <saml:AudienceRestriction><saml:Audience>https://chat.example.com</saml:Audience></saml:AudienceRestriction>
    </saml:Conditions>
    <saml:AuthnStatement AuthnInstant="2026-01-01T00:00:00Z" SessionIndex="_s1"><saml:AuthnContext><saml:AuthnContextClassRef>urn:oasis:names:tc:SAML:2.0:ac:classes:PasswordProtectedTransport</saml:AuthnContextClassRef></saml:AuthnContext></saml:AuthnStatement>
    <saml:AttributeStatement>
      <saml:Attribute Name="mail" NameFormat="urn:oasis:names:tc:SAML:2.0:attrname-format:basic"><saml:AttributeValue xsi:type="xs:string">alice@example.com</saml:AttributeValue></saml:Attribute>
      <saml:Attribute Name="displayName" FriendlyName="A &quot;quoted&quot;&#9;tab&#10;line"><saml:AttributeValue xsi:type="xs:string">Alice &amp; ש "Q" &lt;tag&gt; <![CDATA[<b>&amp;</b>]]> ok&#13;</saml:AttributeValue></saml:Attribute>
    </saml:AttributeStatement>
  </saml:Assertion>
</samlp:Response>
"##;
    /// Signed by xmlsec1.
    const SIGNED_RESPONSE: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:ds="http://www.w3.org/2000/09/xmldsig#" ID="_r1" Version="2.0" IssueInstant="2026-01-01T00:00:00Z" Destination="https://chat.example.com/api/saml/acs" InResponseTo="_req1">
  <saml:Issuer>https://idp.example.org/</saml:Issuer><ds:Signature><ds:SignedInfo><ds:CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/><ds:SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"/><ds:Reference URI="#_r1"><ds:Transforms><ds:Transform Algorithm="http://www.w3.org/2000/09/xmldsig#enveloped-signature"/><ds:Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/></ds:Transforms><ds:DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><ds:DigestValue>7/vmSaw7dUm6GTXreoM63429132TrP99wCC9uUPj/c8=</ds:DigestValue></ds:Reference></ds:SignedInfo><ds:SignatureValue>ptOwDy2zcvWwxS/kHRsMcndoCcsxGYBtf60qdn/fYmrGI0IB0Ebe0rsvkVxws63E
eEgbhLFnD/FJFYqDqEoFkMwjey70c9wCOz7/sQ+KpdUU8goQikDw4KiOFkYmYqs5
G7d6byoWswlEgu1z8u4vz0LyEUwrOw5QxywYftELDLyfdDsCRoQAgWfREen+pswU
QTDo+YMQaJGKYiUQTd97Uf9csZaqkTqEtuBM0wwa13wqU/5eGOFqR8aOCpp0WRCQ
ylK1ARpSQ0jl3ytV2NdNZ7iYpGLKBDtkeQMEFytGnqTDL1mp4plh3RgT9UM2IWvN
hVGxiq8b8COj+6PdPGtRNw==</ds:SignatureValue></ds:Signature>
  <samlp:Status><samlp:StatusCode Value="urn:oasis:names:tc:SAML:2.0:status:Success"/></samlp:Status>
  <saml:Assertion ID="_a1" Version="2.0" IssueInstant="2026-01-01T00:00:00Z">
    <saml:Issuer>https://idp.example.org/</saml:Issuer>
    <saml:Subject>
      <saml:NameID Format="urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress">alice@example.com</saml:NameID>
      <saml:SubjectConfirmation Method="urn:oasis:names:tc:SAML:2.0:cm:bearer">
        <saml:SubjectConfirmationData InResponseTo="_req1" Recipient="https://chat.example.com/api/saml/acs" NotOnOrAfter="2026-01-01T00:05:00Z"/>
      </saml:SubjectConfirmation>
    </saml:Subject>
    <saml:Conditions NotBefore="2025-12-31T23:59:30Z" NotOnOrAfter="2026-01-01T00:05:00.500Z">
      <saml:AudienceRestriction><saml:Audience>https://chat.example.com</saml:Audience></saml:AudienceRestriction>
    </saml:Conditions>
    <saml:AuthnStatement AuthnInstant="2026-01-01T00:00:00Z" SessionIndex="_s1"><saml:AuthnContext><saml:AuthnContextClassRef>urn:oasis:names:tc:SAML:2.0:ac:classes:PasswordProtectedTransport</saml:AuthnContextClassRef></saml:AuthnContext></saml:AuthnStatement>
    <saml:AttributeStatement>
      <saml:Attribute Name="mail" NameFormat="urn:oasis:names:tc:SAML:2.0:attrname-format:basic"><saml:AttributeValue xsi:type="xs:string">alice@example.com</saml:AttributeValue></saml:Attribute>
      <saml:Attribute Name="displayName" FriendlyName="A &quot;quoted&quot;&#9;tab&#10;line"><saml:AttributeValue xsi:type="xs:string">Alice &amp; ש "Q" &lt;tag&gt; <![CDATA[<b>&amp;</b>]]> ok&#13;</saml:AttributeValue></saml:Attribute>
    </saml:AttributeStatement>
  </saml:Assertion>
</samlp:Response>
"##;
    /// Signed by xmlsec1.
    const SIGNED_BOTH: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" ID="_r1" Version="2.0" IssueInstant="2026-01-01T00:00:00Z" Destination="https://chat.example.com/api/saml/acs" InResponseTo="_req1">
  <saml:Issuer>https://idp.example.org/</saml:Issuer><ds:Signature xmlns:ds="http://www.w3.org/2000/09/xmldsig#"><ds:SignedInfo><ds:CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/><ds:SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha512"/><ds:Reference URI="#_r1"><ds:Transforms><ds:Transform Algorithm="http://www.w3.org/2000/09/xmldsig#enveloped-signature"/><ds:Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"><ec:InclusiveNamespaces xmlns:ec="http://www.w3.org/2001/10/xml-exc-c14n#" PrefixList="xs #default"/></ds:Transform></ds:Transforms><ds:DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha512"/><ds:DigestValue>eikVcOHg1csU3lvVLktIoQOToL0jd6jr4IQ+I7o6BLD/amzZ44dc4w6Z8N5e5Ybj
j51PjEtc4vBvgxWExlwAtg==</ds:DigestValue></ds:Reference></ds:SignedInfo><ds:SignatureValue>WmjgDL5W6zSNb7UurkPLLTW4YbdU1tkotYm2jTIcAdEX73tr9fCn4nmUMZG1/9SY
RqmFwPmt387b70vjPEHduOuMwva8/doWJL2WejG+HVjupdFNwjdak2LFvAcJaWOS
hdJHjraWJ78EyrN0JQuPd4Vvq7p4dPL0JzSUOHoBf+JwmDO8INmECR0vCknxKYzp
ckXtDmaf9rJ2pLNDifLK67tz/W2z8B94SIueBgQWqxz9r/+O7L4iBAonAyGIMBbl
FC3xmNSLXmAV3rXE+drZQYPjpOssqzmlh1BbceVL6PhmYHKRvIFcAbVjH8XL2MwC
vKJ/W0EgGIrkbGKLBHrbmg==</ds:SignatureValue><ds:KeyInfo><ds:X509Data><ds:X509Certificate>
MIIC9jCCAd6gAwIBAgIUYiRe/GI2PyQRKejrrDhwBU4M+9MwDQYJKoZIhvcNAQEL
BQAwGjEYMBYGA1UEAwwPaWRwLmV4YW1wbGUub3JnMCAXDTI2MTIyMDIzMDg0NloY
DzIxMjYxMTI2MjMwODQ2WjAaMRgwFgYDVQQDDA9pZHAuZXhhbXBsZS5vcmcwggEi
MA0GCSqGSIb3DQEBAQUAA4IBDwAwggEKAoIBAQDTLms5tgf3NlBh4xe4gZ6G88oN
Nm8DkfssxiZrKKSofhbPY9pdaL6UDfkVzBdeSVLI8Mur34XGT5f9c68VzHG1Uaw4
bngtA3KOdenpPjtl22OMlCw0Kyxg1z+OjJKZDa2GqLg3KwyevPmPcUygFKsm1tlD
zQQ/2HtoBfPTY5IbIyPIp4Y5IPM+HB0MYT6n+beESQz/+grDGTpC+DIcI55KrJ53
tIy83vzcoKkCNZ98HRo4Go81pzkrxC/v5WvSjp7QEl0gnt7rC59pegiMa3Xla27F
4LaJN9+rBZn2Ro+Qjkiclkq2RkYak3NViVJC2qVgTXUhNYJoqSej4xrHWhQfAgMB
AAGjMjAwMB0GA1UdDgQWBBTnUF3x29Co+hxqryu2gCd9iiobgTAPBgNVHRMBAf8E
BTADAQH/MA0GCSqGSIb3DQEBCwUAA4IBAQB6+q+zkPbO5EOud+ILBiiXMVBHToiU
mHyHLEp+Tsw5ZtVaWbjqeo7BiZ8fDbemHcupUmM1oNcStv57dpP+BczS7SZtWOH7
bQtsf1hkHhzAv0P5EdLXefb83080lZHK1dmGK1bO7+KEaWyDf6j6ChssbyIwGce3
B+OI7hP801A7rcT5KmsKvBDUq0W6l1iXtY2LdNzQzYVw7EAJaYHe31ur3DdCc+CQ
u2lLkLVpzxOUHOS9SmlfRaFP3QXRtVhCuFej5CzvQTko2L6LV4XYtPvSjEwNw4w5
5PaKnfCCo+goAFJo0kFWYkRjzAGtSz2SAp/I6I6AK09iH76GFHhlEC7k
</ds:X509Certificate></ds:X509Data></ds:KeyInfo></ds:Signature>
  <samlp:Status><samlp:StatusCode Value="urn:oasis:names:tc:SAML:2.0:status:Success"/></samlp:Status>
  <saml:Assertion ID="_a1" Version="2.0" IssueInstant="2026-01-01T00:00:00Z">
    <saml:Issuer>https://idp.example.org/</saml:Issuer><ds:Signature xmlns:ds="http://www.w3.org/2000/09/xmldsig#"><ds:SignedInfo><ds:CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/><ds:SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"/><ds:Reference URI="#_a1"><ds:Transforms><ds:Transform Algorithm="http://www.w3.org/2000/09/xmldsig#enveloped-signature"/><ds:Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"><ec:InclusiveNamespaces xmlns:ec="http://www.w3.org/2001/10/xml-exc-c14n#" PrefixList="xs"/></ds:Transform></ds:Transforms><ds:DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><ds:DigestValue>gSsoFkyWylvAvbr5VAHZQ1iVBdveUYqyWl3RlCNdJiU=</ds:DigestValue></ds:Reference></ds:SignedInfo><ds:SignatureValue>yJNItZhxSblKENlSTjwiUFLYIrKFy5rZiKrcAPQmylXy/sSDByO05LLMBYu8RV/m
elHuqNfjTIJSCVPTNm4qi680e/sAwLpqSl0bDdJ9EiCvkuLpBCNoRPMNxrdQ6WTs
g6HXa7yesZxhiuA+y0IBbW3shNwbTZxd7nftWPOi87qYf9x8bytil3UViie5PJpD
/CtnPYE75jEzV/b9LQ0Y6YEpUchbRDCLfdhI1fN9qHdsSp8dlSDbZ8IlfMlpu5Rn
EKVuiH3jdZduot9JiP79f6/Pog24ZgbghREn1UaAD4ebJKzdKKAGajctcd9LtgnI
eCw5a1M00l6l/qm4AZfvxQ==</ds:SignatureValue><ds:KeyInfo><ds:X509Data><ds:X509Certificate>
MIIC9jCCAd6gAwIBAgIUYiRe/GI2PyQRKejrrDhwBU4M+9MwDQYJKoZIhvcNAQEL
BQAwGjEYMBYGA1UEAwwPaWRwLmV4YW1wbGUub3JnMCAXDTI2MTIyMDIzMDg0NloY
DzIxMjYxMTI2MjMwODQ2WjAaMRgwFgYDVQQDDA9pZHAuZXhhbXBsZS5vcmcwggEi
MA0GCSqGSIb3DQEBAQUAA4IBDwAwggEKAoIBAQDTLms5tgf3NlBh4xe4gZ6G88oN
Nm8DkfssxiZrKKSofhbPY9pdaL6UDfkVzBdeSVLI8Mur34XGT5f9c68VzHG1Uaw4
bngtA3KOdenpPjtl22OMlCw0Kyxg1z+OjJKZDa2GqLg3KwyevPmPcUygFKsm1tlD
zQQ/2HtoBfPTY5IbIyPIp4Y5IPM+HB0MYT6n+beESQz/+grDGTpC+DIcI55KrJ53
tIy83vzcoKkCNZ98HRo4Go81pzkrxC/v5WvSjp7QEl0gnt7rC59pegiMa3Xla27F
4LaJN9+rBZn2Ro+Qjkiclkq2RkYak3NViVJC2qVgTXUhNYJoqSej4xrHWhQfAgMB
AAGjMjAwMB0GA1UdDgQWBBTnUF3x29Co+hxqryu2gCd9iiobgTAPBgNVHRMBAf8E
BTADAQH/MA0GCSqGSIb3DQEBCwUAA4IBAQB6+q+zkPbO5EOud+ILBiiXMVBHToiU
mHyHLEp+Tsw5ZtVaWbjqeo7BiZ8fDbemHcupUmM1oNcStv57dpP+BczS7SZtWOH7
bQtsf1hkHhzAv0P5EdLXefb83080lZHK1dmGK1bO7+KEaWyDf6j6ChssbyIwGce3
B+OI7hP801A7rcT5KmsKvBDUq0W6l1iXtY2LdNzQzYVw7EAJaYHe31ur3DdCc+CQ
u2lLkLVpzxOUHOS9SmlfRaFP3QXRtVhCuFej5CzvQTko2L6LV4XYtPvSjEwNw4w5
5PaKnfCCo+goAFJo0kFWYkRjzAGtSz2SAp/I6I6AK09iH76GFHhlEC7k
</ds:X509Certificate></ds:X509Data></ds:KeyInfo></ds:Signature>
    <saml:Subject>
      <saml:NameID Format="urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress">alice@example.com</saml:NameID>
      <saml:SubjectConfirmation Method="urn:oasis:names:tc:SAML:2.0:cm:bearer">
        <saml:SubjectConfirmationData InResponseTo="_req1" Recipient="https://chat.example.com/api/saml/acs" NotOnOrAfter="2026-01-01T00:05:00Z"/>
      </saml:SubjectConfirmation>
    </saml:Subject>
    <saml:Conditions NotBefore="2025-12-31T23:59:30Z" NotOnOrAfter="2026-01-01T00:05:00.500Z">
      <saml:AudienceRestriction><saml:Audience>https://chat.example.com</saml:Audience></saml:AudienceRestriction>
    </saml:Conditions>
    <saml:AuthnStatement AuthnInstant="2026-01-01T00:00:00Z" SessionIndex="_s1"><saml:AuthnContext><saml:AuthnContextClassRef>urn:oasis:names:tc:SAML:2.0:ac:classes:PasswordProtectedTransport</saml:AuthnContextClassRef></saml:AuthnContext></saml:AuthnStatement>
    <saml:AttributeStatement>
      <saml:Attribute Name="mail" NameFormat="urn:oasis:names:tc:SAML:2.0:attrname-format:basic"><saml:AttributeValue xsi:type="xs:string">alice@example.com</saml:AttributeValue></saml:Attribute>
      <saml:Attribute Name="displayName" FriendlyName="A &quot;quoted&quot;&#9;tab&#10;line"><saml:AttributeValue xsi:type="xs:string">Alice &amp; ש "Q" &lt;tag&gt; <![CDATA[<b>&amp;</b>]]> ok&#13;</saml:AttributeValue></saml:Attribute>
    </saml:AttributeStatement>
  </saml:Assertion>
</samlp:Response>
"##;
    /// Signed by xmlsec1.
    const SIGNED_EC: &str = r##"<?xml version="1.0"?>
<samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" ID="_r2" Version="2.0" IssueInstant="2026-01-01T00:00:00.123Z" Destination="https://chat.example.com/api/saml/acs" InResponseTo="_req2"><Issuer xmlns="urn:oasis:names:tc:SAML:2.0:assertion">https://sts.example.net/t1/</Issuer><samlp:Status><samlp:StatusCode Value="urn:oasis:names:tc:SAML:2.0:status:Success"/></samlp:Status><Assertion xmlns="urn:oasis:names:tc:SAML:2.0:assertion" ID="_e1" IssueInstant="2026-01-01T00:00:00.123Z" Version="2.0"><Issuer>https://sts.example.net/t1/</Issuer><Signature xmlns="http://www.w3.org/2000/09/xmldsig#"><SignedInfo><CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/><SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha256"/><Reference URI="#_e1"><Transforms><Transform Algorithm="http://www.w3.org/2000/09/xmldsig#enveloped-signature"/><Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/></Transforms><DigestMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#sha384"/><DigestValue>WBuIsolmwrU0W0T/cvfyYUDmxX+mmWdvnvTbtVG65hfQyKDbjvZbOItWaUGG4dmw</DigestValue></Reference></SignedInfo><SignatureValue>KtX+1Z+Zru6nDd18ZxswO0AXRWh5lzzTTcIopccCT6mP2IAlVq/DtFNOknapf8TN
bPmkMV35hGU4NLXA/YSmLw==</SignatureValue><KeyInfo><X509Data><X509Certificate>
MIIBaTCCAQ6gAwIBAgIUcJJZd2aHu0ga2qibjwfuQLqnVS8wCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwOZWMuZXhhbXBsZS5vcmcwIBcNMjYxMjIwMjMwODQ2WhgPMjEy
NjExMjYyMzA4NDZaMBkxFzAVBgNVBAMMDmVjLmV4YW1wbGUub3JnMFkwEwYHKoZI
zj0CAQYIKoZIzj0DAQcDQgAEJ2wnCV93hI0/YDT9OgT6F5f3pQXEY7Qr4m29Xd9O
ojdtHgEbI/h3hd4gKg2U+cZstNtI7W8xFooIC6yQVap+T6MyMDAwHQYDVR0OBBYE
FBqHYfrLtEM8oO/8vB3f8SG63dIyMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0E
AwIDSQAwRgIhALU9gmFoFwu+edJqI5A0iHepSH4N7wm/0VJHR0JKI8qcAiEA/xYu
ugCUG2nhGwxf26TLb7Y5ZqWZtJSTpiiHiIcxY1s=
</X509Certificate></X509Data></KeyInfo></Signature><Subject><NameID Format="urn:oasis:names:tc:SAML:2.0:nameid-format:persistent">Ab3_xyz</NameID><SubjectConfirmation Method="urn:oasis:names:tc:SAML:2.0:cm:bearer"><SubjectConfirmationData InResponseTo="_req2" NotOnOrAfter="2026-01-01T01:00:00.123Z" Recipient="https://chat.example.com/api/saml/acs"/></SubjectConfirmation></Subject><Conditions NotBefore="2025-12-31T23:55:00.123Z" NotOnOrAfter="2026-01-01T01:00:00.123Z"><AudienceRestriction><Audience>spn:1234</Audience><Audience>https://chat.example.com</Audience></AudienceRestriction></Conditions><AuthnStatement AuthnInstant="2026-01-01T00:00:00.123Z" SessionIndex="_e1"><AuthnContext><AuthnContextClassRef>urn:oasis:names:tc:SAML:2.0:ac:classes:Password</AuthnContextClassRef></AuthnContext></AuthnStatement><AttributeStatement><Attribute Name="http://schemas.xmlsoap.org/ws/2005/05/identity/claims/emailaddress"><AttributeValue>Bob@Example.com</AttributeValue></Attribute><Attribute Name="x"><AttributeValue><v xmlns="" xmlns:b="urn:b"><a:w xmlns:a="urn:a" a:k="1" k="2" b:z="3"/></v></AttributeValue></Attribute></AttributeStatement></Assertion></samlp:Response>
"##;
    /// Signed by xmlsec1, but without an AuthnStatement, so it says nothing about signing in.
    const NO_AUTHN: &str = r##"<?xml version="1.0"?>
<samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" ID="_r2" Version="2.0" IssueInstant="2026-01-01T00:00:00.123Z" Destination="https://chat.example.com/api/saml/acs" InResponseTo="_req2"><Issuer xmlns="urn:oasis:names:tc:SAML:2.0:assertion">https://sts.example.net/t1/</Issuer><samlp:Status><samlp:StatusCode Value="urn:oasis:names:tc:SAML:2.0:status:Success"/></samlp:Status><Assertion xmlns="urn:oasis:names:tc:SAML:2.0:assertion" ID="_e1" IssueInstant="2026-01-01T00:00:00.123Z" Version="2.0"><Issuer>https://sts.example.net/t1/</Issuer><Signature xmlns="http://www.w3.org/2000/09/xmldsig#"><SignedInfo><CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/><SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha256"/><Reference URI="#_e1"><Transforms><Transform Algorithm="http://www.w3.org/2000/09/xmldsig#enveloped-signature"/><Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/></Transforms><DigestMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#sha384"/><DigestValue>uqkLvV2Ikg1gLQPbOiYzCKOGCrNnfoYmsIfHAdFHVRFAEZay4b2Ozk6CNBV/Q+rG</DigestValue></Reference></SignedInfo><SignatureValue>DIHf2m7RgsIjH46VQvqBkz4SqNwOmwMJc4i9lsfw/m6a7nC4JITMZfcthhcY2rs1
YEUzHj4laf1tAIsb6vN9YA==</SignatureValue><KeyInfo><X509Data><X509Certificate>
MIIBaTCCAQ6gAwIBAgIUcJJZd2aHu0ga2qibjwfuQLqnVS8wCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwOZWMuZXhhbXBsZS5vcmcwIBcNMjYxMjIwMjMwODQ2WhgPMjEy
NjExMjYyMzA4NDZaMBkxFzAVBgNVBAMMDmVjLmV4YW1wbGUub3JnMFkwEwYHKoZI
zj0CAQYIKoZIzj0DAQcDQgAEJ2wnCV93hI0/YDT9OgT6F5f3pQXEY7Qr4m29Xd9O
ojdtHgEbI/h3hd4gKg2U+cZstNtI7W8xFooIC6yQVap+T6MyMDAwHQYDVR0OBBYE
FBqHYfrLtEM8oO/8vB3f8SG63dIyMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0E
AwIDSQAwRgIhALU9gmFoFwu+edJqI5A0iHepSH4N7wm/0VJHR0JKI8qcAiEA/xYu
ugCUG2nhGwxf26TLb7Y5ZqWZtJSTpiiHiIcxY1s=
</X509Certificate></X509Data></KeyInfo></Signature><Subject><NameID Format="urn:oasis:names:tc:SAML:2.0:nameid-format:persistent">Ab3_xyz</NameID><SubjectConfirmation Method="urn:oasis:names:tc:SAML:2.0:cm:bearer"><SubjectConfirmationData InResponseTo="_req2" NotOnOrAfter="2026-01-01T01:00:00.123Z" Recipient="https://chat.example.com/api/saml/acs"/></SubjectConfirmation></Subject><Conditions NotBefore="2025-12-31T23:55:00.123Z" NotOnOrAfter="2026-01-01T01:00:00.123Z"><AudienceRestriction><Audience>spn:1234</Audience><Audience>https://chat.example.com</Audience></AudienceRestriction></Conditions><AttributeStatement><Attribute Name="http://schemas.xmlsoap.org/ws/2005/05/identity/claims/emailaddress"><AttributeValue>Bob@Example.com</AttributeValue></Attribute><Attribute Name="x"><AttributeValue><v xmlns="" xmlns:b="urn:b"><a:w xmlns:a="urn:a" a:k="1" k="2" b:z="3"/></v></AttributeValue></Attribute></AttributeStatement></Assertion></samlp:Response>
"##;
    /// Signed by xmlsec1: only the Response, around an assertion without an ID.
    const NO_ASSERTION_ID: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<samlp:Response xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:saml="urn:oasis:names:tc:SAML:2.0:assertion" xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:ds="http://www.w3.org/2000/09/xmldsig#" ID="_r1" Version="2.0" IssueInstant="2026-01-01T00:00:00Z" Destination="https://chat.example.com/api/saml/acs" InResponseTo="_req1">
  <saml:Issuer>https://idp.example.org/</saml:Issuer><ds:Signature><ds:SignedInfo><ds:CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/><ds:SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"/><ds:Reference URI="#_r1"><ds:Transforms><ds:Transform Algorithm="http://www.w3.org/2000/09/xmldsig#enveloped-signature"/><ds:Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/></ds:Transforms><ds:DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><ds:DigestValue>neIEiNxdpHvUo1W0JSG2IFzMCprRuGkvXviasx4bQJk=</ds:DigestValue></ds:Reference></ds:SignedInfo><ds:SignatureValue>dcpubTxpbMStVF+qRz+mY8wOkWUnWIgXIi+PdtwFWdqQVqqbHycuNWvD+Z0/gKbd
Ft93wrdpTdi0DioDUDFsBd1ALqm6rHGdc1q+aPnx+ba0lRnI72PAJaqk5LmbRXOt
bE1gc+nbqM4grGUyTZgYBIShTFGbz6/fZNnQLOmgjLgnbTrHb0as7SfnD8q6qiCN
OTEnnM5HsI1MTibpWQqD+F//4xB2aWNRcZ+cZKXTnAiPeJFAedE+LZ6zR518STKA
gI89AKys4KWmeZG3Zn2laEtr9EGxF5tBF5WUw/gKpl3c1Om4yJchsjNl8TjKVk57
Jh2+igLNbwy7Nt8cn7iTbA==</ds:SignatureValue></ds:Signature>
  <samlp:Status><samlp:StatusCode Value="urn:oasis:names:tc:SAML:2.0:status:Success"/></samlp:Status>
  <saml:Assertion Version="2.0" IssueInstant="2026-01-01T00:00:00Z">
    <saml:Issuer>https://idp.example.org/</saml:Issuer>
    <saml:Subject>
      <saml:NameID Format="urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress">alice@example.com</saml:NameID>
      <saml:SubjectConfirmation Method="urn:oasis:names:tc:SAML:2.0:cm:bearer">
        <saml:SubjectConfirmationData InResponseTo="_req1" Recipient="https://chat.example.com/api/saml/acs" NotOnOrAfter="2026-01-01T00:05:00Z"/>
      </saml:SubjectConfirmation>
    </saml:Subject>
    <saml:Conditions NotBefore="2025-12-31T23:59:30Z" NotOnOrAfter="2026-01-01T00:05:00.500Z">
      <saml:AudienceRestriction><saml:Audience>https://chat.example.com</saml:Audience></saml:AudienceRestriction>
    </saml:Conditions>
    <saml:AuthnStatement AuthnInstant="2026-01-01T00:00:00Z" SessionIndex="_s1"><saml:AuthnContext><saml:AuthnContextClassRef>urn:oasis:names:tc:SAML:2.0:ac:classes:PasswordProtectedTransport</saml:AuthnContextClassRef></saml:AuthnContext></saml:AuthnStatement>
    <saml:AttributeStatement>
      <saml:Attribute Name="mail" NameFormat="urn:oasis:names:tc:SAML:2.0:attrname-format:basic"><saml:AttributeValue xsi:type="xs:string">alice@example.com</saml:AttributeValue></saml:Attribute>
      <saml:Attribute Name="displayName" FriendlyName="A &quot;quoted&quot;&#9;tab&#10;line"><saml:AttributeValue xsi:type="xs:string">Alice &amp; ש "Q" &lt;tag&gt; <![CDATA[<b>&amp;</b>]]> ok&#13;</saml:AttributeValue></saml:Attribute>
    </saml:AttributeStatement>
  </saml:Assertion>
</samlp:Response>
"##;

    const T0: i64 = 1_767_225_600;
    const ACS: &str = "https://chat.example.com/api/saml/acs";
    const SP: &str = "https://chat.example.com";

    fn encode(b: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in b.chunks(3) {
            let n = c.iter().enumerate().fold(0u32, |n, (i, &x)| n | u32::from(x) << (16 - 8 * i));
            for i in 0..4 { s.push(if i <= c.len() { char::from(A[(n >> (18 - 6 * i) & 63) as usize]) } else { '=' }) }
        }
        s
    }
    fn body(pem: &str) -> String { pem.lines().filter(|l| !l.starts_with("-----")).collect() }
    fn rsa() -> Idp { manual("https://idp.example.org/", "https://idp.example.org/sso", RSA_CERT).unwrap() }
    fn expect(now: i64) -> Expect<'static> { Expect { sp_entity: SP, acs: ACS, request_id: "_req1", now } }
    fn run(xml: &str) -> Result<Who, String> { verify(&encode(xml.as_bytes()), &rsa(), &expect(T0)) }
    fn fails(xml: &str, has: &str) { let e = run(xml).unwrap_err(); assert!(e.contains(has), "{e}") }
    fn alice() -> Who { Who { name_id: "alice@example.com".into(), name_id_format: EMAIL.into(), email: Some("alice@example.com".into()), assertion_id: "_a1".into(), not_on_or_after: T0 + 300 } }
    fn cut<'a>(s: &'a str, from: &str, to: &str) -> &'a str { let a = s.find(from).unwrap(); &s[a..a + s[a..].find(to).unwrap() + to.len()] }

    #[test]
    fn good() {
        assert_eq!(run(SIGNED_ASSERTION), Ok(alice()));
        assert_eq!(run(SIGNED_RESPONSE), Ok(alice()));
        assert_eq!(run(SIGNED_BOTH), Ok(alice()));
        // Line breaks inside the base64, as some IdPs send it.
        let wrapped: String = encode(SIGNED_BOTH.as_bytes()).as_bytes().chunks(76).map(|l| format!("{}\r\n", std::str::from_utf8(l).unwrap())).collect();
        assert_eq!(verify(&wrapped, &rsa(), &expect(T0 + 299)), Ok(alice()));
        let ec = manual("https://sts.example.net/t1/", "https://login.example.net/saml2", EC_CERT).unwrap();
        let who = verify(&encode(SIGNED_EC.as_bytes()), &ec, &Expect { request_id: "_req2", ..expect(T0) }).unwrap();
        assert_eq!(who, Who { name_id: "Ab3_xyz".into(), name_id_format: "urn:oasis:names:tc:SAML:2.0:nameid-format:persistent".into(), email: Some("Bob@Example.com".into()), assertion_id: "_e1".into(), not_on_or_after: T0 + 3600 });
        // Several certificates, as during a change of keys.
        let both = Idp { certs: [OTHER_CERT, RSA_CERT].iter().map(|c| base64(&body(c)).unwrap()).collect(), ..rsa() };
        assert_eq!(verify(&encode(SIGNED_RESPONSE.as_bytes()), &both, &expect(T0)), Ok(alice()));
    }

    #[test]
    fn wrong_key() {
        for cert in [OTHER_CERT, EC_CERT] {
            let idp = Idp { certs: vec![base64(&body(cert)).unwrap()], ..rsa() };
            for v in [SIGNED_ASSERTION, SIGNED_RESPONSE, SIGNED_BOTH] { assert!(verify(&encode(v.as_bytes()), &idp, &expect(T0)).unwrap_err().contains("doesn't match the IdP certificate")) }
        }
        assert!(verify(&encode(SIGNED_ASSERTION.as_bytes()), &Idp { certs: vec![], ..rsa() }, &expect(T0)).unwrap_err().contains("no IdP certificate"));
        // The answer brings its own certificate, which counts for nothing.
        let ec = manual("https://sts.example.net/t1/", "https://login.example.net/saml2", RSA_CERT).unwrap();
        assert!(verify(&encode(SIGNED_EC.as_bytes()), &ec, &Expect { request_id: "_req2", ..expect(T0) }).unwrap_err().contains("doesn't match"));
    }

    #[test]
    fn changed_after_signing() {
        for v in [SIGNED_ASSERTION, SIGNED_RESPONSE, SIGNED_BOTH] { fails(&v.replace(">alice@example.com</saml:NameID>", ">admin@example.com</saml:NameID>"), "wrong digest") }
        fails(&SIGNED_RESPONSE.replace("PasswordProtectedTransport", "X509"), "wrong digest");
        fails(&SIGNED_RESPONSE.replace("<samlp:Status>", "<samlp:Status> "), "wrong digest");
        fails(&SIGNED_ASSERTION.replace("<saml:AttributeValue xsi:type=\"xs:string\">alice@", "<saml:AttributeValue xsi:type=\"xs:string\">mallory@"), "wrong digest");
        // SignedInfo itself, which the digest doesn't cover.
        fails(&SIGNED_ASSERTION.replace("<ds:SignedInfo>", "<ds:SignedInfo> "), "doesn't match");
        fails(&SIGNED_ASSERTION.replacen("rsa-sha256", "rsa-sha512", 1), "doesn't match");
        // An unsigned response around a signed assertion may still not contradict it.
        fails(&SIGNED_ASSERTION.replacen("<saml:Issuer>https://idp.example.org/</saml:Issuer>", "<saml:Issuer>https://evil.example/</saml:Issuer>", 1), "the response comes from https://evil.example/");
    }

    #[test]
    fn wrapping() {
        let assertion = cut(SIGNED_ASSERTION, "<saml:Assertion", "</saml:Assertion>");
        let sig = cut(assertion, "<ds:Signature", "</ds:Signature>");
        let evil = assertion.replace(sig, "").replace("_a1", "_evil").replace(">alice@example.com<", ">admin@example.com<");
        fails(&SIGNED_ASSERTION.replace("</samlp:Response>", &format!("{evil}</samlp:Response>")), "more than one assertion");
        fails(&SIGNED_ASSERTION.replace(assertion, &format!("<samlp:Extensions>{assertion}</samlp:Extensions>{evil}")), "more than one assertion");
        fails(&SIGNED_ASSERTION.replace(assertion, &format!("{evil}<samlp:Extensions>{assertion}</samlp:Extensions>")), "more than one assertion");
        fails(&SIGNED_RESPONSE.replace("</samlp:Response>", &format!("{evil}</samlp:Response>")), "more than one assertion");
        // The signed assertion moved, alone, into an unsigned outer response.
        let inner = SIGNED_ASSERTION.trim_start_matches("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        fails(&format!(r#"<samlp:Response xmlns:samlp="{PROTOCOL}" ID="_w" Version="2.0"><samlp:Status><samlp:StatusCode Value="{SUCCESS}"/></samlp:Status><samlp:Extensions>{inner}</samlp:Extensions></samlp:Response>"#), "isn't directly inside");
        // The assertion's signature moved to the response, around a changed assertion.
        let moved = SIGNED_ASSERTION.replace(sig, "").replacen("</saml:Issuer>", &format!("</saml:Issuer>{sig}"), 1).replace(">alice@example.com<", ">admin@example.com<");
        fails(&moved, "response signature: the signature is for another element");
        fails(&SIGNED_RESPONSE.replace("ID=\"_r1\"", "ID=\"_r2\""), "the signature is for another element");
        fails(&SIGNED_BOTH.replacen("URI=\"#_r1\"", "URI=\"#_a1\"", 1), "the signature is for another element");
        fails(&SIGNED_ASSERTION.replacen("</saml:Issuer>", "</saml:Issuer><samlp:Extensions><saml:X ID=\"_a1\"/></samlp:Extensions>", 1), "same ID twice");
        fails(&SIGNED_ASSERTION.replacen("</saml:Issuer>", &format!("</saml:Issuer><samlp:Extensions>{sig}</samlp:Extensions>"), 1), "unexpected place");
        fails(&SIGNED_ASSERTION.replace(sig, &format!("{sig}{sig}")), "more than one signature");
        fails(&SIGNED_ASSERTION.replace(sig, ""), "neither the response nor the assertion is signed");
        // Both signed: both must hold.
        fails(&SIGNED_BOTH.replace("eikVcOHg", "AikVcOHg"), "response signature: the signed content was changed");
        let a_sig = cut(cut(SIGNED_BOTH, "<saml:Assertion", "</saml:Assertion>"), "<ds:SignatureValue>", "</ds:SignatureValue>");
        fails(&SIGNED_BOTH.replace(a_sig, "<ds:SignatureValue>AAAA</ds:SignatureValue>"), "wrong digest");
        // The signature of the assertion with a second Object or Reference inside.
        fails(&SIGNED_ASSERTION.replace("</ds:KeyInfo>", "</ds:KeyInfo><ds:Object><saml:Assertion/></ds:Object>"), "more than one assertion");
        fails(&SIGNED_ASSERTION.replace("</ds:KeyInfo>", "</ds:KeyInfo><ds:Object/>"), "unexpected element in the signature");
        let reference = cut(sig, "<ds:Reference", "</ds:Reference>");
        fails(&SIGNED_ASSERTION.replace(reference, &format!("{reference}{reference}")), "more than one Reference");
    }

    #[test]
    fn comments_dont_cut_the_name() {
        let who = run(&SIGNED_ASSERTION.replace(">alice@example.com</saml:NameID>", ">alice@exa<!-- x -->mple.com</saml:NameID>")).unwrap();
        assert_eq!(who.name_id, "alice@example.com");
        let who = run(&SIGNED_BOTH.replace(">alice@example.com</saml:NameID>", ">alice@<!---->example.com<![CDATA[]]></saml:NameID>")).unwrap();
        assert_eq!(who.name_id, "alice@example.com");
        // An element in it changes what was signed.
        fails(&SIGNED_ASSERTION.replace(">alice@example.com</saml:NameID>", ">alice@example.com<x/></saml:NameID>"), "wrong digest");
    }

    #[test]
    fn times_and_places() {
        let x = |now| verify(&encode(SIGNED_ASSERTION.as_bytes()), &rsa(), &expect(now));
        assert!(x(T0 + 300).unwrap_err().contains("expired"));
        assert!(x(T0 + 10_000).unwrap_err().contains("expired"));
        assert!(x(T0 - 151).unwrap_err().contains("isn't valid yet"));
        assert_eq!(x(T0 - 149), Ok(alice()));
        assert!(x(i64::MAX).is_err() && x(i64::MIN).is_err());
        let with = |x: Expect| verify(&encode(SIGNED_ASSERTION.as_bytes()), &rsa(), &x);
        assert!(with(Expect { sp_entity: "https://other.example", ..expect(T0) }).unwrap_err().contains("the assertion is for https://chat.example.com, not for https://other.example"));
        assert!(with(Expect { acs: "https://other.example/acs", ..expect(T0) }).unwrap_err().contains("the response is meant for"));
        assert!(with(Expect { request_id: "_req9", ..expect(T0) }).unwrap_err().contains("answers another sign-in request"));
        // Without the unsigned checks on the response, those in the assertion still hold.
        let bare = SIGNED_ASSERTION.replacen(&format!(" Destination=\"{ACS}\" InResponseTo=\"_req1\""), "", 1);
        assert_eq!(verify(&encode(bare.as_bytes()), &rsa(), &expect(T0)), Ok(alice()));
        assert!(verify(&encode(bare.as_bytes()), &rsa(), &Expect { acs: "https://other.example/acs", ..expect(T0) }).unwrap_err().contains("the assertion is meant for"));
        assert!(verify(&encode(bare.as_bytes()), &rsa(), &Expect { request_id: "_req9", ..expect(T0) }).unwrap_err().contains("doesn't answer our sign-in request"));
        let other = Idp { entity: "https://idp2.example.org/".into(), ..rsa() };
        assert!(verify(&encode(bare.as_bytes()), &other, &expect(T0)).unwrap_err().contains("comes from https://idp.example.org/"));
    }

    #[test]
    fn refused_algorithms() {
        fails(&SIGNED_ASSERTION.replace("http://www.w3.org/2001/04/xmlenc#sha256", "http://www.w3.org/2000/09/xmldsig#sha1"), "SHA-1");
        fails(&SIGNED_ASSERTION.replace("http://www.w3.org/2001/04/xmldsig-more#rsa-sha256", "http://www.w3.org/2000/09/xmldsig#rsa-sha1"), "SHA-1");
        fails(&SIGNED_ASSERTION.replace("http://www.w3.org/2001/04/xmldsig-more#rsa-sha256", "http://www.w3.org/2000/09/xmldsig#hmac-sha1"), "unsupported signature method");
        fails(&SIGNED_ASSERTION.replacen("CanonicalizationMethod Algorithm=\"http://www.w3.org/2001/10/xml-exc-c14n#\"", "CanonicalizationMethod Algorithm=\"http://www.w3.org/2001/10/xml-exc-c14n#WithComments\"", 1), "unsupported canonicalization");
        fails(&SIGNED_ASSERTION.replacen("CanonicalizationMethod Algorithm=\"http://www.w3.org/2001/10/xml-exc-c14n#\"", "CanonicalizationMethod Algorithm=\"http://www.w3.org/TR/2001/REC-xml-c14n-20010315\"", 1), "unsupported canonicalization");
        fails(&SIGNED_ASSERTION.replace("<ds:Transform Algorithm=\"http://www.w3.org/2000/09/xmldsig#enveloped-signature\"/>", ""), "unsupported transforms");
        fails(&SIGNED_ASSERTION.replace("PrefixList=\"xs\"", &format!("PrefixList=\"{}\"", "xs ".repeat(17))), "too many prefixes");
        fails(&SIGNED_ASSERTION.replace("<ds:Transform Algorithm=\"http://www.w3.org/2000/09/xmldsig#enveloped-signature\"/>", "<ds:Transform Algorithm=\"http://www.w3.org/TR/1999/REC-xpath-19991116\"/>"), "unsupported transforms");
    }

    #[test]
    fn refused_documents() {
        let status = |code: &str, rest: &str| format!(r#"<samlp:Response xmlns:samlp="{PROTOCOL}" xmlns:saml="{ASSERTION}" ID="_r" Version="2.0"><samlp:Status><samlp:StatusCode Value="{code}"/></samlp:Status>{rest}</samlp:Response>"#);
        fails(&status(SUCCESS, "<saml:EncryptedAssertion><x/></saml:EncryptedAssertion>"), ENCRYPTED);
        fails(&status("urn:oasis:names:tc:SAML:2.0:status:Requester\"><samlp:StatusCode Value=\"urn:oasis:names:tc:SAML:2.0:status:RequestDenied\"/></samlp:StatusCode><samlp:StatusMessage>No\naccess</samlp:StatusMessage><x y=\"", ""), "the IdP refused the sign-in: Requester / RequestDenied: Noaccess");
        fails(&status(SUCCESS, ""), "no assertion");
        fails(&SIGNED_ASSERTION.replacen("?>", "?><!DOCTYPE r [<!ENTITY e \"x\">]>", 1), "DOCTYPE");
        fails(&SIGNED_ASSERTION.replacen("?>", "?><!ENTITY e \"x\">", 1), "DOCTYPE");
        fails(&SIGNED_ASSERTION.replacen("<saml:Subject>", "<saml:Subject><?php x?>", 1), "processing instructions");
        fails(&SIGNED_ASSERTION.replacen("<samlp:Status>", "<samlp:Status>&e;", 1), "unknown XML entity");
        fails(&format!("{SIGNED_ASSERTION}<x/>"), "malformed");
        fails(&SIGNED_ASSERTION.replacen("<?xml", "<!-- x --><?xml", 1), "processing instructions");
        fails(&format!("{}{}", "<a>".repeat(70), "</a>".repeat(70)), "too deep");
        fails(&format!("<a>{}</a>", "<b/>".repeat(6000)), "too large");
        fails(&format!("<a>{}</a>", "x".repeat(LARGEST)), "too large");
        assert!(verify(&"A".repeat(LARGEST * 2), &rsa(), &expect(T0)).unwrap_err().contains("too large"));
        assert!(verify("not base64!", &rsa(), &expect(T0)).unwrap_err().contains("base64"));
        assert!(verify(&encode(&[0xff, 0xfe]), &rsa(), &expect(T0)).unwrap_err().contains("UTF-8"));
        fails("<x/>", "isn't a SAML response");
    }

    #[test]
    fn malformed() {
        for x in ["", "<a>", "<a></b>", "<a b=c/>", "<a b='1' b='2'/>", "<a xmlns:p='u' xmlns:q='u' p:b='1' q:b='2'/>", "<a b='<'/>", "<p:a/>", "<a p:b='1'/>", "<a>&#0;</a>", "<a>&#xd800;</a>", "<a>&#x+41;</a>", "<a>&amp</a>",
            "<a/><b/>", "x<a/>", "<a b='1'c='2'/>", "<a xmlns:p=''/>", "<a xmlns:xmlns='u'/>", "<a xmlns:xml='u'/>", "<a><![CDATA[x</a>", "<a><!-- x </a>", "<1a/>", "<a:b:c xmlns:a='u'/>", "<a>\u{1}</a>", "<a", "<a b='1'", "</a>"] {
            assert!(parse(x).is_err(), "{x}");
        }
        let d = parse("\u{feff}<?xml version='1.0'?>\r\n<a xmlns='u' xmlns:p='v' p:x=' 1\t\r\n&#9;&#10;' xml:lang='en'><!-- c --><p:b>&lt;&#x5e9;&#1513;&apos;</p:b>\r</a>\n<!-- end -->\n").unwrap();
        assert!(d.is(0, "u", "a") && d.is(1, "v", "b"));
        assert_eq!(d.attr(0, "x"), None);
        assert_eq!(d.el(0).attrs.iter().map(|a| (a.ns.as_str(), a.value.as_str())).collect::<Vec<_>>(), [("v", " 1  \t\n"), (XML, "en")]);
        assert_eq!(d.text(1), "<\u{5e9}\u{5e9}'");
        assert_eq!(d.text(0), "\n");
    }

    #[test]
    fn nothing_panics() {
        let s = SIGNED_BOTH;
        for i in (0..s.len()).filter(|i| s.is_char_boundary(*i)) {
            assert!(run(&s[..i]).is_err() || i >= s.trim_end().len());
            if i % 7 != 0 { continue }
            for c in ["<", ">", "&", "\"", "'", "/", " ", "=", "x", ":", "<!--", "]]>"] { let _ = run(&format!("{}{c}{}", &s[..i], &s[i..])); }
        }
        for b in [&[0x30, 0x84, 0xff, 0xff, 0xff, 0xff][..], &[0x30], &[0x30, 0x80], &[0x30, 0x03, 0x30, 0x81], &[]] { assert!(key(b).is_none() && der(b).is_none_or(|d| d.1.len() <= b.len())) }
        let der = base64(&body(RSA_CERT)).unwrap();
        for i in 0..der.len() { assert!(key(&der[..i]).is_none()) }
        for s in ["", "2026", "2026-01-01T00:00:0", "2026-01-01T00:00:00.", "2026-13-01T00:00:00Z", "2026-01-01T00:00:00+0100", "2026-01-01T00:00:00+01:0x", "+026-01-01T00:00:00Z", "2026-01-01T00:00:00Zx", "２026-01-01T00:00:00Z"] { assert_eq!(seconds(s), None, "{s}") }
    }

    #[test]
    fn times() {
        assert_eq!(seconds("2026-01-01T00:00:00Z"), Some(T0));
        assert_eq!(seconds("2026-01-01T00:00:00.999999Z"), Some(T0));
        assert_eq!(seconds("2026-01-01T01:00:00+01:00"), Some(T0));
        assert_eq!(seconds("2025-12-31T23:00:00-01:00"), Some(T0));
        assert_eq!(seconds("2026-01-01T00:00:00"), Some(T0));
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(stamp(T0), "2026-01-01T00:00:00Z");
        assert_eq!(stamp(951_782_399), "2000-02-28T23:59:59Z");
        assert_eq!(stamp(951_782_400), "2000-02-29T00:00:00Z");
        for t in (-5_000_000_000i64..5_000_000_000).step_by(86_399_917) { assert_eq!(seconds(&stamp(t)), Some(t)) }
    }

    #[test]
    fn canonical_like_xmlsec() {
        // The expected bytes are what xmlsec1 1.3 digests for the same document and transforms.
        let doc = "<r xmlns=\"urn:d\" xmlns:a=\"urn:a\" xmlns:b=\"urn:b\" xmlns:u=\"urn:unused\"><x:s xmlns:x=\"urn:x\" ID=\"s1\" b:k=\"1\" a:k=\"2\" z=\"&#9;&quot;&lt;&gt;&#10;&#13;\t\n\" >\n<t xmlns=\"\">a &amp; b &gt; &#13;<![CDATA[c<d]]><!-- no -->\u{5e9}</t><ds:Signature xmlns:ds=\"http://www.w3.org/2000/09/xmldsig#\"><ds:SignedInfo/></ds:Signature><a:e/><y xmlns:x=\"urn:x2\" xml:lang=\"en\"><x:q/><z xmlns=\"urn:d\"/></y></x:s></r>";
        let d = parse(doc).unwrap();
        let sig = d.all(DS, "Signature").next().unwrap();
        let canonical = |list: &[&str]| { let mut out = vec![]; c14n(&d, 1, sig, &list.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &mut vec![], &mut out); String::from_utf8(out).unwrap() };
        assert_eq!(canonical(&[]), "<x:s xmlns:a=\"urn:a\" xmlns:b=\"urn:b\" xmlns:x=\"urn:x\" ID=\"s1\" z=\"&#x9;&quot;&lt;>&#xA;&#xD;  \" a:k=\"2\" b:k=\"1\">\n<t>a &amp; b &gt; &#xD;c&lt;d\u{5e9}</t><a:e></a:e><y xmlns=\"urn:d\" xml:lang=\"en\"><x:q xmlns:x=\"urn:x2\"></x:q><z></z></y></x:s>");
        assert_eq!(canonical(&["u", ""]), "<x:s xmlns=\"urn:d\" xmlns:a=\"urn:a\" xmlns:b=\"urn:b\" xmlns:u=\"urn:unused\" xmlns:x=\"urn:x\" ID=\"s1\" z=\"&#x9;&quot;&lt;>&#xA;&#xD;  \" a:k=\"2\" b:k=\"1\">\n<t xmlns=\"\">a &amp; b &gt; &#xD;c&lt;d\u{5e9}</t><a:e></a:e><y xml:lang=\"en\"><x:q xmlns:x=\"urn:x2\"></x:q><z></z></y></x:s>");
    }

    #[test]
    fn reads_metadata() {
        let cert = |c: &str| format!("<ds:KeyInfo><ds:X509Data><ds:X509Certificate>\n{}\n</ds:X509Certificate></ds:X509Data></ds:KeyInfo>", body(c));
        let m = format!(r#"<?xml version="1.0"?>
<md:EntitiesDescriptor xmlns:md="{METADATA}" xmlns:ds="{DS}">
  <md:EntityDescriptor entityID="https://sp.example.com"><md:SPSSODescriptor protocolSupportEnumeration="{PROTOCOL}"/></md:EntityDescriptor>
  <md:EntityDescriptor entityID=" https://idp.example.org/ ">
    <md:IDPSSODescriptor WantAuthnRequestsSigned="false" protocolSupportEnumeration="{PROTOCOL}">
      <md:KeyDescriptor use="encryption">{}</md:KeyDescriptor>
      <md:KeyDescriptor use="signing">{}</md:KeyDescriptor>
      <md:KeyDescriptor><KeyInfo xmlns="{DS}"><X509Data><X509Certificate>{}</X509Certificate></X509Data></KeyInfo></md:KeyDescriptor>
      <md:KeyDescriptor use="signing">{}</md:KeyDescriptor>
      <md:SingleSignOnService Binding="{REDIRECT}" Location="https://idp.example.org/redirect"/>
      <md:SingleSignOnService Binding="{POST}" Location="https://idp.example.org/post"/>
    </md:IDPSSODescriptor>
  </md:EntityDescriptor>
</md:EntitiesDescriptor>"#, cert(OTHER_CERT), cert(RSA_CERT), body(EC_CERT), cert(RSA_CERT));
        let der = |c: &str| base64(&body(c)).unwrap();
        assert_eq!(metadata(&m), Ok(Idp { entity: "https://idp.example.org/".into(), sso: "https://idp.example.org/post".into(), post: true, certs: vec![der(RSA_CERT), der(EC_CERT)] }));
        let single = format!(r#"<EntityDescriptor xmlns="{METADATA}" entityID="urn:idp"><IDPSSODescriptor><KeyDescriptor><s:KeyInfo xmlns:s="{DS}"><s:X509Data><s:X509Certificate>{}</s:X509Certificate></s:X509Data></s:KeyInfo></KeyDescriptor><SingleSignOnService Binding="{REDIRECT}" Location="https://idp.example.org/r"/></IDPSSODescriptor></EntityDescriptor>"#, body(EC_CERT));
        assert_eq!(metadata(&single), Ok(Idp { entity: "urn:idp".into(), sso: "https://idp.example.org/r".into(), post: false, certs: vec![der(EC_CERT)] }));
        assert!(metadata(&single.replace("https://idp.example.org/r", "javascript:alert(1)")).unwrap_err().contains("http(s)"));
        assert!(metadata(&single.replace(REDIRECT, "urn:oasis:names:tc:SAML:2.0:bindings:SOAP")).unwrap_err().contains("no sign-in address"));
        assert!(metadata(&single.replace(&body(EC_CERT), "AAAA")).unwrap_err().contains("no usable signing certificate"));
        assert!(metadata(&single.replace("entityID=\"urn:idp\"", "")).unwrap_err().contains("entity ID"));
        assert!(metadata(&m.replace("SPSSODescriptor", "IDPSSODescriptor")).unwrap_err().contains("more than one identity provider"));
        assert!(metadata(&m.replace(METADATA, "urn:x")).unwrap_err().contains("isn't SAML metadata"));
        assert!(metadata(&single.replace("<IDPSSODescriptor>", "<IDPSSODescriptor><!DOCTYPE x>")).unwrap_err().contains("DOCTYPE"));
    }

    #[test]
    fn pasted_certificates() {
        let der = base64(&body(RSA_CERT)).unwrap();
        assert_eq!(manual(" urn:idp ", "https://idp.example.org/sso", RSA_CERT).unwrap().certs, vec![der.clone()]);
        assert_eq!(manual("urn:idp", "https://idp.example.org/sso", &body(RSA_CERT)).unwrap().certs, vec![der]);
        assert_eq!(manual("urn:idp", "https://idp.example.org/sso", &format!("{RSA_CERT}\n{EC_CERT}\n")).unwrap().certs.len(), 2);
        assert!(manual("urn:idp", "https://idp.example.org/sso", "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----").unwrap_err().contains("BEGIN CERTIFICATE"));
        assert!(manual("urn:idp", "https://idp.example.org/sso", "AAAA").unwrap_err().contains("unsupported key"));
        assert!(manual("urn:idp", "https://idp.example.org/s so", RSA_CERT).is_err());
        assert!(manual("urn:idp", "ftp://idp.example.org/", RSA_CERT).is_err());
        assert!(manual("", "https://idp.example.org/", RSA_CERT).is_err());
        assert!(matches!(key(&base64(&body(EC_CERT)).unwrap()), Some((Kind::P256, [4, ..]))));
    }

    #[test]
    fn writes_requests() {
        let idp = Idp { sso: "https://idp.example.org/sso?a=1&b=\"2\"".into(), ..rsa() };
        let r = request("https://chat.example.com/<x>", ACS, &idp, "_abc", T0 + 61);
        assert!(r.contains("ID=\"_abc\"") && r.contains("IssueInstant=\"2026-01-01T00:01:01Z\"") && r.contains("Destination=\"https://idp.example.org/sso?a=1&amp;b=&quot;2&quot;\""));
        let d = parse(&r).unwrap();
        assert!(d.is(0, PROTOCOL, "AuthnRequest"));
        assert_eq!(d.attr(0, "Destination"), Some(idp.sso.as_str()));
        assert_eq!(d.attr(0, "AssertionConsumerServiceURL"), Some(ACS));
        assert_eq!(d.attr(0, "ProtocolBinding"), Some(POST));
        assert_eq!(d.text(d.one(0, ASSERTION, "Issuer").unwrap()), "https://chat.example.com/<x>");
        assert_eq!(d.attr(d.one(0, PROTOCOL, "NameIDPolicy").unwrap(), "Format"), Some(UNSPECIFIED));
    }

    #[test]
    fn found_in_review() {
        let ec = manual("https://sts.example.net/t1/", "https://login.example.net/saml2", EC_CERT).unwrap();
        assert!(verify(&encode(NO_AUTHN.as_bytes()), &ec, &Expect { request_id: "_req2", ..expect(T0) }).unwrap_err().contains("no AuthnStatement"));
        fails(NO_ASSERTION_ID, "no ID");
        for x in [Expect { request_id: "", ..expect(T0) }, Expect { acs: "", ..expect(T0) }, Expect { sp_entity: "", ..expect(T0) }] {
            assert!(verify(&encode(SIGNED_BOTH.as_bytes()), &rsa(), &x).unwrap_err().contains("no sign-in request"));
        }
        for bad in ["admin@example.com\u{200b}", "\u{430}dmin@example.com", "<svg/onload=alert(1)>@x"] { assert_eq!(email(bad), None, "{bad}") }
        assert_eq!(email("Bob@Example.com").as_deref(), Some("Bob@Example.com"));
        assert_eq!(seconds("2026-02-31T00:00:00Z"), None);
        assert_eq!(seconds("2024-02-29T00:00:00Z"), Some(1_709_164_800));
        assert_eq!(seconds("2026-01-01T00:00:00+99:99"), None);
        // Many namespace declarations are refused before any work on them.
        let some: String = (0..30).map(|i| format!(" xmlns:p{i}=\"urn:{i}\"")).collect();
        let e = parse(&format!("{}{}", format!("<a{some}>").repeat(9), "</a>".repeat(9))).err().unwrap();
        assert!(e.contains("namespace declarations"), "{e}");
    }
}
