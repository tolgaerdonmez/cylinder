//! Unpacking downloaded plugin archives (`.tar.gz`/`.tgz` and `.zip`) safely.
//!
//! Only regular files and directories are written, each inside the target: an absolute path, a
//! `..` component, a link, a device or any other entry type refuses the whole archive, and so
//! does an archive that unpacks to more than [`MAX_SIZE`] bytes. A file keeps its executable bit
//! (the tar header mode, or the zip entry's Unix mode), so script plugins still run.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// The most bytes an archive may unpack to (and a download may have).
pub const MAX_SIZE: u64 = 256 * 1024 * 1024;

/// The archive formats plugins come in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// A gzip-compressed tar archive.
    TarGz,
    /// A zip archive (also a Python wheel).
    Zip,
}

impl Format {
    /// The format a file name or URL path ends with.
    #[must_use]
    #[expect(
        clippy::case_sensitive_file_extension_comparisons,
        reason = "lowercased first"
    )]
    pub fn of(name: &str) -> Option<Self> {
        let name = name.to_ascii_lowercase();
        let name = name.split(['?', '#']).next().unwrap_or_default();
        if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            Some(Self::TarGz)
        } else if name.ends_with(".zip") || name.ends_with(".whl") {
            Some(Self::Zip)
        } else {
            None
        }
    }
}

/// Why an archive was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("archive refused: {0}")]
pub struct ArchiveError(pub String);

fn refuse(message: impl Into<String>) -> ArchiveError {
    ArchiveError(message.into())
}

/// The checked relative path of an entry named `name`, with `strip` leading components removed
/// (`None` for an entry that is only those components).
fn entry_path(name: &str, strip: usize) -> Result<Option<PathBuf>, ArchiveError> {
    let mut out = PathBuf::new();
    for (i, part) in Path::new(name).components().enumerate() {
        match part {
            Component::Normal(p) if i >= strip => out.push(p),
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(refuse(format!("entry `{name}` leaves the archive")));
            }
        }
    }
    Ok((!out.as_os_str().is_empty()).then_some(out))
}

#[cfg(unix)]
fn set_mode(path: &Path, exec: bool) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(
        path,
        std::fs::Permissions::from_mode(if exec { 0o755 } else { 0o644 }),
    )
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _exec: bool) -> std::io::Result<()> {
    Ok(())
}

struct Writer<'a> {
    target: &'a Path,
    written: u64,
    max: u64,
}

impl Writer<'_> {
    fn dir(&self, rel: &Path) -> Result<(), ArchiveError> {
        std::fs::create_dir_all(self.target.join(rel)).map_err(|e| refuse(e.to_string()))
    }

    fn file(&mut self, rel: &Path, mut data: impl Read, exec: bool) -> Result<(), ArchiveError> {
        let path = self.target.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| refuse(e.to_string()))?;
        }
        if std::fs::symlink_metadata(&path).is_ok() {
            return Err(refuse(format!("entry `{}` appears twice", rel.display())));
        }
        let mut out = std::fs::File::create(&path).map_err(|e| refuse(e.to_string()))?;
        let budget = self.max - self.written;
        let n = std::io::copy(&mut (&mut data).take(budget + 1), &mut out)
            .map_err(|e| refuse(e.to_string()))?;
        if n > budget {
            return Err(refuse(format!(
                "it unpacks to more than {} bytes",
                self.max
            )));
        }
        self.written += n;
        set_mode(&path, exec).map_err(|e| refuse(e.to_string()))
    }
}

/// Unpacks `bytes` into `target` (which must exist), dropping the first `strip` path components
/// of every entry (npm tarballs put everything under `package/`).
///
/// # Errors
///
/// A malformed archive or an entry the rules above refuse.
pub fn unpack(
    format: Format,
    bytes: &[u8],
    target: &Path,
    strip: usize,
) -> Result<(), ArchiveError> {
    unpack_capped(format, bytes, target, strip, MAX_SIZE)
}

