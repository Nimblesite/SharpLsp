//! What the installer's tests share. The whole workflow is in `verify_host_tests/installing.rs`,
//! with the real tools in `tests/e2e_modules/verify_install.rs`.

use std::io::Write as _;

use super::*;

#[path = "tests/server.rs"]
pub(crate) mod server;

/// The rows `src/proofs/ToolInstall.lean` proves about `rule`; there are `count`.
/// Tests [VERIFY-PROOFS].
pub(crate) fn proved(rule: &str, count: usize) -> anyhow::Result<Vec<Value>> {
    const TABLES: &str = include_str!("../../../../../docs/models/tool-install-conformance.json");
    let mut tables: Value = serde_json::from_str(TABLES)?;
    let rows: Vec<Value> = serde_json::from_value(tables[rule].take())?;
    anyhow::ensure!(rows.len() == count, "{rule}: {} rows", rows.len());
    Ok(rows)
}

/// The words in `list`.
pub(crate) fn words(list: &Value) -> Vec<&str> {
    let list = list.as_array().into_iter().flatten();
    list.filter_map(Value::as_str).collect()
}

/// Whatever a check fails for, and whenever the user is told, they hear what is proved.
#[test]
fn a_reason_is_told_when_it_is_proved_to_be() -> anyhow::Result<()> {
    for row in proved("told", 120)? {
        let (sender, receiver) = crossbeam_channel::unbounded();
        let folder = PathBuf::new();
        let installer = Installer::of((&Host::default(), &sender), &json!({}), "", folder)?;
        for turn in words(&row["turns"]) {
            match turn {
                "tell" => installer.tell(false),
                reason => installer.refuse(VerifierId::Muro, reason),
            }
        }
        let shown = receiver.try_iter().filter_map(|message| match message {
            Message::Notification(notice) => Some(notice.params["message"].clone()),
            _ => None,
        });
        let heard: Vec<Value> = shown.collect();
        anyhow::ensure!(row["heard"] == json!(heard), "{row}: {heard:?}");
    }
    Ok(())
}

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
