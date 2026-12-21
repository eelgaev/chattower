//! Signing in with passkeys: the checks of a WebAuthn (Level 3) relying party.
//!
//! We ask browsers for attestation "none", so attestation statements are never checked: a passkey proves
//! it is the same one as before, not who made it. Any format is accepted and its statement skipped; the
//! AAGUID is only a hint which app or device holds the passkey, as nothing vouches for it.
//!
//! Stored public keys are one byte for the algorithm, then the key as ring takes it: 1 and the 65 byte
//! P-256 point (ES256), 2 and the 32 byte Ed25519 key (EdDSA), or 3 and an RSAPublicKey in DER (RS256).

use ring::{digest, signature::{self, UnparsedPublicKey, VerificationAlgorithm}};
use serde_json::Value;

pub const MAX_CLIENT_DATA: usize = 4 * 1024;
pub const MAX_ATTESTATION: usize = 64 * 1024;
const MAX_AUTH_DATA: usize = 16 * 1024;
/// An RSA-8192 signature, the largest ring checks.
const MAX_SIGNATURE: usize = 1024;
/// The longest credential id WebAuthn allows.
pub const MAX_ID: usize = 1023;
/// Our CBOR reader takes no more than this: attestation statements need about ten items and three levels.
const MAX_DEPTH: u8 = 8;
const MAX_ITEMS: usize = 500;
// Flags in the authenticator data: user present, user verified, backup eligible, backed up, attested credential, extensions.
const UP: u8 = 1;
const UV: u8 = 4;
const BE: u8 = 8;
const BS: u8 = 16;
const AT: u8 = 64;
const ED: u8 = 128;
const ES256: u8 = 1;
const EDDSA: u8 = 2;
const RS256: u8 = 3;
/// Algorithms to offer in `pubKeyCredParams`, best first.
pub const ALGORITHMS: [i32; 3] = [-8, -7, -257];

/// A new passkey, to store with the account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credential { pub id: Vec<u8>, pub aaguid: [u8; 16], pub public_key: Vec<u8>, pub sign_count: u32, pub user_verified: bool, pub backup_eligible: bool }

/// What was stored for a passkey.
#[derive(Debug, Clone, Copy)]
pub struct Stored<'a> { pub public_key: &'a [u8], pub sign_count: u32 }

/// What the browser signs. It's sent along with the options and kept by the server until the answer comes.
pub fn challenge() -> [u8; 32] { crate::auth::random() }

/// Base64url without padding, how WebAuthn writes bytes in JSON.
pub fn base64url(b: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, &x)| n | u32::from(x) << (16 - 8 * i));
        for i in 0..=c.len() { s.push(char::from(*ABC.get((n >> (18 - 6 * i)) as usize & 63).unwrap_or(&b'A'))) }
    }
    s
}

fn sha256(b: &[u8]) -> digest::Digest { digest::digest(&digest::SHA256, b) }

/// Checks a new passkey (WebAuthn 7.1). `challenge` is the one sent, `origin` the site's address like
/// `https://chat.example.com` and `rp_id` its host name. Whether the user was verified is in the answer.
pub fn register(client_data_json: &[u8], attestation_object: &[u8], challenge: &[u8], origin: &str, rp_id: &str) -> Result<Credential, &'static str> {
    client_data(client_data_json, "webauthn.create", challenge, origin)?;
    if attestation_object.len() > MAX_ATTESTATION { return Err("too_large") }
    let Some(Cbor::Map(m)) = cbor(attestation_object) else { return Err("bad_attestation") };
    let (Some(Cbor::Text(_)), Some(Cbor::Map(_)), Some(&Cbor::Bytes(data))) = (get(&m, &Cbor::Text("fmt")), get(&m, &Cbor::Text("attStmt")), get(&m, &Cbor::Text("authData"))) else { return Err("bad_attestation") };
    let a = auth_data(data, rp_id)?;
    if a.flags & AT == 0 { return Err("no_credential") }
    let bad = "bad_auth_data";
    let (aaguid, rest) = a.rest.split_first_chunk::<16>().ok_or(bad)?;
    let (len, rest) = rest.split_first_chunk::<2>().ok_or(bad)?;
    let len = usize::from(u16::from_be_bytes(*len));
    if len == 0 || len > MAX_ID { return Err(bad) }
    let (id, rest) = rest.split_at_checked(len).ok_or(bad)?;
    let mut r = Reader { rest, items: 0 };
    let key = r.item(0).ok_or(bad)?;
    // Extensions follow the key only when the flag says so.
    if (a.flags & ED != 0 && !matches!(r.item(0), Some(Cbor::Map(_)))) || !r.rest.is_empty() { return Err(bad) }
    Ok(Credential { id: id.to_vec(), aaguid: *aaguid, public_key: cose(&key)?, sign_count: a.count, user_verified: a.flags & UV != 0, backup_eligible: a.flags & BE != 0 })
}

