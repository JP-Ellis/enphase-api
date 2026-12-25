//! File-backed token storage.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::{Token, TokenStore};
use crate::error::Result;

/// A [`TokenStore`] that keeps the token in a file.
///
/// On unix the file is written with mode `0600`.
#[derive(Debug, Clone)]
pub struct FileTokenStore {
    /// Location of the token file.
    path: PathBuf,
}

impl FileTokenStore {
    /// Create a store backed by the file at `path`.
    #[inline]
    #[must_use = "constructing a `FileTokenStore` has no effect unless it is used"]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

impl TokenStore for FileTokenStore {
    #[inline]
    fn load(&self) -> Result<Option<Token>> {
        let bytes = match std::fs::read(&self.path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        Ok(core::str::from_utf8(&bytes)
            .ok()
            .and_then(|raw| Token::parse(raw).ok())
            .filter(|token| !token.is_expired()))
    }

    #[inline]
    fn save(&self, token: &Token) -> Result<()> {
        write_private(&self.path, token.as_str())
    }
}

/// Write `contents` to `path`, restricting the file to its owner on unix.
fn write_private(path: &Path, contents: &str) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};

        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(contents.as_bytes())?;
        // `mode` above only applies when the file is created; reassert 0600 so
        // an overwrite of a pre-existing file is tightened too.
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, contents.as_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use rstest::rstest;
    use serde_json::json;

    use super::*;
    use crate::auth::test_support::jwt;

    /// A unique path under the temp dir, removed on drop.
    struct TempPath(PathBuf);

    impl TempPath {
        fn new(name: &str) -> Self {
            Self(std::env::temp_dir().join(format!("enphase-api-{}-{name}", std::process::id())))
        }
    }

    impl Drop for TempPath {
        fn drop(&mut self) {
            drop(std::fs::remove_file(&self.0));
        }
    }

    #[test]
    fn file_store_round_trip() {
        let path = TempPath::new("round-trip");
        let store = FileTokenStore::new(&path.0);
        let token = Token::parse(&jwt(
            &json!({"exp": 4_102_444_800_u64, "enphaseUser": "owner"}),
        ))
        .expect("valid token");

        store.save(&token).expect("save succeeds");
        assert_eq!(store.load().expect("load succeeds"), Some(token));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path.0)
                .expect("file exists")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[rstest]
    #[case::expired_jwt("expired_jwt", Some(jwt(&json!({"exp": 1_u64, "enphaseUser": "owner"})).into_bytes()))]
    #[case::garbage("garbage", Some(b"not a token".to_vec()))]
    #[case::non_utf8("non_utf8", Some(vec![0xff, 0xfe, 0x00]))]
    #[case::missing_file("missing_file", None)]
    fn file_store_ignores(#[case] id: &str, #[case] contents: Option<Vec<u8>>) {
        let path = TempPath::new(&format!("ignores-{id}"));
        if let Some(bytes) = &contents {
            std::fs::write(&path.0, bytes).expect("fixture written");
        }
        let store = FileTokenStore::new(&path.0);
        assert_eq!(store.load().expect("load succeeds"), None);
    }
}
