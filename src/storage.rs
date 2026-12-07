use std::io::{self, Write};
use std::path::Path;
use tempfile::NamedTempFile;

/// Publish a complete file even when two app instances save at the same time.
pub fn replace(path: impl AsRef<Path>, bytes: &[u8]) -> io::Result<()> {
    let path = path.as_ref();
    let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut temp = NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_existing_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        replace(&path, br#"{"elo":1500}"#).unwrap();
        replace(&path, br#"{"elo":800}"#).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), br#"{"elo":800}"#);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