/// Checks a sign-in (WebAuthn 7.2) and gives the new signature counter to store.
/// `need_user_verified` is for when the passkey replaces the password, not only adds to it.
#[allow(clippy::too_many_arguments)]
pub fn verify(c: &Stored, client_data_json: &[u8], authenticator_data: &[u8], signature: &[u8], challenge: &[u8], origin: &str, rp_id: &str, need_user_verified: bool) -> Result<u32, &'static str> {
    client_data(client_data_json, "webauthn.get", challenge, origin)?;
    if authenticator_data.len() > MAX_AUTH_DATA || signature.len() > MAX_SIGNATURE { return Err("too_large") }
    let a = auth_data(authenticator_data, rp_id)?;
    if need_user_verified && a.flags & UV == 0 { return Err("not_verified") }
    let (&kind, key) = c.public_key.split_first().ok_or("unsupported_key")?;
    let alg: &'static dyn VerificationAlgorithm = match kind {
        ES256 => &signature::ECDSA_P256_SHA256_ASN1,
        EDDSA => &signature::ED25519,
        RS256 => &signature::RSA_PKCS1_2048_8192_SHA256,
        _ => return Err("unsupported_key"),
    };
    let mut signed = Vec::with_capacity(authenticator_data.len() + 32);
    signed.extend_from_slice(authenticator_data);
    signed.extend_from_slice(sha256(client_data_json).as_ref());
    UnparsedPublicKey::new(alg, key).verify(&signed, signature).map_err(|_| "bad_signature")?;
    // Passkeys that sync between devices count nothing. One that counts and goes back may have been copied.
    if (a.count != 0 || c.sign_count != 0) && a.count <= c.sign_count { return Err("cloned_key") }
    Ok(a.count)
}

/// What the browser says it did: the kind of request, for which challenge and which site, not in a frame of another site.
fn client_data(json: &[u8], kind: &str, challenge: &[u8], origin: &str) -> Result<(), &'static str> {
    if json.len() > MAX_CLIENT_DATA { return Err("too_large") }
    let v: Value = serde_json::from_slice(json).map_err(|_| "bad_client_data")?;
    let text = |k| v.get(k).and_then(Value::as_str);
    if text("type") != Some(kind) { return Err("wrong_type") }
    if text("challenge") != Some(base64url(challenge).as_str()) { return Err("wrong_challenge") }
    if text("origin") != Some(origin) { return Err("wrong_origin") }
    match v.get("crossOrigin") { None | Some(Value::Bool(false)) => Ok(()), _ => Err("cross_origin") }
}

struct AuthData<'a> { flags: u8, count: u32, rest: &'a [u8] }

/// The start of the authenticator data: for which site, the flags and the signature counter.
fn auth_data<'a>(d: &'a [u8], rp_id: &str) -> Result<AuthData<'a>, &'static str> {
    let bad = "bad_auth_data";
    let (hash, d) = d.split_first_chunk::<32>().ok_or(bad)?;
    let (&flags, d) = d.split_first().ok_or(bad)?;
    let (count, rest) = d.split_first_chunk::<4>().ok_or(bad)?;
    if hash.as_slice() != sha256(rp_id.as_bytes()).as_ref() { return Err("wrong_rp") }
    if flags & UP == 0 { return Err("not_present") }
    if flags & BS != 0 && flags & BE == 0 { return Err(bad) }
    Ok(AuthData { flags, count: u32::from_be_bytes(*count), rest })
}

/// The public key (RFC 9053, and RFC 9864 for the newer numbers of ES256 and Ed25519), in our stored form.
fn cose(k: &Cbor) -> Result<Vec<u8>, &'static str> {
    let no = "unsupported_key";
    let Cbor::Map(m) = k else { return Err(no) };
    let int = |n: i128| get(m, &Cbor::Int(n));
    let bytes = |n: i128, len: usize| match int(n) { Some(&Cbor::Bytes(b)) if b.len() == len => Ok(b), _ => Err(no) };
    match (int(1), int(3), int(-1)) {
        (Some(Cbor::Int(2)), Some(Cbor::Int(-7 | -9)), Some(Cbor::Int(1))) => Ok([&[ES256, 4], bytes(-2, 32)?, bytes(-3, 32)?].concat()),
        (Some(Cbor::Int(1)), Some(Cbor::Int(-8 | -19)), Some(Cbor::Int(6))) => Ok([&[EDDSA], bytes(-2, 32)?].concat()),
        (Some(Cbor::Int(3)), Some(Cbor::Int(-257)), Some(&Cbor::Bytes(n))) => match int(-2) { Some(&Cbor::Bytes(e)) => rsa(n, e), _ => Err(no) },
        _ => Err(no),
    }
}

/// 3 and an RSAPublicKey (RFC 8017 A.1.1) in DER. Keys under 2048 bits are refused, as NIST no longer allows them.
fn rsa(n: &[u8], e: &[u8]) -> Result<Vec<u8>, &'static str> {
    let (n, e) = (unpad(n), unpad(e));
    let bits = n.first().map_or(0, |f| n.len() * 8 - f.leading_zeros() as usize);
    if bits < 2048 { return Err("weak_key") }
    // What ring takes: up to 8192 bits, and an odd exponent from 3 to 2^33 - 1.
    if bits > 8192 || e.len() > 4 || e == [1] || e.last().is_none_or(|l| l & 1 == 0) { return Err("unsupported_key") }
    let body = [der_int(n), der_int(e)].concat();
    Ok([&[RS256][..], &der_head(0x30, body.len()), &body].concat())
}

fn unpad(b: &[u8]) -> &[u8] { b.get(b.iter().take_while(|x| **x == 0).count()..).unwrap_or_default() }

fn der_head(tag: u8, len: usize) -> Vec<u8> {
    let l = len.to_be_bytes();
    let l = unpad(&l);
    if len < 128 { vec![tag, len as u8] } else { [&[tag, 0x80 | l.len() as u8], l].concat() }
}

