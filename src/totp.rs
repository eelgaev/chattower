//! Two-factor codes from an authenticator app (RFC 6238): HMAC-SHA1, six digits, a new code every
//! 30 seconds. That is what every app understands; the others are optional in Google Authenticator.
//! Backup codes are for when the phone is gone. Only their hashes are stored.

use crate::auth::random;
use ring::{digest, hmac};
use std::hint::black_box;

/// Seconds a code lasts.
pub const PERIOD: i64 = 30;
const DIGITS: usize = 6;
pub const BACKUP_CODES: usize = 10;
/// Crockford's base 32: no i, l, o or u, so nothing is read wrong.
const BACKUP_ABC: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// 160 bits, the size RFC 4226 recommends for HMAC-SHA1.
pub fn new_secret() -> [u8; 20] { random() }

/// RFC 4648 base 32 without padding, the way apps want the secret typed in.
pub fn base32(b: &[u8]) -> String {
    const ABC: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let (mut s, mut bits, mut n) = (String::with_capacity(b.len().div_ceil(5) * 8), 0u32, 0u32);
    for &x in b {
        (n, bits) = ((n << 8 | u32::from(x)) & 0xfff, bits + 8);
        while bits >= 5 { bits -= 5; s.push(char::from(ABC[(n >> bits) as usize & 31])) }
    }
    if bits > 0 { s.push(char::from(ABC[(n << (5 - bits)) as usize & 31])) }
    s
}

/// Everything but letters, digits and `-._~` is written as %XX.
fn percent(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

/// What the QR code holds (Key Uri Format). The issuer is in the label and as parameter, as apps differ in which they read.
pub fn uri(secret: &[u8], issuer: &str, account: &str) -> String {
    let i = percent(issuer);
    format!("otpauth://totp/{i}:{}?secret={}&issuer={i}&algorithm=SHA1&digits={DIGITS}&period={PERIOD}", percent(account), base32(secret))
}

/// The code for one counter value (RFC 4226 5.3).
fn hotp(secret: &[u8], counter: u64) -> [u8; DIGITS] {
    let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret), &counter.to_be_bytes());
    let t = tag.as_ref();
    let o = usize::from(t.last().map_or(0, |b| b & 15));
    let n = t.iter().skip(o).take(4).fold(0u32, |n, &b| n << 8 | u32::from(b)) & 0x7fff_ffff;
    let mut d = [b'0'; DIGITS];
    let mut n = n;
    for x in d.iter_mut().rev() { *x = b'0' + (n % 10) as u8; n /= 10 }
    d
}

/// The code of a time step, as an app shows it; for tests elsewhere.
#[cfg(test)]
pub fn code(secret: &[u8], step: i64) -> String { String::from_utf8(hotp(secret, step as u64).to_vec()).unwrap() }

/// Takes as long whether the first or the last digit is wrong.
fn same(a: &[u8], b: &[u8]) -> bool { a.len() == b.len() && black_box(a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y))) == 0 }

/// The time step the code belongs to, if it's from the step before, the current one or the next (clocks
/// differ a little) and newer than `last_step`, the one used last, so a code works only once. The caller
/// stores the step returned. Spaces in the code are ignored.
pub fn check(secret: &[u8], code: &str, now: i64, last_step: i64) -> Option<i64> {
    let code: Vec<u8> = code.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if code.len() != DIGITS || !code.iter().all(u8::is_ascii_digit) { return None }
    let step = now.div_euclid(PERIOD);
    let mut found = None;
    for s in [step.saturating_sub(1), step, step.saturating_add(1)] {
        let Ok(counter) = u64::try_from(s) else { continue };
        if same(&hotp(secret, counter), &code) && s > last_step && found.is_none() { found = Some(s) }
    }
    found
}

/// Ten codes like `4f9kq-x2m7d`, each 50 random bits, shown once.
pub fn backup_codes() -> Vec<String> {
    (0..BACKUP_CODES).map(|_| {
        let r = random::<10>();
        let c: String = r.iter().map(|b| char::from(BACKUP_ABC[usize::from(b & 31)])).collect();
        format!("{}-{}", c.get(..5).unwrap_or(""), c.get(5..).unwrap_or(""))
    }).collect()
}

