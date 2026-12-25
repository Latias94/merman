//! Crash-recoverable atomic file replacement and multi-file publication
//! transactions for Merman.

pub const IO_CHUNK_BYTES: usize = 8 * 1024;

#[cfg(feature = "atomic")]
pub use same_file;

#[cfg(feature = "atomic")]
pub mod atomic;
#[cfg(feature = "journal")]
pub mod engine;
#[cfg(feature = "atomic")]
pub mod identity;
#[cfg(feature = "journal")]
pub mod journal;

/// Returns `true` when `metadata` (obtained via [`std::fs::symlink_metadata`]) refers to a
/// symbolic link or, on Windows, any NTFS reparse point (including unprivileged directory
/// junctions and mount points, where `FileType::is_symlink()` returns `false`).
pub fn is_link(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_type().is_symlink()
            || (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Returns `true` when `entry` refers to a symbolic link or, on Windows, any NTFS reparse
/// point (including unprivileged directory junctions and mount points).
pub fn is_dir_entry_link(entry: &std::fs::DirEntry) -> std::io::Result<bool> {
    #[cfg(windows)]
    {
        Ok(is_link(&entry.metadata()?))
    }
    #[cfg(not(windows))]
    {
        Ok(entry.file_type()?.is_symlink())
    }
}

/// Returns `true` when `component` uses a reserved Windows DOS device name
/// (case-insensitive, ignoring extensions and trailing spaces), including
/// `CON`, `PRN`, `AUX`, `NUL`, `CLOCK$`, `CONIN$`, `CONOUT$`, and numbered
/// `COM`/`LPT` ports (`1`–`9` plus Unicode superscripts `¹`, `²`, `³`).
pub fn is_windows_reserved_device_name(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    let numbered_device = ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
    ) || numbered_device
}

#[cfg(test)]
mod tests {
    use super::is_windows_reserved_device_name;

    #[test]
    fn windows_reserved_device_names_cover_clock_and_numbered_ports() {
        for name in [
            "CON",
            "con.svg",
            "PRN",
            "AUX.txt",
            "NUL",
            "CLOCK$",
            "clock$.html",
            "CONIN$",
            "CONOUT$",
            "COM1",
            "com9.svg",
            "LPT1",
            "LPT²",
            "NUL .svg",
        ] {
            assert!(
                is_windows_reserved_device_name(name),
                "expected reserved: {name}"
            );
        }
        for name in ["console.svg", "clock.svg", "COM0", "LPT10", "diagram-1.svg"] {
            assert!(
                !is_windows_reserved_device_name(name),
                "expected allowed: {name}"
            );
        }
    }

    #[test]
    fn is_link_returns_false_for_regular_files_and_directories() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("regular.txt");
        let subdir = dir.path().join("subdir");
        std::fs::write(&file, b"ok").unwrap();
        std::fs::create_dir(&subdir).unwrap();

        assert!(!super::is_link(&std::fs::symlink_metadata(&file).unwrap()));
        assert!(!super::is_link(
            &std::fs::symlink_metadata(&subdir).unwrap()
        ));
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let entry = entry.unwrap();
            assert!(!super::is_dir_entry_link(&entry).unwrap());
        }
    }

    #[cfg(windows)]
    #[test]
    fn is_link_detects_windows_ntfs_directory_junction() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target_dir");
        let junction = dir.path().join("junction_dir");
        std::fs::create_dir(&target).unwrap();

        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction.to_string_lossy(),
                &target.to_string_lossy(),
            ])
            .status()
            .expect("invoke cmd mklink /J");
        assert!(
            status.success(),
            "mklink /J should succeed without elevation"
        );

        let meta = std::fs::symlink_metadata(&junction).unwrap();
        assert!(
            super::is_link(&meta),
            "is_link must detect NTFS directory junction reparse points"
        );
        let entry = std::fs::read_dir(dir.path())
            .unwrap()
            .map(Result::unwrap)
            .find(|entry| entry.file_name() == "junction_dir")
            .expect("junction_dir entry");
        assert!(
            super::is_dir_entry_link(&entry).unwrap(),
            "is_dir_entry_link must detect NTFS directory junction reparse points"
        );
    }
}