/// A positive INTEGER: a zero byte in front when the first bit is set.
fn der_int(b: &[u8]) -> Vec<u8> {
    let zero = b.first().is_some_and(|f| f & 0x80 != 0);
    let mut out = der_head(2, b.len() + usize::from(zero));
    if zero { out.push(0) }
    out.extend_from_slice(b);
    out
}

/// What our CBOR reader understands (RFC 8949): integers, strings, arrays, maps with integer or text keys,
/// true, false and null. Lengths must be given (no streaming), and there are no tags or floats.
#[derive(Debug, PartialEq)]
enum Cbor<'a> { Int(i128), Bytes(&'a [u8]), Text(&'a str), Array(Vec<Cbor<'a>>), Map(Vec<(Cbor<'a>, Cbor<'a>)>), Bool(bool), Null }

fn get<'m, 'a>(m: &'m [(Cbor<'a>, Cbor<'a>)], k: &Cbor) -> Option<&'m Cbor<'a>> { m.iter().find(|(x, _)| x == k).map(|(_, v)| v) }

/// One item that must fill all of `b`.
fn cbor(b: &[u8]) -> Option<Cbor<'_>> {
    let mut r = Reader { rest: b, items: 0 };
    let v = r.item(0)?;
    r.rest.is_empty().then_some(v)
}

struct Reader<'a> { rest: &'a [u8], items: usize }