/// What is stored for a backup code of `user`. Case, dashes and spaces don't matter, and letters that look like
/// digits count as those digits (o is 0; i and l are 1), so the code works however it was copied.
/// The user is part of it, so the same hash means nothing for another account.
pub fn backup_hash(user: i64, code: &str) -> String {
    let c: String = code.chars().filter(|c| *c != '-' && !c.is_whitespace()).map(|c| match c.to_ascii_lowercase() { 'o' => '0', 'i' | 'l' => '1', c => c }).collect();
    let mut d = digest::Context::new(&digest::SHA256);
    d.update(&user.to_be_bytes());
    d.update(c.as_bytes());
    crate::auth::hex(d.finish().as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RFC: &[u8] = b"12345678901234567890";

    #[test]
    fn rfc_4226_codes() {
        let want = ["755224", "287082", "359152", "969429", "338314", "254676", "287922", "162583", "399871", "520489"];
        for (i, w) in want.iter().enumerate() { assert_eq!(&hotp(RFC, i as u64), w.as_bytes()) }
    }

    #[test]
    fn rfc_6238_codes() {
        // The SHA-1 rows of appendix B; six digits are the last six of the eight there.
        for (t, w) in [(59, "94287082"), (1111111109, "07081804"), (1111111111, "14050471"), (1234567890, "89005924"), (2000000000, "69279037"), (20000000000, "65353130")] {
            assert_eq!(check(RFC, &w[2..], t, -1), Some(t / 30), "{t}");
        }
    }

    #[test]
    fn window_and_replay() {
        // "287082" is the code of step 1, seconds 30 to 59.
        assert_eq!(check(RFC, "287082", 45, 0), Some(1));
        assert_eq!(check(RFC, "287082", 45, 1), None, "used twice");
        assert_eq!(check(RFC, "287082", 29, -1), Some(1), "phone a little ahead");
        assert_eq!(check(RFC, "287082", 60, 0), Some(1), "phone a little behind");
        assert_eq!(check(RFC, "287082", 90, -1), None, "too late");
        assert_eq!(check(RFC, "287082", -1, -1), None, "too early");
        assert_eq!(check(RFC, "755224", 10, -1), Some(0));
        assert_eq!(check(RFC, "755224", 10, 0), None);
        assert_eq!(check(RFC, " 287 082\n", 45, 0), Some(1));
        for bad in ["28708", "2870820", "28708a", "287-082", "", "２８７０８２", "287082\u{0}"] { assert_eq!(check(RFC, bad, 45, -1), None, "{bad}") }
        assert_eq!(check(RFC, "287083", 45, -1), None);
        assert_eq!(check(RFC, "000000", i64::MIN, i64::MIN), None);
        let _ = check(RFC, "000000", i64::MAX, i64::MIN);
        let _ = check(b"", "000000", 0, -1);
    }

    #[test]
    fn base32_rfc_4648() {
        for (i, w) in ["", "MY", "MZXQ", "MZXW6", "MZXW6YQ", "MZXW6YTB", "MZXW6YTBOI"].iter().enumerate() { assert_eq!(base32(&b"foobar"[..i]), *w) }
        assert_eq!(base32(RFC), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(base32(&new_secret()).len(), 32);
    }

    #[test]
    fn otpauth_uri() {
        assert_eq!(uri(RFC, "Chat Tower", "ann+x@example.com"), "otpauth://totp/Chat%20Tower:ann%2Bx%40example.com?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Chat%20Tower&algorithm=SHA1&digits=6&period=30");
        assert!(uri(RFC, "a:b&c=d", "é?#").starts_with("otpauth://totp/a%3Ab%26c%3Dd:%C3%A9%3F%23?"));
    }

    #[test]
    fn backup() {
        let c = backup_codes();
        assert_eq!(c.len(), 10);
        for x in &c {
            assert_eq!(x.len(), 11);
            assert!(x.bytes().enumerate().all(|(i, b)| if i == 5 { b == b'-' } else { BACKUP_ABC.contains(&b) }), "{x}");
        }
        assert_ne!(c[0], c[1]);
        let h = backup_hash(1, "4f9kq-x2m7d");
        assert_eq!(h.len(), 64);
        for same in ["4F9KQX2M7D", " 4f9kq - x2m7d ", "4f9kq-x2m7d\n"] { assert_eq!(backup_hash(1, same), h) }
        assert_eq!(backup_hash(1, "10000-abcde"), backup_hash(1, "lOooo-ABCDE"));
        assert_eq!(backup_hash(1, "i0000-abcde"), backup_hash(1, "10000-abcde"));
        assert_ne!(backup_hash(1, "4f9kq-x2m7e"), h);
        assert_ne!(backup_hash(2, "4f9kq-x2m7d"), h);
    }
}