fn unpack_capped(
    format: Format,
    bytes: &[u8],
    target: &Path,
    strip: usize,
    max: u64,
) -> Result<(), ArchiveError> {
    let mut writer = Writer {
        target,
        written: 0,
        max,
    };
    match format {
        Format::TarGz => {
            let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
            let entries = archive.entries().map_err(|e| refuse(e.to_string()))?;
            for entry in entries {
                let entry = entry.map_err(|e| refuse(e.to_string()))?;
                let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
                let kind = entry.header().entry_type();
                if kind.is_pax_global_extensions() || kind.is_pax_local_extensions() {
                    continue;
                }
                let Some(rel) = entry_path(&name, strip)? else {
                    continue;
                };
                if kind.is_dir() {
                    writer.dir(&rel)?;
                } else if kind.is_file() {
                    let exec = entry.header().mode().is_ok_and(|m| m & 0o111 != 0);
                    writer.file(&rel, entry, exec)?;
                } else {
                    return Err(refuse(format!(
                        "entry `{name}` is not a regular file or directory"
                    )));
                }
            }
        }
        Format::Zip => {
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
                .map_err(|e| refuse(e.to_string()))?;
            for i in 0..archive.len() {
                let entry = archive.by_index(i).map_err(|e| refuse(e.to_string()))?;
                let name = String::from_utf8_lossy(entry.name_raw()).into_owned();
                let Some(rel) = entry_path(&name, strip)? else {
                    continue;
                };
                let mode = entry.unix_mode();
                if entry.is_dir() {
                    writer.dir(&rel)?;
                } else if entry.is_symlink() || mode.is_some_and(|m| m & 0o170_000 != 0o100_000) {
                    return Err(refuse(format!(
                        "entry `{name}` is not a regular file or directory"
                    )));
                } else {
                    let exec = mode.is_some_and(|m| m & 0o111 != 0);
                    writer.file(&rel, entry, exec)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn tar_gz(entries: &[(&str, tar::EntryType, &[u8], u32)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::default(),
        ));
        for (name, kind, data, mode) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(*kind);
            header.set_size(data.len() as u64);
            header.set_mode(*mode);
            // `set_path` refuses `..`; write the raw name so the unpacker sees a hostile one.
            let raw = &mut header.as_old_mut().name;
            raw[..name.len()].copy_from_slice(name.as_bytes());
            if *kind == tar::EntryType::Symlink {
                header.set_link_name("/etc/passwd").unwrap();
            }
            header.set_cksum();
            builder.append(&header, *data).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    fn mode(path: &Path) -> u32 {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            0o755
        }
    }

    #[test]
    fn files_and_executable_bits_are_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let bytes = tar_gz(&[
            (
                "package/run.sh",
                tar::EntryType::Regular,
                b"#!/bin/sh\n",
                0o755,
            ),
            ("package/a/b.txt", tar::EntryType::Regular, b"b", 0o644),
        ]);
        unpack(Format::TarGz, &bytes, tmp.path(), 1).unwrap();
        assert_eq!(mode(&tmp.path().join("run.sh")), 0o755);
        assert_eq!(mode(&tmp.path().join("a/b.txt")), 0o644);
    }

    #[test]
    fn traversal_absolute_paths_and_links_are_refused() {
        for (name, kind) in [
            ("../escape", tar::EntryType::Regular),
            ("a/../../escape", tar::EntryType::Regular),
            ("/abs", tar::EntryType::Regular),
            ("link", tar::EntryType::Symlink),
            ("dev", tar::EntryType::Char),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let target = tmp.path().join("t");
            std::fs::create_dir(&target).unwrap();
            let bytes = tar_gz(&[(name, kind, b"x", 0o644)]);
            let err = unpack(Format::TarGz, &bytes, &target, 0).unwrap_err();
            assert!(
                err.0.contains(name.trim_start_matches('/')),
                "{name}: {err}"
            );
            assert!(!tmp.path().join("escape").exists());
            assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0, "{name}");
        }
    }

    #[test]
    fn zip_entries_follow_the_same_rules() {
        let tmp = tempfile::tempdir().unwrap();
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
        zip.start_file("pkg/tool", opts).unwrap();
        zip.write_all(b"#!/bin/sh\n").unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        unpack(Format::Zip, &bytes, tmp.path(), 0).unwrap();
        assert_eq!(mode(&tmp.path().join("pkg/tool")), 0o755);

        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("../x", zip::write::SimpleFileOptions::default())
            .unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        let target = tmp.path().join("t");
        std::fs::create_dir(&target).unwrap();
        assert!(unpack(Format::Zip, &bytes, &target, 0).is_err());
    }

    #[test]
    fn an_archive_over_the_cap_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let bytes = tar_gz(&[
            ("a", tar::EntryType::Regular, &[0; 600], 0o644),
            ("b", tar::EntryType::Regular, &[0; 600], 0o644),
        ]);
        let err = unpack_capped(Format::TarGz, &bytes, tmp.path(), 0, 1000).unwrap_err();
        assert!(err.0.contains("more than 1000 bytes"), "{err}");
        let ok = tmp.path().join("ok");
        std::fs::create_dir(&ok).unwrap();
        unpack_capped(Format::TarGz, &bytes, &ok, 0, 1200).unwrap();
    }

    #[test]
    fn formats_follow_the_name() {
        assert_eq!(Format::of("p.tar.gz"), Some(Format::TarGz));
        assert_eq!(Format::of("https://h/p.TGZ?x=1"), Some(Format::TarGz));
        assert_eq!(Format::of("x-1.0-py3-none-any.whl"), Some(Format::Zip));
        assert_eq!(Format::of("p.tar.xz"), None);
    }
}
