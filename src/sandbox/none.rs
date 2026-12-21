//! Other systems have no bubblewrap, so nothing runs in a sandbox there: running code, git repositories and the
//! coding agents say that they need Linux.

use super::{Doors, Plan};
use crate::client::{Error, Result};

/// Never made: `start` always fails.
pub struct Caged(std::convert::Infallible);

pub fn start(_: &Plan) -> Result<Caged> { Err(Error { code: "sandbox_unsupported", detail: "the sandbox needs Linux".into() }) }

pub fn inside(_: impl Iterator<Item = String>) -> String { "the sandbox needs Linux".into() }

#[cfg(test)]
pub fn can_test() -> bool { false }

impl Caged {
    pub async fn doors(&mut self) -> Option<Doors> { match self.0 {} }
    pub async fn write(&mut self, _: &[u8]) -> std::io::Result<()> { match self.0 {} }
    pub fn close(&mut self) { match self.0 {} }
    pub async fn read(&mut self, _: &mut Vec<u8>) -> std::io::Result<bool> { match self.0 {} }
    pub async fn problem(&mut self) -> Option<Error> { match self.0 {} }
    pub fn complaints(&self) -> String { match self.0 {} }
    pub async fn code(&mut self) -> i32 { match self.0 {} }
}
