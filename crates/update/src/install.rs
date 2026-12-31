//! Replacing the running executable with the one from a release archive.

use std::fs::{File, OpenOptions, Permissions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component as PathComponent, Path, PathBuf};
use std::time::Duration;

use flate2::read::GzDecoder;
use rustix::fs::{Access, AtFlags, CWD, accessat};
use rustix::io::Errno;
use sha2::{Digest, Sha256};

use crate::{Build, Client, Component, Error, Release, SUBRAUMCTL};

const CHECKSUMS: &str = "SHA256SUMS";
const MAX_CHECKSUMS_BYTES: u64 = 1024 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
/// A decompression bomb must not fill the disk next to the executable.
const MAX_BINARY_BYTES: u64 = 1024 * 1024 * 1024;
const CHECKSUMS_TIMEOUT: Duration = Duration::from_secs(30);
const ARCHIVE_TIMEOUT: Duration = Duration::from_secs(600);

/// Why this build cannot update itself. Known before anything is downloaded.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error(
        "this is not a release build, so no release archive matches it; \
         update it the way it was installed"
    )]
    NotReleaseBuild,
    #[error("{} is managed by Nix; update through your flake or profile", path.display())]
    NixStore { path: PathBuf },
    #[error(
        "{} is not writable (system package or read-only image?); \
         update it the way it was installed",
        path.display()
    )]
    NotWritable { path: PathBuf },
    #[error("the running executable could not be found on disk")]
    UnknownExecutable,
    #[error("release {version} has no asset {name}")]
    MissingAsset { version: String, name: String },
}

/// The running executable with symlinks resolved: the file an update replaces.
pub fn resolve_executable() -> Result<PathBuf, Refusal> {
    std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|_| Refusal::UnknownExecutable)
}

/// Why `build`, installed as `executable` (symlinks resolved), cannot be
/// updated in place; `None` when nothing local stands in the way.
pub fn local_refusal(build: &Build, executable: &Path) -> Option<Refusal> {
    if build.variant.is_none() {
        return Some(Refusal::NotReleaseBuild);
    }
    if executable.starts_with("/nix/store") {
        return Some(Refusal::NixStore {
            path: executable.to_owned(),
        });
    }
    // The new file is created in the directory and renamed over the old one.
    let directory = executable.parent()?;
    [directory, executable]
        .into_iter()
        .find(|path| !may_write(path))
        .map(|path| Refusal::NotWritable {
            path: path.to_owned(),
        })
}

/// Only a definite "no" counts. Anything else (such as "text file busy" for
/// the running executable) is left to the update itself, which fails without
/// touching the old file.
fn may_write(path: &Path) -> bool {
    !matches!(
        accessat(CWD, path, Access::WRITE_OK, AtFlags::EACCESS),
        Err(Errno::ACCESS | Errno::ROFS | Errno::PERM)
    )
}

impl Release {
    /// The archive of `component` for `build`, or the reason there is none.
    pub fn archive_for(
        &self,
        build: &Build,
        component: Component,
    ) -> Result<&crate::Asset, Refusal> {
        let name = build.asset_name(component, &self.version)?;
        self.asset(&name).ok_or_else(|| Refusal::MissingAsset {
            version: self.version.clone(),
            name,
        })
    }

    /// Why `build` cannot be updated to this release; `None` when its archive
    /// and the checksums are there.
    pub fn refusal(&self, build: &Build) -> Option<Refusal> {
        self.archive_for(build, SUBRAUMCTL).err().or_else(|| {
            self.asset(CHECKSUMS)
                .is_none()
                .then(|| Refusal::MissingAsset {
                    version: self.version.clone(),
                    name: CHECKSUMS.into(),
                })
        })
    }
}

impl Client {
    /// Replace `executable` (symlinks resolved) with the binary of `release`.
    ///
    /// The archive is verified against the release's `SHA256SUMS` before
    /// anything is written; the old file stays in place on every failure.
    pub async fn install(
        &self,
        build: &Build,
        release: &Release,
        executable: &Path,
    ) -> Result<(), Error> {
        // A second binary would be one more component handled like this one.
        self.install_component(build, release, SUBRAUMCTL, executable)
            .await
    }

