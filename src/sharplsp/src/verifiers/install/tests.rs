//! What the installer's tests share. The whole workflow is in `verify_host_tests/installing.rs`,
//! with the real tools in `tests/e2e_modules/verify_install.rs`.

use std::io::Write as _;

use super::*;

#[path = "tests/server.rs"]
pub(crate) mod server;

/// The text of a checker.
pub(super) const ZENO: &str = "#!/bin/sh\necho proved\n";

/// A gzipped tar archive holding `text` at `path`, which may be hostile.
pub(crate) fn targz(path: &str, text: &str) -> anyhow::Result<Vec<u8>> {
    let mut header = tar::Header::new_gnu();
    let name = header.as_gnu_mut().map(|header| &mut header.name);
    for (slot, byte) in name.into_iter().flatten().zip(path.bytes()) {
        *slot = byte;
    }
    header.set_size(u64::try_from(text.len())?);
    header.set_mode(0o755);
    header.set_cksum();
    let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut archive = tar::Builder::new(gzip);
    archive.append(&header, text.as_bytes())?;
    Ok(archive.into_inner()?.finish()?)
}

/// A zip archive holding `text` at `path`.
pub(super) fn zip(path: &str, text: &str) -> anyhow::Result<Vec<u8>> {
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
    archive.start_file(path, options)?;
    archive.write_all(text.as_bytes())?;
    Ok(archive.finish()?.into_inner())
}

impl Installer {
    /// An installer of the tools `lock` pins for `platform`, into `folder`.
    pub(crate) fn of(
        (host, sender): (&Host, &Sender<Message>),
        lock: &Value,
        platform: &str,
        folder: PathBuf,
    ) -> anyhow::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            host: host.clone(),
            sender: sender.clone(),
            catalog: Catalog::read(&lock.to_string(), platform.to_owned())?,
            folder: Some(folder),
        }))
    }
}
