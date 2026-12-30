use std::path::PathBuf;

/// Returns the current user's home directory if an appropriate environment
/// variable is set (`USERPROFILE` on Windows, `HOME` on Unix, with cross-fallback
/// to match legacy behavior across environments).
pub fn try_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()))
            .map(PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
            .map(PathBuf::from)
    }
}

/// Returns the current user's home directory, falling back to `.` if unset.
pub fn home_dir() -> PathBuf {
    try_home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// Returns the platform-appropriate configuration directory for `pctx`.
///
/// - Linux/Unix: `$XDG_CONFIG_HOME/pctx` or `$HOME/.config/pctx`
/// - macOS: `$HOME/Library/Application Support/pctx`
/// - Windows: `%APPDATA%\pctx` or `%USERPROFILE%\.pctx`
pub fn config_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(|p| PathBuf::from(p).join("pctx"))
            .unwrap_or_else(|| home_dir().join(".pctx"))
    }
    #[cfg(target_os = "macos")]
    {
        home_dir()
            .join("Library")
            .join("Application Support")
            .join("pctx")
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(|p| PathBuf::from(p).join("pctx"))
            .unwrap_or_else(|| home_dir().join(".config").join("pctx"))
    }
}

/// Returns the platform-appropriate data directory for `pctx`.
///
/// - Linux/Unix: `$XDG_DATA_HOME/pctx` or `$HOME/.local/share/pctx`
/// - macOS: `$HOME/Library/Application Support/pctx`
/// - Windows: `%LOCALAPPDATA%\pctx` or `%USERPROFILE%\.pctx`
pub fn data_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(|p| PathBuf::from(p).join("pctx"))
            .unwrap_or_else(|| home_dir().join(".pctx"))
    }
    #[cfg(target_os = "macos")]
    {
        home_dir()
            .join("Library")
            .join("Application Support")
            .join("pctx")
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(|p| PathBuf::from(p).join("pctx"))
            .unwrap_or_else(|| home_dir().join(".local").join("share").join("pctx"))
    }
}

/// Returns the directory where `pctx setup` installs the binary.
pub fn bin_dir() -> PathBuf {
    home_dir().join(".gemini").join("bin")
}

/// Returns the default `pctx` vault directory (`~/PctxVault`).
pub fn default_vault_dir() -> PathBuf {
    home_dir().join("PctxVault")
}

/// Returns the default runtime rules directory (`~/.pctx/rules`).
pub fn default_rules_dir() -> PathBuf {
    home_dir().join(".pctx").join("rules")
}