    async fn install_component(
        &self,
        build: &Build,
        release: &Release,
        component: Component,
        destination: &Path,
    ) -> Result<(), Error> {
        if let Some(refusal) = local_refusal(build, destination) {
            return Err(refusal.into());
        }
        let archive = release.archive_for(build, component)?;
        let checksums = release
            .asset(CHECKSUMS)
            .ok_or_else(|| Refusal::MissingAsset {
                version: release.version.clone(),
                name: CHECKSUMS.into(),
            })?;
        let sums = self
            .download(checksums, MAX_CHECKSUMS_BYTES, CHECKSUMS_TIMEOUT)
            .await?;
        let expected = expected_checksum(&sums, &archive.name)?;
        let bytes = self
            .download(archive, MAX_ARCHIVE_BYTES, ARCHIVE_TIMEOUT)
            .await?;
        let actual = hex(&Sha256::digest(&bytes));
        if actual != expected {
            return Err(Error::ChecksumMismatch {
                name: archive.name.clone(),
                expected,
                actual,
            });
        }
        let stem = archive.name.trim_end_matches(".tar.gz");
        replace(destination, |file| {
            extract(&bytes, stem, component.name, file)
        })
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The checksum of `name` in the output of `sha256sum`: lines of
/// `<hex>  <file>`, where the file may be prefixed with `*` (binary mode) and
/// `./`.
fn expected_checksum(sums: &[u8], name: &str) -> Result<String, Error> {
    let text = std::str::from_utf8(sums)
        .map_err(|_| Error::InvalidResponse("SHA256SUMS is not text".into()))?;
    text.lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find_map(|(sum, file)| {
            let file = file.trim_start().trim_start_matches('*');
            let file = file.strip_prefix("./").unwrap_or(file);
            let valid = sum.len() == 64 && sum.bytes().all(|byte| byte.is_ascii_hexdigit());
            (file == name && valid).then(|| sum.to_ascii_lowercase())
        })
        .ok_or_else(|| Error::MissingChecksum(name.to_owned()))
}

/// Write the one file `<stem>/<binary>` of the gzipped tar `archive` to `out`.
///
/// Nothing else is ever written. The archive may contain other regular files
/// and directories below `<stem>/` (the README); an entry anywhere else, a
/// link or a special file makes the whole archive unacceptable.
fn extract(archive: &[u8], stem: &str, binary: &str, out: &mut File) -> Result<(), Error> {
    let invalid = |reason: String| Error::Archive(reason);
    let unreadable = |_| Error::Archive("it is not a readable gzipped tar file".into());
    let mut tar = tar::Archive::new(GzDecoder::new(archive));
    let mut found = false;
    for entry in tar.entries().map_err(unreadable)? {
        let mut entry = entry.map_err(unreadable)?;
        let path = entry.path().map_err(unreadable)?.into_owned();
        let shown = path.display().to_string().escape_debug().to_string();
        let mut parts = path
            .components()
            .filter(|part| !matches!(part, PathComponent::CurDir));
        let inside = parts.next() == Some(PathComponent::Normal(stem.as_ref()));
        let rest: Vec<_> = parts.collect();
        if !inside
            || rest
                .iter()
                .any(|part| !matches!(part, PathComponent::Normal(_)))
        {
            return Err(invalid(format!("entry {shown} is outside {stem}/")));
        }
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) {
            return Err(invalid(format!(
                "entry {shown} is not a regular file or directory"
            )));
        }
        if !(kind.is_file() && rest == [PathComponent::Normal(binary.as_ref())]) {
            continue;
        }
        if found {
            return Err(invalid(format!("{shown} is there more than once")));
        }
        found = true;
        let written = io::copy(&mut entry.by_ref().take(MAX_BINARY_BYTES + 1), out)
            .map_err(|_| invalid(format!("{shown} could not be unpacked")))?;
        if written > MAX_BINARY_BYTES {
            return Err(invalid(format!(
                "{shown} is larger than {MAX_BINARY_BYTES} bytes"
            )));
        }
    }
    if !found {
        return Err(invalid(format!("{stem}/{binary} is missing")));
    }
    // An archive with the right name but the wrong content must not become
    // the executable.
    let mut magic = [0; 4];
    let is_elf = out.seek(SeekFrom::Start(0)).is_ok()
        && out.read_exact(&mut magic).is_ok()
        && magic == *b"\x7fELF";
    if !is_elf {
        return Err(invalid(format!("{stem}/{binary} is not an executable")));
    }
    Ok(())
}

/// Removes the temporary file unless it became the executable.
struct Temporary {
    path: PathBuf,
    keep: bool,
}

impl Drop for Temporary {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Replace `destination` atomically with what `write` produces: the new file
/// is written next to it, synced and renamed over it, so there is never a
/// half-written executable and a failure leaves the old one untouched.
fn replace(
    destination: &Path,
    write: impl FnOnce(&mut File) -> Result<(), Error>,
) -> Result<(), Error> {
    let io_error = |action: &'static str, path: &Path| {
        let path = path.to_owned();
        move |source| Error::Io {
            action,
            path,
            source,
        }
    };
    let directory = destination
        .parent()
        .ok_or(Refusal::UnknownExecutable)?
        .to_owned();
    let file_name = destination.file_name().ok_or(Refusal::UnknownExecutable)?;
    let mode = std::fs::metadata(destination)
        .map_err(io_error("read", destination))?
        .permissions()
        .mode();