impl<'a> Reader<'a> {
    fn take(&mut self, n: u64) -> Option<&'a [u8]> {
        let (a, b) = self.rest.split_at_checked(usize::try_from(n).ok()?)?;
        self.rest = b;
        Some(a)
    }

    fn item(&mut self, depth: u8) -> Option<Cbor<'a>> {
        self.items += 1;
        if depth > MAX_DEPTH || self.items > MAX_ITEMS { return None }
        let (&b, rest) = self.rest.split_first()?;
        self.rest = rest;
        let small = b & 31;
        let n = match small { 0..=23 => u64::from(small), 24..=27 => self.take(1 << (small - 24))?.iter().fold(0, |n, &x| n << 8 | u64::from(x)), _ => return None };
        // Every item takes at least a byte, so a count larger than what's left is a lie, and nothing is reserved for it.
        let room = n <= self.rest.len() as u64;
        Some(match b >> 5 {
            0 => Cbor::Int(i128::from(n)),
            1 => Cbor::Int(-1 - i128::from(n)),
            2 => Cbor::Bytes(self.take(n)?),
            3 => Cbor::Text(std::str::from_utf8(self.take(n)?).ok()?),
            4 if room => Cbor::Array((0..n).map(|_| self.item(depth + 1)).collect::<Option<_>>()?),
            5 if room => {
                let mut m: Vec<(Cbor, Cbor)> = Vec::new();
                for _ in 0..n {
                    let k = self.item(depth + 1)?;
                    if !matches!(k, Cbor::Int(_) | Cbor::Text(_)) || get(&m, &k).is_some() { return None }
                    let v = self.item(depth + 1)?;
                    m.push((k, v));
                }
                Cbor::Map(m)
            }
            7 => match small { 20 => Cbor::Bool(false), 21 => Cbor::Bool(true), 22 => Cbor::Null, _ => return None },
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{rand::SystemRandom, signature::{EcdsaKeyPair, Ed25519KeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING}};

    const RP: &str = "chat.example";
    const ORIGIN: &str = "https://chat.example";

    /// A small CBOR writer, separate from the reader it tests.
    enum W<'a> { I(i64), B(&'a [u8]), T(&'a str), A(Vec<W<'a>>), M(Vec<(W<'a>, W<'a>)>) }
    fn head(out: &mut Vec<u8>, major: u8, n: u64) {
        let m = major << 5;
        match n {
            0..=23 => out.push(m | n as u8),
            24..=0xff => out.extend([m | 24, n as u8]),
            0x100..=0xffff => { out.push(m | 25); out.extend((n as u16).to_be_bytes()) }
            0x10000..=0xffff_ffff => { out.push(m | 26); out.extend((n as u32).to_be_bytes()) }
            _ => { out.push(m | 27); out.extend(n.to_be_bytes()) }
        }
    }
    fn enc(w: &W, out: &mut Vec<u8>) {
        match w {
            W::I(i) if *i >= 0 => head(out, 0, *i as u64),
            W::I(i) => head(out, 1, (-1 - *i) as u64),
            W::B(b) => { head(out, 2, b.len() as u64); out.extend_from_slice(b) }
            W::T(t) => { head(out, 3, t.len() as u64); out.extend_from_slice(t.as_bytes()) }
            W::A(a) => { head(out, 4, a.len() as u64); for x in a { enc(x, out) } }
            W::M(m) => { head(out, 5, m.len() as u64); for (k, v) in m { enc(k, out); enc(v, out) } }
        }
    }
    fn bytes(w: &W) -> Vec<u8> { let mut v = Vec::new(); enc(w, &mut v); v }

    fn cose_ec2(point: &[u8]) -> Vec<u8> { bytes(&W::M(vec![(W::I(1), W::I(2)), (W::I(3), W::I(-7)), (W::I(-1), W::I(1)), (W::I(-2), W::B(&point[1..33])), (W::I(-3), W::B(&point[33..]))])) }
    fn cose_okp(x: &[u8]) -> Vec<u8> { bytes(&W::M(vec![(W::I(1), W::I(1)), (W::I(3), W::I(-8)), (W::I(-1), W::I(6)), (W::I(-2), W::B(x))])) }
    fn cose_rsa(n: &[u8], e: &[u8]) -> Vec<u8> { bytes(&W::M(vec![(W::I(1), W::I(3)), (W::I(3), W::I(-257)), (W::I(-1), W::B(n)), (W::I(-2), W::B(e))])) }

    fn auth(rp: &str, flags: u8, count: u32, attested: Option<(&[u8], &[u8])>) -> Vec<u8> {
        let mut d = sha256(rp.as_bytes()).as_ref().to_vec();
        d.push(flags | if attested.is_some() { AT } else { 0 });
        d.extend(count.to_be_bytes());
        if let Some((id, key)) = attested {
            d.extend([7u8; 16]);
            d.extend((id.len() as u16).to_be_bytes());
            d.extend_from_slice(id);
            d.extend_from_slice(key);
        }
        d
    }
    fn attestation(fmt: &str, data: &[u8]) -> Vec<u8> { bytes(&W::M(vec![(W::T("fmt"), W::T(fmt)), (W::T("attStmt"), W::M(vec![])), (W::T("authData"), W::B(data))])) }
    fn client(kind: &str, ch: &[u8], origin: &str, extra: &str) -> Vec<u8> { format!(r#"{{"type":"{kind}","challenge":"{}","origin":"{origin}"{extra}}}"#, base64url(ch)).into_bytes() }

    trait Signer { fn public(&self) -> Vec<u8>; fn sign(&self, m: &[u8]) -> Vec<u8>; }
    struct Ec(EcdsaKeyPair);
    struct Ed(Ed25519KeyPair);
    impl Signer for Ec {
        fn public(&self) -> Vec<u8> { cose_ec2(self.0.public_key().as_ref()) }
        fn sign(&self, m: &[u8]) -> Vec<u8> { self.0.sign(&SystemRandom::new(), m).unwrap().as_ref().to_vec() }
    }
    impl Signer for Ed {
        fn public(&self) -> Vec<u8> { cose_okp(self.0.public_key().as_ref()) }
        fn sign(&self, m: &[u8]) -> Vec<u8> { self.0.sign(m).as_ref().to_vec() }
    }
    fn ec() -> Ec {
        let rng = SystemRandom::new();
        let p = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        Ec(EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, p.as_ref(), &rng).unwrap())
    }
    fn ed() -> Ed { Ed(Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap().as_ref()).unwrap()) }

    fn signed(k: &dyn Signer, data: &[u8], cd: &[u8]) -> Vec<u8> { k.sign(&[data, sha256(cd).as_ref()].concat()) }

    /// Registers a key, then signs in with it under various changes.
    fn round_trip(k: &dyn Signer, want_kind: u8) {
        let ch = challenge();
        let id = [9u8; 64];
        let key = k.public();
        let att = attestation("none", &auth(RP, UP | UV | BE, 0, Some((&id, &key))));
        let cd = client("webauthn.create", &ch, ORIGIN, r#","crossOrigin":false"#);
        let c = register(&cd, &att, &ch, ORIGIN, RP).unwrap();
        assert_eq!((c.id.as_slice(), c.aaguid, c.public_key[0], c.sign_count, c.user_verified, c.backup_eligible), (&id[..], [7; 16], want_kind, 0, true, true));
        let s = Stored { public_key: &c.public_key, sign_count: 0 };

        let ch = challenge();
        let cd = client("webauthn.get", &ch, ORIGIN, "");
        let go = |s: &Stored, cd: &[u8], data: &[u8], sig: &[u8], uv| verify(s, cd, data, sig, &ch, ORIGIN, RP, uv);
        let data = auth(RP, UP | UV, 0, None);
        let sig = signed(k, &data, &cd);
        assert_eq!(go(&s, &cd, &data, &sig, true), Ok(0));
        assert_eq!(verify(&s, &cd, &data, &sig, &ch, "https://evil.example", RP, true), Err("wrong_origin"));
        assert_eq!(verify(&s, &cd, &data, &sig, &challenge(), ORIGIN, RP, true), Err("wrong_challenge"));
        let mut bad = sig.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert_eq!(go(&s, &cd, &data, &bad, true), Err("bad_signature"));
        assert_eq!(go(&s, &cd, &data, &sig[..sig.len() - 1], true), Err("bad_signature"));
        assert_eq!(go(&s, &cd, &data, &[], true), Err("bad_signature"));
        // Signed for another challenge.
        assert_eq!(go(&s, &client("webauthn.get", &ch, ORIGIN, r#","x":1"#), &data, &sig, true), Err("bad_signature"));
        let other = auth(RP, UP | UV | BE, 0, None);
        assert_eq!(go(&s, &cd, &other, &sig, true), Err("bad_signature"));
        // Wrong type, cross-origin, wrong site: refused before the signature is looked at.
        let cdc = client("webauthn.create", &ch, ORIGIN, "");
        assert_eq!(go(&s, &cdc, &data, &signed(k, &data, &cdc), true), Err("wrong_type"));
        let cdx = client("webauthn.get", &ch, ORIGIN, r#","crossOrigin":true,"topOrigin":"https://evil.example""#);
        assert_eq!(go(&s, &cdx, &data, &signed(k, &data, &cdx), true), Err("cross_origin"));
        let d = auth("evil.example", UP | UV, 0, None);
        assert_eq!(go(&s, &cd, &d, &signed(k, &d, &cd), true), Err("wrong_rp"));
        assert_eq!(verify(&s, &cd, &data, &sig, &ch, ORIGIN, "evil.example", true), Err("wrong_rp"));
        let d = auth(RP, UV, 0, None);
        assert_eq!(go(&s, &cd, &d, &signed(k, &d, &cd), false), Err("not_present"));
        let d = auth(RP, UP, 0, None);
        let sig_up = signed(k, &d, &cd);
        assert_eq!(go(&s, &cd, &d, &sig_up, true), Err("not_verified"));
        assert_eq!(go(&s, &cd, &d, &sig_up, false), Ok(0));
        // Counters.
        let d = auth(RP, UP, 5, None);
        let sig5 = signed(k, &d, &cd);
        assert_eq!(go(&s, &cd, &d, &sig5, false), Ok(5));
        assert_eq!(go(&Stored { sign_count: 4, ..s }, &cd, &d, &sig5, false), Ok(5));
        assert_eq!(go(&Stored { sign_count: 5, ..s }, &cd, &d, &sig5, false), Err("cloned_key"));
        assert_eq!(go(&Stored { sign_count: 6, ..s }, &cd, &d, &sig5, false), Err("cloned_key"));
        assert_eq!(go(&Stored { sign_count: 6, ..s }, &cd, &data, &sig, true), Err("cloned_key"), "went back to zero");
        // Another key of the same kind.
        let mut other = c.public_key.clone();
        other[10] ^= 1;
        assert!(go(&Stored { public_key: &other, sign_count: 0 }, &cd, &data, &sig, true).is_err());
        // Truncated data never panics.
        for i in 0..data.len() { assert!(go(&s, &cd, &data[..i], &sig, true).is_err()) }
        for i in 0..cd.len() { assert!(go(&s, &cd[..i], &data, &sig, true).is_err()) }
        for i in 0..c.public_key.len() { assert!(go(&Stored { public_key: &c.public_key[..i], sign_count: 0 }, &cd, &data, &sig, true).is_err()) }
    }

    #[test]
    fn es256() { round_trip(&ec(), ES256) }

    #[test]
    fn ed25519() { round_trip(&ed(), EDDSA) }

    // Made once with Python's cryptography package, so the signed message, the DER and the CBOR are
    // checked against something other than ring and this file.
    const RSA_N: &str = "a950905a8664589dd789ceea259faa3193a82c3dbf026bfa2d9dd7b715157af7c9e214e377b38ce707f374eaccec4ce28cf192c23e3422e9798d8857161850d42d5250e9998599f04fc8349bdfedc877d14526b2f4ccca4c9c60185d4fb37228e0d3624edd8f5f8306f8583a6e26a65e4c47d4ef92422580feed5d0c0f04adca13371c90c6b569d898234926d98527899b2bf3219f90f9accbf726c9f4e1756454e592c48ca574d58865bc5c036fcaff649522cbd3ddf34d5a5b449b561065eb3ba373210273c9f62675e7991336d41815dfb937b373505cfa4dd4c2dc78e05ece573b3e74ae7b5e3653eb1c1d038c3738326f02ebeff6c0bde98d885f5e854b";
    const RSA_E: &str = "010001";
    const RSA_SIG: &str = "96ddfbc49ca903fa66cd695ade27b086a2cc2007855693af9b519313a07cb99661bcf1e7194297f0162520451f44cf5478a6356c406af2000dcb1da783a77054186d9da61d13087bb62377c35cc68a6754ec2d1e806289b6854c4d8bceb1762df433c34eb14c6786f2ef5f10d839d19de9941dff56d54c740983b841e15d4df2954ced20496828a2b91be1c51bfce7e0d3000236b7d3974814b18d9b240b27ebbd8c7eef51b9cc57721f70ea7d4574459485a5f1a6dc93b81534ba1343404f5eece1757444c31555c900781c6e61cc156825ffe8e6c93ae56de3601633b1cf8dc2bf23ad3b775102fc77f980527f8c7afb7de310e713535df1f791d80aa68803";
    const P256_XY: &str = "d5fec8ca4ab115177f8f0e1a77cf09cd80241daabfffa3cab9fc5658b0961e025d057555d4cd54d895030c24afe67d48b84258001c4ecbebbef03e949656f13b";
    const P256_SIG: &str = "3045022100a4f4cae7defacfb064fdeb260ef0c1811988dde3600e6489fcfe25760f8e28ac02202b5d1289f0e25e4d68b06ea062ca11aaffd194b09b3515bad5721a460a689bc1";
    const ED25519_X: &str = "aa345df81ef3c6cccbd342a54d1471f2dc2044fb8e6d3099a94b2f0f5e632a7f";
    const ED25519_SIG: &str = "85f90d5c9bf9749b7b31c481cc939bd5b7d354495344e831837661edaa1cb29843e0c912fbd9f5ba034b8b580e308290712586f5385a984e8fffdaa6d345a500";
    const AUTH_DATA: &str = "8d2eb32d9070185cf9eb966f525c6ec6573a43b98ab110419db9d28f33b34e380500000007";
    const GET_CLIENT_DATA: &str = r#"{"type":"webauthn.get","challenge":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8","origin":"https://chat.example","crossOrigin":false,"other_keys_can_be_added_here":"do not compare clientDataJSON against a template. See https://goo.gl/yabPex"}"#;
    const CREATE_CLIENT_DATA: &str = r#"{"type":"webauthn.create","challenge":"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8","origin":"https://chat.example","crossOrigin":false}"#;
    const PACKED_ATTESTATION: &str = "a363666d74667061636b65646761747453746d74a363616c67390100637369675901004564a46ad94f98066b7ac888620ecc3dbbc4b73e2628aef0135304b2f2c66d58660a6d5daed33fa30aae14cc2d01ee7454e99caf0c2d219fafda24c5f978f9191e20acc8049c8f664cd38aca119c2e0c87a7485f3fb7961e954fc6af9c6320ebc5839232cd98e0730215fd9fbc9d99390bb8e35bc15aad56169803bf893a0cb7e7b5375c793d768a9dfd1da2d3df0bc7b191636a920a2393662684cb3439e72a8311317cdf4a03214401b235c3cd9f4dcec8fa86b52e6784fb2dcf68271459c2ac1b55c7e75f65c64fb4514b5c94ced2aadb67e8cf735393aa0ffeaf188e4bcbe58b0e3f8d309519f6cd18c592fe763bd26acda533d8da04d8f164d172b946a5637835638159012e30820000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000006861757468446174615901588d2eb32d9070185cf9eb966f525c6ec6573a43b98ab110419db9d28f33b34e384500000001fbfc3007154e4ecc8c0b6e020557d7bd00117061636b65642063726564656e7469616ca401030339010020590100a950905a8664589dd789ceea259faa3193a82c3dbf026bfa2d9dd7b715157af7c9e214e377b38ce707f374eaccec4ce28cf192c23e3422e9798d8857161850d42d5250e9998599f04fc8349bdfedc877d14526b2f4ccca4c9c60185d4fb37228e0d3624edd8f5f8306f8583a6e26a65e4c47d4ef92422580feed5d0c0f04adca13371c90c6b569d898234926d98527899b2bf3219f90f9accbf726c9f4e1756454e592c48ca574d58865bc5c036fcaff649522cbd3ddf34d5a5b449b561065eb3ba373210273c9f62675e7991336d41815dfb937b373505cfa4dd4c2dc78e05ece573b3e74ae7b5e3653eb1c1d038c3738326f02ebeff6c0bde98d885f5e854b2143010001";

    #[test]
    fn made_elsewhere() {
        let ch: Vec<u8> = (0..32).collect();
        for (cose, sig) in [(cose_rsa(&hex(RSA_N), &hex(RSA_E)), RSA_SIG), (cose_ec2(&[&[4], hex(P256_XY).as_slice()].concat()), P256_SIG), (cose_okp(&hex(ED25519_X)), ED25519_SIG)] {
            let att = attestation("none", &auth(RP, UP, 0, Some((b"made elsewhere", &cose))));
            let c = register(&client("webauthn.create", &ch, ORIGIN, ""), &att, &ch, ORIGIN, RP).unwrap();
            assert!(!c.user_verified && !c.backup_eligible);
            let s = Stored { public_key: &c.public_key, sign_count: 3 };
            let (data, sig) = (hex(AUTH_DATA), hex(sig));
            assert_eq!(verify(&s, GET_CLIENT_DATA.as_bytes(), &data, &sig, &ch, ORIGIN, RP, true), Ok(7));
            assert_eq!(verify(&s, GET_CLIENT_DATA.as_bytes(), &data, &sig[1..], &ch, ORIGIN, RP, true), Err("bad_signature"));
        }
        // A whole attestation object with a "packed" statement and certificate chain, which is skipped.
        let c = register(CREATE_CLIENT_DATA.as_bytes(), &hex(PACKED_ATTESTATION), &ch, ORIGIN, RP).unwrap();
        assert_eq!((c.id, c.sign_count, c.user_verified, c.public_key[0]), (b"packed credential".to_vec(), 1, true, RS256));
        assert_eq!(verify(&Stored { public_key: &c.public_key, sign_count: 1 }, GET_CLIENT_DATA.as_bytes(), &hex(AUTH_DATA), &hex(RSA_SIG), &ch, ORIGIN, RP, true), Ok(7));
    }

    fn hex(s: &str) -> Vec<u8> { (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect() }

    #[test]
    fn registration_refused() {
        let k = ec();
        let key = k.public();
        let ch = challenge();
        let cd = client("webauthn.create", &ch, ORIGIN, "");
        let reg = |cd: &[u8], att: &[u8]| register(cd, att, &ch, ORIGIN, RP);
        let good = |flags| attestation("packed", &auth(RP, flags, 0, Some((b"id", &key))));
        assert!(reg(&cd, &good(UP)).is_ok());
        assert_eq!(reg(&client("webauthn.get", &ch, ORIGIN, ""), &good(UP)), Err("wrong_type"));
        assert_eq!(reg(&client("webauthn.create", &challenge(), ORIGIN, ""), &good(UP)), Err("wrong_challenge"));
        assert_eq!(reg(&client("webauthn.create", &ch, "https://chat.example.evil", ""), &good(UP)), Err("wrong_origin"));
        assert_eq!(reg(&client("webauthn.create", &ch, "http://chat.example", ""), &good(UP)), Err("wrong_origin"));
        assert_eq!(reg(&client("webauthn.create", &ch, ORIGIN, r#","crossOrigin":true"#), &good(UP)), Err("cross_origin"));
        assert_eq!(reg(&client("webauthn.create", &ch, ORIGIN, r#","crossOrigin":"no""#), &good(UP)), Err("cross_origin"));
        assert_eq!(reg(&format!(r#"{{"type":"webauthn.create","challenge":"{}=","origin":"{ORIGIN}"}}"#, base64url(&ch)).into_bytes(), &good(UP)), Err("wrong_challenge"));
        assert_eq!(reg(b"[]", &good(UP)), Err("wrong_type"));
        assert_eq!(reg(b"{", &good(UP)), Err("bad_client_data"));
        assert_eq!(reg(&[b' '; 5000], &good(UP)), Err("too_large"));
        assert_eq!(register(&cd, &good(UP), &ch, ORIGIN, "evil.example"), Err("wrong_rp"));
        assert_eq!(reg(&cd, &good(UV)), Err("not_present"));
        assert_eq!(reg(&cd, &good(UP | BS)), Err("bad_auth_data"));
        assert_eq!(reg(&cd, &attestation("none", &auth(RP, UP, 0, None))), Err("no_credential"));
        assert_eq!(reg(&cd, &attestation("none", &auth(RP, UP | AT, 0, None))), Err("bad_auth_data"));
        assert_eq!(reg(&cd, &attestation("none", &auth(RP, UP | AT, 0, Some((b"", &key))))), Err("bad_auth_data"));
        assert_eq!(reg(&cd, &attestation("none", &auth(RP, UP | AT, 0, Some((&[1; 1024], &key))))), Err("bad_auth_data"));
        assert!(reg(&cd, &attestation("none", &auth(RP, UP | AT, 0, Some((&[1; 1023], &key))))).is_ok());
        // Extensions after the key only when the flag says so.
        let ext = [key.clone(), bytes(&W::M(vec![(W::T("credProtect"), W::I(2))]))].concat();
        assert!(reg(&cd, &attestation("none", &auth(RP, UP | AT | ED, 0, Some((b"id", &ext))))).is_ok());
        assert_eq!(reg(&cd, &attestation("none", &auth(RP, UP | AT, 0, Some((b"id", &ext))))), Err("bad_auth_data"));
        assert_eq!(reg(&cd, &attestation("none", &auth(RP, UP | AT | ED, 0, Some((b"id", &key))))), Err("bad_auth_data"));
        assert_eq!(reg(&cd, &attestation("none", &auth(RP, UP | AT, 0, Some((b"id", &[key.as_slice(), &[0]].concat()))))), Err("bad_auth_data"));
        // The attestation object itself.
        let data = auth(RP, UP | AT, 0, Some((b"id", &key)));
        assert_eq!(reg(&cd, &bytes(&W::M(vec![(W::T("fmt"), W::T("none")), (W::T("authData"), W::B(&data))]))), Err("bad_attestation"));
        assert_eq!(reg(&cd, &bytes(&W::M(vec![(W::T("fmt"), W::I(1)), (W::T("attStmt"), W::M(vec![])), (W::T("authData"), W::B(&data))]))), Err("bad_attestation"));
        assert_eq!(reg(&cd, &bytes(&W::M(vec![(W::T("fmt"), W::T("none")), (W::T("attStmt"), W::M(vec![])), (W::T("authData"), W::B(&data)), (W::T("fmt"), W::T("none"))]))), Err("bad_attestation"), "a key twice");
        assert_eq!(reg(&cd, &[attestation("none", &data), vec![0]].concat()), Err("bad_attestation"));
        assert_eq!(reg(&cd, &vec![0x40; MAX_ATTESTATION + 1]), Err("too_large"));
        // Keys.
        let p = { let c = reg(&cd, &good(UP)).unwrap(); c.public_key };
        let with = |cose: Vec<u8>| reg(&cd, &attestation("none", &auth(RP, UP | AT, 0, Some((b"id", &cose)))));
        let ec2 = |kty, alg, crv, x: &[u8], y: &[u8]| with(bytes(&W::M(vec![(W::I(1), W::I(kty)), (W::I(3), W::I(alg)), (W::I(-1), W::I(crv)), (W::I(-2), W::B(x)), (W::I(-3), W::B(y))])));
        assert_eq!(ec2(2, -7, 1, &p[2..34], &p[34..]).unwrap().public_key, p);
        assert_eq!(ec2(2, -9, 1, &p[2..34], &p[34..]).unwrap().public_key, p);
        assert_eq!(ec2(2, -35, 2, &p[2..34], &p[34..]), Err("unsupported_key"));
        assert_eq!(ec2(2, -7, 2, &p[2..34], &p[34..]), Err("unsupported_key"));
        assert_eq!(ec2(1, -7, 1, &p[2..34], &p[34..]), Err("unsupported_key"));
        assert_eq!(ec2(2, -7, 1, &p[2..33], &p[34..]), Err("unsupported_key"));
        assert_eq!(ec2(2, -7, 1, &p[2..34], &p[2..]), Err("unsupported_key"));
        assert_eq!(with(bytes(&W::M(vec![(W::I(1), W::I(2)), (W::I(-1), W::I(1)), (W::I(-2), W::B(&p[2..34])), (W::I(-3), W::B(&p[34..]))]))), Err("unsupported_key"), "no alg");
        assert_eq!(with(cose_okp(&[1; 31])), Err("unsupported_key"));
        assert_eq!(with(bytes(&W::M(vec![(W::I(1), W::I(1)), (W::I(3), W::I(-8)), (W::I(-1), W::I(7)), (W::I(-2), W::B(&[1; 57]))]))), Err("unsupported_key"), "Ed448");
        assert_eq!(with(bytes(&W::A(vec![]))), Err("unsupported_key"));
        let n = |bits: usize| { let mut n = vec![0xffu8; bits / 8]; n[0] = 0x80; n };
        assert_eq!(with(cose_rsa(&n(2048), &[1, 0, 1])).map(|c| c.public_key.len()), Ok(1 + 4 + 4 + 257 + 5));
        assert_eq!(with(cose_rsa(&[&[0, 0][..], &n(2048)].concat(), &[0, 1, 0, 1])).map(|c| c.public_key[..9].to_vec()), Ok(vec![RS256, 0x30, 0x82, 1, 10, 2, 0x82, 1, 1]));
        assert_eq!(with(cose_rsa(&[&[0x7f][..], &n(2048)[1..]].concat(), &[1, 0, 1])), Err("weak_key"));
        assert_eq!(with(cose_rsa(&n(1024), &[1, 0, 1])), Err("weak_key"));
        assert_eq!(with(cose_rsa(&n(8192 + 8), &[1, 0, 1])), Err("unsupported_key"));
        assert_eq!(with(cose_rsa(&n(2048), &[1, 0, 0])), Err("unsupported_key"));
        assert_eq!(with(cose_rsa(&n(2048), &[1])), Err("unsupported_key"));
        assert_eq!(with(cose_rsa(&n(2048), &[])), Err("unsupported_key"));
        assert_eq!(with(cose_rsa(&n(2048), &[1, 0, 0, 0, 1])), Err("unsupported_key"));
    }

    #[test]
    fn cbor_reader() {
        assert_eq!(cbor(&[0x1b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]), Some(Cbor::Int(u64::MAX.into())));
        assert_eq!(cbor(&[0x3b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]), Some(Cbor::Int(-1 - i128::from(u64::MAX))));
        assert_eq!(cbor(&[0x83, 0xf4, 0xf5, 0xf6]), Some(Cbor::Array(vec![Cbor::Bool(false), Cbor::Bool(true), Cbor::Null])));
        assert_eq!(cbor(&[0x62, 0xc3, 0xa9]), Some(Cbor::Text("é")));
        for bad in [&[][..], &[0x62, 0xc3], &[0x62, 0xff, 0xfe], &[0x5f, 0x41, 0, 0xff], &[0x9f, 0xff], &[0xbf, 0xff], &[0xc2, 0x40], &[0xf9, 0, 0], &[0xf7], &[0x1c], &[0x5b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff], &[0x9b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff], &[0xbb, 0, 0, 0, 0, 0, 0, 0, 1], &[0xa1, 0x40, 0], &[0xa1, 0x80, 0], &[0xa2, 1, 0, 1, 0], &[0, 0], &[0x18]] {
            assert_eq!(cbor(bad), None, "{bad:x?}");
        }
        // Nesting and size limits.
        let deep = |n: usize| [vec![0x81; n], vec![0]].concat();
        assert!(cbor(&deep(MAX_DEPTH as usize)).is_some());
        assert!(cbor(&deep(MAX_DEPTH as usize + 1)).is_none());
        assert!(cbor(&deep(100_000)).is_none());
        let many = |n: usize| { let mut v = Vec::new(); head(&mut v, 4, n as u64); v.extend(vec![0; n]); v };
        assert!(cbor(&many(MAX_ITEMS - 1)).is_some());
        assert!(cbor(&many(MAX_ITEMS)).is_none());
    }

    /// Cut short or with a changed byte, a good attestation object gives an error or a passkey, never a panic.
    #[test]
    fn damaged_attestation() {
        let ch = challenge();
        let cd = client("webauthn.create", &ch, ORIGIN, "");
        let mut r = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || { r ^= r << 13; r ^= r >> 7; r ^= r << 17; r };
        let id = [5u8; 32];
        for k in [ec().public(), ed().public(), cose_rsa(&hex(RSA_N), &hex(RSA_E))] {
            let ext = [k.clone(), bytes(&W::M(vec![(W::T("credProtect"), W::I(2))]))].concat();
            let att = bytes(&W::M(vec![(W::T("fmt"), W::T("packed")), (W::T("attStmt"), W::M(vec![(W::T("alg"), W::I(-7)), (W::T("sig"), W::B(&[1; 70])), (W::T("x5c"), W::A(vec![W::B(&[2; 300])]))])), (W::T("authData"), W::B(&auth(RP, UP | AT | ED, 0, Some((&id, &ext)))))]));
            assert!(register(&cd, &att, &ch, ORIGIN, RP).is_ok());
            for i in 0..att.len() { assert!(register(&cd, &att[..i], &ch, ORIGIN, RP).is_err(), "cut at {i}") }
            let (mut ok, mut err) = (0, 0);
            for _ in 0..20_000 {
                let mut a = att.clone();
                for _ in 0..1 + next() % 3 {
                    let i = (next() % a.len() as u64) as usize;
                    a[i] = if next() % 2 == 0 { a[i] ^ (1 << (next() % 8)) } else { next() as u8 };
                }
                match register(&cd, &a, &ch, ORIGIN, RP) { Ok(_) => ok += 1, Err(_) => err += 1 }
            }
            assert!(ok > 0 && err > 0, "{ok} {err}");
        }
        for _ in 0..50_000 {
            let len = (next() % 64) as usize;
            let b: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            let _ = cbor(&b);
        }
    }

    #[test]
    fn encodings() {
        assert_eq!(base64url(b""), "");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(base64url(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64url(&[0xfb, 0xff, 0xbf]), "-_-_");
        assert_eq!(der_head(0x30, 127), [0x30, 127]);
        assert_eq!(der_head(0x30, 128), [0x30, 0x81, 128]);
        assert_eq!(der_head(0x30, 256), [0x30, 0x82, 1, 0]);
        assert_eq!(der_int(&[0x7f]), [2, 1, 0x7f]);
        assert_eq!(der_int(&[0x80]), [2, 2, 0, 0x80]);
        assert_ne!(challenge(), challenge());
    }
}
