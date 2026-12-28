//! Regression coverage for bounded, cancellable reads and regular-file validation.

#[cfg(unix)]
use super::CancellableReader;
use super::MAX_READ_FILE_BYTES;
use crate::ReadFileOptions;
use crate::local_file_system::LOCAL_FS;
use codex_utils_path_uri::PathUri;
use pretty_assertions::assert_eq;
use tempfile::TempDir;
use test_case::test_case;

#[test_case(true ; "follow")]
#[test_case(false ; "no_follow")]
#[tokio::test]
async fn reads_file_larger_than_tokio_buffer(follow_symlinks: bool) -> anyhow::Result<()> {
    let directory = TempDir::new()?;
    let path = directory.path().canonicalize()?.join("large.bin");
    let contents = vec![0x5a; 4 * 1024 * 1024];
    std::fs::write(&path, &contents)?;
    assert_eq!(
        LOCAL_FS
            .read_file(
                &PathUri::from_host_native_path(&path)?,
                ReadFileOptions { follow_symlinks },
                /*sandbox*/ None,
            )
            .await?,
        contents,
    );
    Ok(())
}

#[test_case(true ; "follow")]
#[test_case(false ; "no_follow")]
#[tokio::test]
async fn rejects_oversized_file(follow_symlinks: bool) -> anyhow::Result<()> {
    let directory = TempDir::new()?;
    let path = directory.path().canonicalize()?.join("oversized.bin");
    std::fs::File::create(&path)?.set_len(MAX_READ_FILE_BYTES + 1)?;
    let error = LOCAL_FS
        .read_file(
            &PathUri::from_host_native_path(&path)?,
            ReadFileOptions { follow_symlinks },
            /*sandbox*/ None,
        )
        .await
        .expect_err("oversized file must be rejected before allocation");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    Ok(())
}

/// No name is on the list of what is private but the usual one, and no link leads to the others.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_private_file_is_refused_by_every_name_that_macos_gives_it() -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;
    use std::path::PathBuf;
    let directory = TempDir::new()?;
    let folder = directory.path().canonicalize()?;
    for name in ["private", "open"] {
        std::fs::write(folder.join(name), name)?;
    }
    let read = async |path: PathBuf| {
        let private = vec![folder.join("private")];
        let path = codex_utils_absolute_path::AbsolutePathBuf::from_absolute_path(path)?;
        super::read_file(path, ReadFileOptions::default(), private).await
    };
    let names = |name: &str| -> std::io::Result<Vec<PathBuf>> {
        let path = folder.join(name);
        let (own, usual) = (path.metadata()?, path.display());
        let mut names = vec![
            path.clone(),
            format!("/System/Volumes/Data{usual}").into(),
            format!("/.vol/{}/{}", own.dev(), own.ino()).into(),
            format!("/.nofollow{usual}").into(),
            folder.join(name.to_uppercase()),
        ];
        // An earlier system, or a disk that tells the case of names, does not have them all.
        names.retain(|name| name.exists());
        assert!(names.len() > 1);
        Ok(names)
    };
    for name in names("private")? {
        let refused = read(name.clone()).await.unwrap_err();
        let kind = std::io::ErrorKind::PermissionDenied;
        assert_eq!(refused.kind(), kind, "{}", name.display());
    }
    for name in names("open")? {
        assert_eq!(read(name).await?, b"open");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn cancellation_stops_a_reader_after_its_first_chunk() -> anyhow::Result<()> {
    use std::io::Read;
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use tokio_util::sync::CancellationToken;

    let (socket, mut writer) = UnixStream::pair()?;
    let cancelled = CancellationToken::new();
    let (reached_tx, reached_rx) = std::sync::mpsc::channel();
    let (resume_tx, resume_rx) = std::sync::mpsc::channel::<()>();
    let worker = std::thread::spawn({
        let cancelled = cancelled.clone();
        move || -> std::io::Result<()> {
            let mut reader = CancellableReader {
                reader: socket,
                cancelled,
            };
            let mut first = [0];
            reader.read_exact(&mut first)?;
            let _ = reached_tx.send(first);
            let _ = resume_rx.recv();
            reader.read_to_end(&mut Vec::new()).map(|_| ())
        }
    });
    writer.write_all(b"x")?;
    let first = reached_rx.recv()?;
    cancelled.cancel();
    // Closing the peer also makes a missing cancellation check fail without hanging the test.
    drop(writer);
    drop(resume_tx);
    let error = worker
        .join()
        .unwrap()
        .expect_err("cancelled read must stop");
    assert_eq!((first, error.kind()), (*b"x", std::io::ErrorKind::Other));
    Ok(())
}