    let mut name = std::ffi::OsString::from(".");
    name.push(file_name);
    name.push(format!(".update-{}", std::process::id()));
    let temporary = Temporary {
        path: directory.join(name),
        keep: false,
    };
    // A leftover of a crashed update with the same process id.
    let _ = std::fs::remove_file(&temporary.path);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        // Not executable and not readable by others until it is complete.
        .mode(0o600)
        .open(&temporary.path)
        .map_err(io_error("create", &temporary.path))?;
    write(&mut file)?;
    file.flush().map_err(io_error("write", &temporary.path))?;
    file.set_permissions(Permissions::from_mode(mode & 0o7777))
        .map_err(io_error("set the permissions of", &temporary.path))?;
    file.sync_all().map_err(io_error("sync", &temporary.path))?;
    drop(file);
    std::fs::rename(&temporary.path, destination).map_err(io_error("replace", destination))?;
    let mut temporary = temporary;
    temporary.keep = true;
    // Make the rename itself durable. The update is already in place, so a
    // failure here is not reported as a failed update.
    if let Ok(directory) = File::open(&directory) {
        let _ = directory.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt;

    use super::*;
    use crate::testing::{
        Entry, Installed, NEW, NEW_BINARY, OLD, OLD_BINARY, archive, asset_name, build,
        release_server, tar_gz,
    };

    fn leftovers(installed: &Installed) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(installed.directory.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn an_update_replaces_the_executable_and_keeps_its_permissions() {
        let installed = Installed::new(0o750);
        // Not handled: a daemon next to the executable stays as it is.
        let daemon = installed.directory.path().join("subraumctl-daemon");
        std::fs::write(&daemon, "daemon").unwrap();
        let (server, release) = release_server(archive(NEW_BINARY), None);

        server
            .client()
            .install(&build(OLD), &release, &installed.executable)
            .await
            .unwrap();

        assert_eq!(std::fs::read(&installed.executable).unwrap(), NEW_BINARY);
        let mode = std::fs::metadata(&installed.executable).unwrap().mode();
        assert_eq!(mode & 0o7777, 0o750);
        assert_eq!(std::fs::read(&daemon).unwrap(), b"daemon");
        assert_eq!(leftovers(&installed), ["subraumctl", "subraumctl-daemon"]);
    }

    #[tokio::test]
    async fn a_checksum_mismatch_leaves_the_old_executable_untouched() {
        let installed = Installed::new(0o755);
        let wrong = format!("{}  ./{}\n", "0".repeat(64), asset_name());
        let (server, release) = release_server(archive(NEW_BINARY), Some(wrong));

        let result = server
            .client()
            .install(&build(OLD), &release, &installed.executable)
            .await;

        assert!(matches!(result, Err(Error::ChecksumMismatch { .. })));
        assert_eq!(std::fs::read(&installed.executable).unwrap(), OLD_BINARY);
        assert_eq!(leftovers(&installed), ["subraumctl"]);

        let other = format!("{}  ./something-else.tar.gz\n", "0".repeat(64));
        let (server, release) = release_server(archive(NEW_BINARY), Some(other));
        let result = server
            .client()
            .install(&build(OLD), &release, &installed.executable)
            .await;
        assert!(matches!(result, Err(Error::MissingChecksum(_))));
    }

    #[tokio::test]
    async fn archives_with_entries_outside_the_expected_path_are_rejected() {
        let stem = asset_name().trim_end_matches(".tar.gz").to_owned();
        let binary = format!("{stem}/subraumctl");
        let file = tar::EntryType::Regular;
        let cases: Vec<(&str, Vec<Entry>)> = vec![
            (
                "outside",
                vec![
                    (binary.clone(), file, NEW_BINARY),
                    ("../evil".into(), file, b"x"),
                ],
            ),
            (
                "outside",
                vec![
                    (binary.clone(), file, NEW_BINARY),
                    (format!("{stem}/../../evil"), file, b"x"),
                ],
            ),
            (
                "outside",
                vec![("other/subraumctl".into(), file, NEW_BINARY)],
            ),
            (
                "outside",
                vec![("/usr/bin/subraumctl".into(), file, NEW_BINARY)],
            ),
            (
                "not a regular file",
                vec![(binary.clone(), tar::EntryType::Symlink, b"")],
            ),
            (
                "not a regular file",
                vec![
                    (binary.clone(), file, NEW_BINARY),
                    (format!("{stem}/link"), tar::EntryType::Link, b""),
                ],
            ),
            (
                "more than once",
                vec![
                    (binary.clone(), file, NEW_BINARY),
                    (binary.clone(), file, NEW_BINARY),
                ],
            ),
            (
                "is missing",
                vec![(format!("{stem}/bin/subraumctl"), file, NEW_BINARY)],
            ),
            (
                "not an executable",
                vec![(binary.clone(), file, b"#!/bin/sh\n")],
            ),
        ];
        for (expected, entries) in cases {
            let installed = Installed::new(0o755);
            let (server, release) = release_server(tar_gz(&entries), None);
            let result = server
                .client()
                .install(&build(OLD), &release, &installed.executable)
                .await;
            let Err(Error::Archive(reason)) = result else {
                panic!("{expected}: {result:?}");
            };
            assert!(reason.contains(expected), "{expected}: {reason}");
            assert_eq!(std::fs::read(&installed.executable).unwrap(), OLD_BINARY);
            assert_eq!(leftovers(&installed), ["subraumctl"], "{expected}");
        }
    }

    #[test]
    fn checksums_are_found_in_sha256sum_output() {
        let sum = "A".repeat(64);
        let sums = format!(
            "{}  ./other.tar.gz\n{sum} *wanted.tar.gz\nshort  x\n",
            "b".repeat(64)
        );
        assert_eq!(
            expected_checksum(sums.as_bytes(), "wanted.tar.gz").unwrap(),
            "a".repeat(64)
        );
        assert_eq!(
            expected_checksum(sums.as_bytes(), "other.tar.gz").unwrap(),
            "b".repeat(64)
        );
        assert!(expected_checksum(sums.as_bytes(), "x").is_err());
    }

    #[tokio::test]
    async fn each_reason_not_to_update_is_told_apart() {
        let installed = Installed::new(0o755);
        let executable = &installed.executable;
        let (server, release) = release_server(archive(NEW_BINARY), None);
        assert_eq!(local_refusal(&build(OLD), executable), None);
        assert_eq!(release.refusal(&build(OLD)), None);

        // Not built by the release workflow.
        let mut local = build(OLD);
        local.variant = None;
        assert_eq!(
            local_refusal(&local, executable),
            Some(Refusal::NotReleaseBuild)
        );
        assert_eq!(release.refusal(&local), Some(Refusal::NotReleaseBuild));

        // Installed by Nix.
        let store = Path::new("/nix/store/abc-subraumctl/bin/subraumctl");
        let refusal = local_refusal(&build(OLD), store).unwrap();
        assert_eq!(refusal, Refusal::NixStore { path: store.into() });
        assert!(refusal.to_string().contains("flake or profile"));

        // No archive for this target and variant.
        let mut other = build(OLD);
        other.variant = Some("desktop".into());
        let missing = other.asset_name(SUBRAUMCTL, NEW).unwrap();
        let refusal = release.refusal(&other).unwrap();
        assert!(refusal.to_string().contains(&missing), "{refusal}");
        let result = server.client().install(&other, &release, executable).await;
        assert!(matches!(
            result,
            Err(Error::Refused(Refusal::MissingAsset { name, .. })) if name == missing
        ));

        // A read-only directory. Root may write anywhere, so there is nothing
        // to observe then.
        let root = std::fs::metadata("/proc/self").is_ok_and(|meta| meta.uid() == 0);
        if !root {
            let directory = installed.directory.path();
            std::fs::set_permissions(directory, Permissions::from_mode(0o555)).unwrap();
            let refusal = local_refusal(&build(OLD), executable);
            let result = server
                .client()
                .install(&build(OLD), &release, executable)
                .await;
            std::fs::set_permissions(directory, Permissions::from_mode(0o755)).unwrap();
            let expected = Refusal::NotWritable {
                path: directory.into(),
            };
            assert!(
                expected
                    .to_string()
                    .contains(&directory.display().to_string())
            );
            assert_eq!(refusal, Some(expected));
            assert!(matches!(result, Err(Error::Refused(_))));

            std::fs::set_permissions(executable, Permissions::from_mode(0o555)).unwrap();
            assert_eq!(
                local_refusal(&build(OLD), executable),
                Some(Refusal::NotWritable {
                    path: executable.clone()
                })
            );
        }
        assert_eq!(std::fs::read(executable).unwrap(), OLD_BINARY);
    }
}
