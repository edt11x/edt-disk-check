//! Application version and build identity.
//!
//! The semver in `Cargo.toml` is the source of truth and is bumped whenever we
//! add user-visible functionality. The build script stamps `EDT_BUILD_DATE`
//! (UTC `YYYY-MM-DD`) into the binary at compile time.

/// Semver from `Cargo.toml` (e.g. `0.2.0`). Bump the minor when adding features.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// UTC calendar date this binary was compiled (`YYYY-MM-DD`), or `"unknown"`.
pub const BUILD_DATE: &str = env!("EDT_BUILD_DATE");

/// Window / header title including the version, e.g. `USB Disk Checker 0.2.0`.
pub fn window_title() -> String {
    format!("USB Disk Checker {VERSION}")
}

/// First Log line shown when the application starts.
pub fn startup_log_message() -> String {
    format!("Application started — USB Disk Checker {VERSION} (built {BUILD_DATE})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_semver_shaped() {
        let parts: Vec<_> = VERSION.split('.').collect();
        assert_eq!(
            parts.len(),
            3,
            "VERSION must be MAJOR.MINOR.PATCH, got {VERSION}"
        );
        for p in parts {
            assert!(
                p.chars().all(|c| c.is_ascii_digit()),
                "VERSION segment must be numeric, got {VERSION}"
            );
        }
    }

    #[test]
    fn window_title_includes_product_and_version() {
        let t = window_title();
        assert!(t.starts_with("USB Disk Checker "), "title={t}");
        assert!(t.contains(VERSION), "title={t} missing {VERSION}");
    }

    #[test]
    fn startup_log_announces_start_version_and_build_date() {
        let msg = startup_log_message();
        assert!(msg.contains("Application started"), "msg={msg}");
        assert!(msg.contains(VERSION), "msg={msg}");
        assert!(msg.contains("built "), "msg={msg}");
        assert!(
            msg.contains(BUILD_DATE),
            "msg={msg} missing build date {BUILD_DATE}"
        );
    }

    #[test]
    fn build_date_is_iso_or_unknown() {
        if BUILD_DATE == "unknown" {
            return;
        }
        let parts: Vec<_> = BUILD_DATE.split('-').collect();
        assert_eq!(
            parts.len(),
            3,
            "BUILD_DATE must be YYYY-MM-DD, got {BUILD_DATE}"
        );
        assert_eq!(parts[0].len(), 4);
        assert_eq!(parts[1].len(), 2);
        assert_eq!(parts[2].len(), 2);
    }
}
