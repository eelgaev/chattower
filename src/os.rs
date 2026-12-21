//! The few things that differ between Linux (and other Unix systems) and Windows. On Unix these are the standard
//! library's own; on Windows, reading and writing at a place in a file works the same way, and the Unix access
//! rights don't exist: folders and files keep the rights Windows gives them, and every check of them passes.

#[cfg(unix)]
pub use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};

#[cfg(windows)]
pub use windows::*;

#[cfg(windows)]
mod windows {
    use std::{fs, io};

    pub trait FileExt {
        fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize>;
        fn write_at(&self, buf: &[u8], offset: u64) -> io::Result<usize>;
        fn read_exact_at(&self, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
            while !buf.is_empty() {
                match self.read_at(buf, offset)? {
                    0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                    n => { buf = &mut buf[n..]; offset += n as u64 }
                }
            }
            Ok(())
        }
        fn write_all_at(&self, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
            while !buf.is_empty() {
                match self.write_at(buf, offset)? {
                    0 => return Err(io::ErrorKind::WriteZero.into()),
                    n => { buf = &buf[n..]; offset += n as u64 }
                }
            }
            Ok(())
        }
    }
    impl FileExt for fs::File {
        fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> { std::os::windows::fs::FileExt::seek_read(self, buf, offset) }
        fn write_at(&self, buf: &[u8], offset: u64) -> io::Result<usize> { std::os::windows::fs::FileExt::seek_write(self, buf, offset) }
    }

    pub trait DirBuilderExt { fn mode(&mut self, _: u32) -> &mut Self; }
    impl DirBuilderExt for fs::DirBuilder { fn mode(&mut self, _: u32) -> &mut Self { self } }

    pub trait OpenOptionsExt { fn mode(&mut self, _: u32) -> &mut Self; fn custom_flags(&mut self, _: i32) -> &mut Self; }
    impl OpenOptionsExt for fs::OpenOptions { fn mode(&mut self, _: u32) -> &mut Self { self } fn custom_flags(&mut self, _: i32) -> &mut Self { self } }

    /// Only the owner may read and write, as far as the checks know.
    pub trait MetadataExt { fn mode(&self) -> u32; }
    impl MetadataExt for fs::Metadata { fn mode(&self) -> u32 { 0o700 } }

    pub trait PermissionsExt { fn mode(&self) -> u32; }
    impl PermissionsExt for fs::Permissions { fn mode(&self) -> u32 { 0o700 } }
}
