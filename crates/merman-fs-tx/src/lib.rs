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
}
