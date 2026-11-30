use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub prefix_dir: PathBuf,
    pub log_file: PathBuf,
    pub scale_file: PathBuf,
    pub stamp_file: PathBuf,
    pub dpi_file: PathBuf,
}

impl AppPaths {
    /// Resolve application paths using environment overrides or macOS defaults.
    ///
    /// - `HPCK_DATA_DIR`: overrides the base data dir (default: `~/Library/Application Support/hp-prime-ck`)
    /// - `HPCK_PREFIX`: overrides the Wine prefix dir (default: `<data_dir>/prefix`)
    /// - Logs default to `~/Library/Logs/hp-prime-ck/hpck.log`
    pub fn resolve() -> anyhow::Result<Self> {
        let home_str = std::env::var("HOME")
            .map_err(|_| anyhow::anyhow!("HOME environment variable is not set"))?;
        let home = PathBuf::from(home_str);

        let data_env = std::env::var("HPCK_DATA_DIR").ok();
        let prefix_env = std::env::var("HPCK_PREFIX").ok();

        Self::resolve_with(&home, data_env.as_deref(), prefix_env.as_deref())
    }

    /// Resolve paths given an explicit home directory and optional overrides.
    pub fn resolve_with(
        home: &Path,
        data_override: Option<&str>,
        prefix_override: Option<&str>,
    ) -> anyhow::Result<Self> {
        let data_dir = match data_override.filter(|s| !s.trim().is_empty()) {
            Some(custom) => PathBuf::from(custom),
            None => home.join("Library/Application Support/hp-prime-ck"),
        };

        let prefix_dir = match prefix_override.filter(|s| !s.trim().is_empty()) {
            Some(custom) => PathBuf::from(custom),
            None => data_dir.join("prefix"),
        };

        let log_file = home.join("Library/Logs/hp-prime-ck/hpck.log");
        let scale_file = data_dir.join("scale");
        let stamp_file = prefix_dir.join(".hpck-installed");
        let dpi_file = data_dir.join("dpi");

        Ok(Self {
            data_dir,
            prefix_dir,
            log_file,
            scale_file,
            stamp_file,
            dpi_file,
        })
    }

    /// Ensure that base directories exist on disk.
    pub fn ensure_dirs(&self) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::create_dir_all(&self.prefix_dir)?;
        if let Some(parent) = self.log_file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundlePaths {
    pub resources_dir: PathBuf,
    pub wine_dir: PathBuf,
    pub payload_dir: PathBuf,
}

impl BundlePaths {
    /// Resolve bundle paths from the currently running executable.
    pub fn from_current_exe() -> anyhow::Result<Self> {
        let exe = std::env::current_exe()?;
        Self::from_exe_path(&exe)
    }

    /// Resolve bundle paths from a given executable path.
    /// Expects standard macOS bundle layout: `<app>/Contents/MacOS/<binary>`.
    pub fn from_exe_path(exe: &Path) -> anyhow::Result<Self> {
        let parent = exe
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Executable path has no parent: {}", exe.display()))?;
        let contents = parent
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Executable parent has no parent: {}", exe.display()))?;

        if parent.file_name().and_then(|s| s.to_str()) == Some("MacOS")
            && contents.file_name().and_then(|s| s.to_str()) == Some("Contents")
        {
            let resources_dir = contents.join("Resources");
            let wine_dir = resources_dir.join("wine");
            let payload_dir = resources_dir.join("payload");
            Ok(Self {
                resources_dir,
                wine_dir,
                payload_dir,
            })
        } else {
            anyhow::bail!(
                "Executable is not inside a macOS bundle (expected Contents/MacOS/<binary>): {}",
                exe.display()
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_paths_env_overrides() {
        let fake_home = PathBuf::from("/Users/testuser");
        let data_override = "/custom/data/hpck";
        let prefix_override = "/custom/prefix/wine";

        let paths =
            AppPaths::resolve_with(&fake_home, Some(data_override), Some(prefix_override)).unwrap();

        assert_eq!(paths.data_dir, PathBuf::from("/custom/data/hpck"));
        assert_eq!(paths.prefix_dir, PathBuf::from("/custom/prefix/wine"));
        assert_eq!(paths.scale_file, PathBuf::from("/custom/data/hpck/scale"));
        assert_eq!(paths.dpi_file, PathBuf::from("/custom/data/hpck/dpi"));
        assert_eq!(
            paths.stamp_file,
            PathBuf::from("/custom/prefix/wine/.hpck-installed")
        );
        assert_eq!(
            paths.log_file,
            PathBuf::from("/Users/testuser/Library/Logs/hp-prime-ck/hpck.log")
        );
    }

    #[test]
    fn test_paths_default_no_overrides() {
        let fake_home = PathBuf::from("/Users/testuser");
        let paths = AppPaths::resolve_with(&fake_home, None, None).unwrap();

        let expected_data =
            PathBuf::from("/Users/testuser/Library/Application Support/hp-prime-ck");
        assert_eq!(paths.data_dir, expected_data);
        assert_eq!(paths.prefix_dir, expected_data.join("prefix"));
        assert_eq!(paths.scale_file, expected_data.join("scale"));
        assert_eq!(paths.dpi_file, expected_data.join("dpi"));
        assert_eq!(
            paths.stamp_file,
            expected_data.join("prefix/.hpck-installed")
        );
        assert_eq!(
            paths.log_file,
            PathBuf::from("/Users/testuser/Library/Logs/hp-prime-ck/hpck.log")
        );
    }

    #[test]
    fn test_paths_empty_string_overrides_use_defaults() {
        let fake_home = PathBuf::from("/Users/testuser");
        let paths = AppPaths::resolve_with(&fake_home, Some("   "), Some("")).unwrap();

        let expected_data =
            PathBuf::from("/Users/testuser/Library/Application Support/hp-prime-ck");
        assert_eq!(paths.data_dir, expected_data);
        assert_eq!(paths.prefix_dir, expected_data.join("prefix"));
    }

    #[test]
    fn test_bundle_paths_from_exe() {
        let fake_exe =
            PathBuf::from("/Applications/HP Prime Connectivity Kit.app/Contents/MacOS/hp-prime-ck");
        let bundle = BundlePaths::from_exe_path(&fake_exe).unwrap();
        assert_eq!(
            bundle.resources_dir,
            PathBuf::from("/Applications/HP Prime Connectivity Kit.app/Contents/Resources")
        );
        assert_eq!(
            bundle.wine_dir,
            PathBuf::from("/Applications/HP Prime Connectivity Kit.app/Contents/Resources/wine")
        );
        assert_eq!(
            bundle.payload_dir,
            PathBuf::from("/Applications/HP Prime Connectivity Kit.app/Contents/Resources/payload")
        );
    }

    #[test]
    fn test_bundle_paths_invalid_layout() {
        let non_bundle_exe = PathBuf::from("/usr/local/bin/hp-prime-ck");
        let err = BundlePaths::from_exe_path(&non_bundle_exe);
        assert!(err.is_err());
    }
}
