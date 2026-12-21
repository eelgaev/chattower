//! Passwords and sign-in tokens. bcrypt needs about 4 KB per sign-in, while
//! Argon2 commonly needs 7 to 19 MB, more than the whole app may use.

use ring::{digest, rand::{SecureRandom, SystemRandom}};

const COST: u32 = 10;
/// bcrypt ignores everything after 72 bytes, so longer passwords are refused.
pub const MAX_PASSWORD: usize = 72;

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    SystemRandom::new().fill(&mut b).expect("the system has no random numbers");
    b
}

pub fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }

/// A new sign-in token for the cookie. Only its hash is stored.
pub fn new_token() -> String { hex(&random::<32>()) }
pub fn token_hash(token: &str) -> String { hex(digest::digest(&digest::SHA256, token.as_bytes()).as_ref()) }

/// What another service gets to know about a secret, and can later check (RFC 7636).
pub fn challenge(secret: &str) -> String { crate::files::base64(digest::digest(&digest::SHA256, secret.as_bytes()).as_ref()).trim_end_matches('=').replace('+', "-").replace('/', "_") }

// Hashing takes a while, so it runs in the runtime's single helper thread and never holds up chats.
pub async fn hash(password: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || bcrypt::hash(password, COST)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
}

/// With no stored hash it does the same work, so timing doesn't reveal which emails exist.
pub async fn verify(password: String, stored: Option<String>) -> bool {
    tokio::task::spawn_blocking(move || match stored {
        Some(h) => bcrypt::verify(password, &h).unwrap_or(false),
        None => { let _ = bcrypt::hash(password, COST); false }
    }).await.unwrap_or(false)
}
