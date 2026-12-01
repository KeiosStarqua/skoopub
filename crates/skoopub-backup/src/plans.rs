//! Pure staging and restore plans. Nothing here touches the file system:
//! callers supply the local roots and, for Firefox, the profile directories
//! discovered from `profiles.ini`.

use std::path::{Path, PathBuf};

use crate::App;

/// Local roots the two PowerShell scripts resolve from environment variables.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalPaths {
    pub home: PathBuf,
    pub appdata: PathBuf,       // %APPDATA%
    pub local_appdata: PathBuf, // %LOCALAPPDATA%
    pub repo_root: PathBuf,     // the skoopub checkout, for manifests/repos.json
}

impl LocalPaths {
    pub fn from_env() -> Self {
        use std::env;
        let home = env::var_os("USERPROFILE")
            .or_else(|| env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(env::temp_dir);
        // shortcut: no Windows env off-Windows; the fallbacks only keep `plan`
        // printable there, the real paths come from the environment.
        let appdata = env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        let local_appdata = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        let repo_root = env::var_os("SKOOP_REPO")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("repos/skoopub"));
        Self {
            home,
            appdata,
            local_appdata,
            repo_root,
        }
    }

    pub fn firefox_base(&self) -> PathBuf {
        self.appdata.join("Mozilla/Firefox")
    }
    pub fn vicinae_dir(&self) -> PathBuf {
        self.local_appdata.join("vicinae")
    }
    pub fn atuin_dir(&self) -> PathBuf {
        self.home.join(".atuin")
    }
    /// LINE keeps the whole profile (encrypted chat database, settings and
    /// login tokens) under `%LOCALAPPDATA%\LINE\Data`.
    pub fn line_data(&self) -> PathBuf {
        self.local_appdata.join("LINE").join("Data")
    }
    pub fn ssh_dir(&self) -> PathBuf {
        self.home.join(".ssh")
    }
    pub fn markers_dir(&self) -> PathBuf {
        self.local_appdata.join("skoop")
    }

    pub fn opencode(&self) -> OpenCodePaths {
        OpenCodePaths {
            config: self.home.join(".config/opencode"),
            data: self.home.join(".local/share/opencode"),
            state: self.home.join(".local/state/opencode"),
            local_appdata: self.local_appdata.join("opencode"),
        }
    }
}

/// The four paths `Get-OpenCodePaths` resolves; `opencode debug paths` can
/// override config/data/state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenCodePaths {
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub local_appdata: PathBuf,
}

/// Parse the `config|data|state <path>` lines of `opencode debug paths`,
/// keeping the defaults for anything the CLI did not print.
pub fn opencode_paths_from_debug(text: &str, defaults: &OpenCodePaths) -> OpenCodePaths {
    let mut paths = defaults.clone();
    for line in text.lines() {
        let mut parts = line.splitn(2, char::is_whitespace);
        let key = parts.next().unwrap_or("").trim();
        let value = parts.next().unwrap_or("").trim();
        if value.is_empty() {
            continue;
        }
        match key {
            "config" => paths.config = PathBuf::from(value),
            "data" => paths.data = PathBuf::from(value),
            "state" => paths.state = PathBuf::from(value),
            _ => {}
        }
    }
    paths
}

/// Parse `[ProfileN]` sections of profiles.ini the way the scripts do. Only
/// `Path` and `IsRelative=1` matter; existence checks stay with the caller.
pub fn firefox_profile_dirs(ini_text: &str, base: &Path) -> Vec<PathBuf> {
    let mut sections: Vec<Vec<(String, String)>> = Vec::new();
    let mut current: Option<Vec<(String, String)>> = None;
    for line in ini_text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if !name.is_empty() {
                if let Some(done) = current.take() {
                    sections.push(done);
                }
                current = Some(Vec::new());
            }
        } else if let Some((key, value)) = line.split_once('=') {
            if let Some(section) = &mut current {
                section.push((key.trim().to_string(), value.trim().to_string()));
            }
        }
    }
    if let Some(done) = current {
        sections.push(done);
    }

    let mut paths = Vec::new();
    for section in sections {
        let Some(raw) = section.iter().find(|(k, _)| k == "Path").map(|(_, v)| v) else {
            continue;
        };
        let relative = section
            .iter()
            .find(|(k, _)| k == "IsRelative")
            .map(|(_, v)| v == "1")
            .unwrap_or(false);
        let path = if relative {
            base.join(raw)
        } else {
            PathBuf::from(raw)
        };
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

/// robocopy `/XD` / `/XF` and tar `--exclude` rules. `only_files` narrows a
/// directory copy to matching file names (the `~/.ssh` key selection).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ExcludeRules {
    pub dirs: &'static [&'static str],
    pub files: &'static [&'static str],
    pub only_files: &'static [&'static str],
}

impl ExcludeRules {
    pub fn excludes_dir(&self, name: &str) -> bool {
        matches_any(self.dirs, name)
    }
    pub fn excludes_file(&self, name: &str) -> bool {
        matches_any(self.files, name)
    }
    pub fn selects_file(&self, name: &str) -> bool {
        (self.only_files.is_empty() || matches_any(self.only_files, name))
            && !self.excludes_file(name)
    }
}

/// Minimal `*`-only, ASCII case-insensitive wildcard match - enough for
/// `id_*`, `*.pub`, `*.db-wal`, `auth.*.json`.
fn matches_any(patterns: &[&str], name: &str) -> bool {
    patterns.iter().any(|p| wildcard(p, name))
}

/// The same matcher, shared with the storage auth wipe's `auth.*.json` rule.
pub(crate) fn wildcard_match(pattern: &str, name: &str) -> bool {
    wildcard(pattern, name)
}

fn wildcard(pattern: &str, name: &str) -> bool {
    let p = pattern.as_bytes();
    let n = name.as_bytes();
    let (mut pi, mut ni) = (0usize, 0usize);
    let mut star = None;
    let mut retry = 0usize;
    while ni < n.len() {
        if pi < p.len() && (p[pi] == b'*' || p[pi].eq_ignore_ascii_case(&n[ni])) {
            if p[pi] == b'*' {
                star = Some(pi);
                retry = ni;
                pi += 1;
            } else {
                pi += 1;
                ni += 1;
            }
        } else if let Some(s) = star {
            pi = s + 1;
            retry += 1;
            ni = retry;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

pub const FIREFOX_BACKUP_EXCLUDES: ExcludeRules = ExcludeRules {
    dirs: &[],
    files: &["parent.lock"],
    only_files: &[],
};
pub const FIREFOX_PROFILE_REQUIRED: [&str; 2] = ["prefs.js", "places.sqlite"];
pub const FIREFOX_DOWNLOAD_EXCLUDES: [&str; 9] = [
    "cache",
    "cache2",
    "startupCache",
    "offlineCache",
    "thumbnails",
    "jumpListCache",
    "gmp-widevinecdm",
    "gmp-gmpopenh264",
    "widevinecdm.dll",
];
/// The same list split for path-level filtering: deep browser caches exceed
/// MAX_PATH on Windows and the plugin DLL is machine-local.
pub const FIREFOX_RESTORE_EXCLUDES: ExcludeRules = ExcludeRules {
    dirs: &[
        "cache",
        "cache2",
        "startupCache",
        "offlineCache",
        "thumbnails",
        "jumpListCache",
        "gmp-widevinecdm",
        "gmp-gmpopenh264",
    ],
    files: &["widevinecdm.dll"],
    only_files: &[],
};
pub const VICINAE_EXCLUDES: ExcludeRules = ExcludeRules {
    dirs: &["cache"],
    files: &[],
    only_files: &[],
};
pub const VICINAE_MASTER_KEY_CREDENTIAL: &str = "vicinae-master-key";
pub const ATUIN_PURGE_FILES: [&str; 2] = ["*.db-wal", "*.db-shm"];
pub const PEAR_SCOPES: [&str; 2] = ["roaming", "local"];
pub const PEAR_APPS: [&str; 2] = ["YouTube Music", "Pear Desktop"];
pub const PEAR_REQUIRED_IF_PRESENT: [&str; 2] = ["Network/Cookies", "Local State"];
pub const PEAR_EXCLUDES: ExcludeRules = ExcludeRules {
    dirs: &[
        "Cache",
        "Code Cache",
        "GPUCache",
        "GPUPersistentCache",
        "GrShaderCache",
        "ShaderCache",
        "DawnGraphiteCache",
        "DawnWebGPUCache",
        "VideoDecodeStats",
    ],
    files: &["lockfile"],
    only_files: &[],
};
pub const PEAR_PURGE_FILES: [&str; 1] = ["lockfile"];
pub const OPENCODE_CONFIG_EXCLUDES: ExcludeRules = ExcludeRules {
    dirs: &[],
    files: &["service.json", "auth.json"],
    only_files: &[],
};
pub const OPENCODE_STATE_EXCLUDES: ExcludeRules = ExcludeRules {
    dirs: &["locks", "pty"],
    files: &["service.json"],
    only_files: &[],
};
/// `data` holds the session database (`opencode.db` with its `-wal`/`-shm`
/// sidecars); `log` is diagnostics. Copy while OpenCode is closed - a running
/// app rewrites the database.
pub const OPENCODE_DATA_EXCLUDES: ExcludeRules = ExcludeRules {
    dirs: &["log"],
    files: &[],
    only_files: &[],
};
/// Claude Code keeps caches and per-process state next to user data in
/// `~/.claude`, so the snapshot names what it keeps.
pub const CLAUDE_FILES: [&str; 6] = [
    ".credentials.json",
    "settings.json",
    "settings.local.json",
    "keybindings.json",
    "CLAUDE.md",
    "history.jsonl",
];
pub const CLAUDE_DIRS: [&str; 14] = [
    "projects",
    // Session state: transcripts Claude Code lists, the per-session env and the
    // file-edit history `/rewind` restores. `sessions` is empty until the first
    // session under the newer layout.
    "sessions",
    "session-env",
    "file-history",
    "agents",
    "commands",
    "skills",
    "hooks",
    "rules",
    "output-styles",
    "plans",
    "todos",
    "tasks",
    "plugins",
];
/// Downloaded plugin content; applied to `plugins` only, so a project or skill
/// folder with one of these names is still saved.
pub const CLAUDE_PLUGIN_EXCLUDES: ExcludeRules = ExcludeRules {
    dirs: &["cache", "marketplaces"],
    files: &[],
    only_files: &[],
};
/// LINE downloads its call/media-player plugins into `Data\plugin` (hundreds
/// of MB, re-fetched on demand); the chat database and settings stay.
pub const LINE_EXCLUDES: ExcludeRules = ExcludeRules {
    dirs: &["plugin"],
    files: &[],
    only_files: &[],
};
pub const SSH_INCLUDE_PATTERNS: [&str; 4] = ["id_*", "*.pub", "config", "key*"];
pub const SSH_EXCLUDES: ExcludeRules = ExcludeRules {
    dirs: &[],
    files: &["known_hosts"],
    only_files: &SSH_INCLUDE_PATTERNS,
};

/// The `~/.ssh` selection regex from both scripts, expressed as include/exclude
/// rules (`known_hosts` is host metadata, never reusable key material).
pub fn ssh_key_name(name: &str) -> bool {
    SSH_EXCLUDES.selects_file(name)
}

/// A pure "source -> path inside `<stamp>/<app>`" entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceSpec {
    pub from: PathBuf,
    pub to: PathBuf,
    pub tree: bool,
    pub excludes: ExcludeRules,
    pub optional: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SnapshotPlan {
    pub app: App,
    pub stamp: String,
    pub sources: Vec<SourceSpec>,
    /// Paths that must exist in the staged snapshot before upload.
    pub required: Vec<PathBuf>,
    /// Minimum file count the remote verification expects.
    pub min_files: usize,
}

/// A pure "path inside the snapshot -> local destination" entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RestoreSpec {
    pub from: PathBuf,
    pub to: PathBuf,
    pub tree: bool,
    pub excludes: ExcludeRules,
    /// Existing local files matching these patterns are deleted before copy.
    pub purge_files: &'static [&'static str],
    /// Keep a `.bak.<stamp>` copy of an existing destination.
    pub backup: bool,
    pub optional: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RestorePlan {
    pub app: App,
    pub stamp: String,
    pub entries: Vec<RestoreSpec>,
}

impl App {
    /// Pure backup plan. `firefox_profiles` comes from `firefox_profile_dirs`.
    pub fn snapshot_plan(
        self,
        paths: &LocalPaths,
        stamp: &str,
        firefox_profiles: &[PathBuf],
    ) -> SnapshotPlan {
        let mut sources = Vec::new();
        let mut required = Vec::new();
        let min_files = match self {
            App::Firefox => {
                let base = paths.firefox_base();
                for name in ["profiles.ini", "installs.ini"] {
                    sources.push(SourceSpec {
                        from: base.join(name),
                        to: PathBuf::from(name),
                        tree: false,
                        excludes: ExcludeRules::default(),
                        optional: true,
                    });
                }
                for profile in firefox_profiles {
                    let leaf = profile.file_name().map(PathBuf::from).unwrap_or_default();
                    sources.push(SourceSpec {
                        from: profile.clone(),
                        to: leaf,
                        tree: true,
                        excludes: FIREFOX_BACKUP_EXCLUDES,
                        optional: false,
                    });
                }
                required.push(PathBuf::from("profiles.ini"));
                2
            }
            App::Vicinae => {
                let base = paths.vicinae_dir();
                for name in ["config", "data", "state"] {
                    sources.push(SourceSpec {
                        from: base.join(name),
                        to: PathBuf::from(name),
                        tree: true,
                        excludes: VICINAE_EXCLUDES,
                        optional: true,
                    });
                }
                // The master key lives in Windows Credential Manager, not a file.
                sources.push(SourceSpec {
                    from: PathBuf::from(format!("credential:{VICINAE_MASTER_KEY_CREDENTIAL}")),
                    to: PathBuf::from("keychain/vicinae-master-key"),
                    tree: false,
                    excludes: ExcludeRules::default(),
                    optional: true,
                });
                required.push(PathBuf::from("config"));
                1
            }
            App::Atuin => {
                let base = paths.atuin_dir();
                for name in ["config.toml", "server.toml"] {
                    sources.push(SourceSpec {
                        from: base.join(name),
                        to: PathBuf::from(name),
                        tree: false,
                        excludes: ExcludeRules::default(),
                        optional: name == "server.toml",
                    });
                }
                sources.push(SourceSpec {
                    from: base.join("data"),
                    to: PathBuf::from("data"),
                    tree: true,
                    // Unlike restore, the backup keeps the -wal/-shm sidecars.
                    excludes: ExcludeRules::default(),
                    optional: false,
                });
                required.push(PathBuf::from("data/history.db"));
                2
            }
            App::Pear => {
                for (rel, from) in pear_roots(paths) {
                    sources.push(SourceSpec {
                        from,
                        to: rel,
                        tree: true,
                        excludes: PEAR_EXCLUDES,
                        optional: true,
                    });
                }
                2
            }
            App::OpenCode => {
                let oc = paths.opencode();
                for (name, from, excludes) in [
                    ("config", oc.config.clone(), OPENCODE_CONFIG_EXCLUDES),
                    ("state", oc.state.clone(), OPENCODE_STATE_EXCLUDES),
                    ("data", oc.data.clone(), OPENCODE_DATA_EXCLUDES),
                ] {
                    sources.push(SourceSpec {
                        from,
                        to: PathBuf::from(name),
                        tree: true,
                        excludes,
                        optional: true,
                    });
                }
                // Credentials are exported by the CLI, not copied from a file.
                sources.push(SourceSpec {
                    from: PathBuf::from("credential:opencode auth export"),
                    to: PathBuf::from("auth/export.json"),
                    tree: false,
                    excludes: ExcludeRules::default(),
                    optional: true,
                });
                for (name, from) in [
                    ("config-auth.json", oc.config.join("auth.json")),
                    ("data-auth.json", oc.data.join("auth.json")),
                    ("localappdata-auth.json", oc.local_appdata.join("auth.json")),
                ] {
                    sources.push(SourceSpec {
                        from,
                        to: PathBuf::from("auth").join(name),
                        tree: false,
                        excludes: ExcludeRules::default(),
                        optional: true,
                    });
                }
                2
            }
            App::Ssh => {
                sources.push(SourceSpec {
                    from: paths.ssh_dir(),
                    // The final `.../<stamp>/ssh` folder already is the app
                    // root: the key files sit directly inside it.
                    to: PathBuf::from("."),
                    tree: true,
                    excludes: SSH_EXCLUDES,
                    optional: true,
                });
                1
            }
            App::Repos => {
                sources.push(SourceSpec {
                    from: paths.repo_root.join("manifests/repos.json"),
                    to: PathBuf::from("repos.json"),
                    tree: false,
                    excludes: ExcludeRules::default(),
                    optional: false,
                });
                required.push(PathBuf::from("repos.json"));
                1
            }
            App::Claude => {
                for (rel, from, tree) in claude_items(paths) {
                    sources.push(SourceSpec {
                        from,
                        excludes: claude_excludes(&rel),
                        to: rel,
                        tree,
                        optional: true,
                    });
                }
                1
            }
        };
        SnapshotPlan {
            app: self,
            stamp: stamp.to_string(),
            sources,
            required,
            min_files,
        }
    }

    /// Pure restore plan, the mirror of `snapshot_plan`.
    pub fn restore_plan(self, paths: &LocalPaths, stamp: &str) -> RestorePlan {
        let mut entries = Vec::new();
        match self {
            App::Firefox => {
                let base = paths.firefox_base();
                for name in ["profiles.ini", "installs.ini"] {
                    entries.push(RestoreSpec {
                        from: PathBuf::from(name),
                        to: base.join(name),
                        tree: false,
                        excludes: ExcludeRules::default(),
                        purge_files: &[],
                        backup: true,
                        optional: true,
                    });
                }
                entries.push(RestoreSpec {
                    from: PathBuf::from("."),
                    to: base.clone(),
                    tree: true,
                    excludes: FIREFOX_RESTORE_EXCLUDES,
                    purge_files: &[],
                    backup: false,
                    optional: false,
                });
            }
            App::Vicinae => {
                let base = paths.vicinae_dir();
                for name in ["config", "data", "state"] {
                    entries.push(RestoreSpec {
                        from: PathBuf::from(name),
                        to: base.join(name),
                        tree: true,
                        excludes: VICINAE_EXCLUDES,
                        purge_files: &[],
                        backup: true,
                        optional: true,
                    });
                }
                entries.push(RestoreSpec {
                    from: PathBuf::from("keychain/vicinae-master-key"),
                    to: PathBuf::from(format!("credential:{VICINAE_MASTER_KEY_CREDENTIAL}")),
                    tree: false,
                    excludes: ExcludeRules::default(),
                    purge_files: &[],
                    backup: false,
                    optional: true,
                });
            }
            App::Atuin => {
                let base = paths.atuin_dir();
                for name in ["config.toml", "server.toml"] {
                    entries.push(RestoreSpec {
                        from: PathBuf::from(name),
                        to: base.join(name),
                        tree: false,
                        excludes: ExcludeRules::default(),
                        purge_files: &[],
                        backup: true,
                        optional: true,
                    });
                }
                entries.push(RestoreSpec {
                    from: PathBuf::from("data"),
                    to: base.join("data"),
                    tree: true,
                    excludes: ExcludeRules::default(),
                    purge_files: &ATUIN_PURGE_FILES,
                    backup: true,
                    optional: true,
                });
            }
            App::Pear => {
                for (scope, app, target) in pear_targets(paths) {
                    entries.push(RestoreSpec {
                        from: PathBuf::from(scope).join(app),
                        to: target,
                        tree: true,
                        excludes: PEAR_EXCLUDES,
                        purge_files: &PEAR_PURGE_FILES,
                        backup: true,
                        optional: true,
                    });
                }
            }
            App::OpenCode => {
                let oc = paths.opencode();
                for (name, target, excludes) in [
                    ("config", oc.config.clone(), OPENCODE_CONFIG_EXCLUDES),
                    ("state", oc.state.clone(), OPENCODE_STATE_EXCLUDES),
                    ("data", oc.data.clone(), OPENCODE_DATA_EXCLUDES),
                ] {
                    entries.push(RestoreSpec {
                        from: PathBuf::from(name),
                        to: target,
                        tree: true,
                        excludes,
                        purge_files: &[],
                        backup: true,
                        optional: true,
                    });
                }
                entries.push(RestoreSpec {
                    from: PathBuf::from("auth/export.json"),
                    to: PathBuf::from("credential:opencode auth import"),
                    tree: false,
                    excludes: ExcludeRules::default(),
                    purge_files: &[],
                    backup: false,
                    optional: true,
                });
                for (name, target) in [
                    ("config-auth.json", oc.config.join("auth.json")),
                    ("data-auth.json", oc.data.join("auth.json")),
                    ("localappdata-auth.json", oc.local_appdata.join("auth.json")),
                ] {
                    entries.push(RestoreSpec {
                        from: PathBuf::from("auth").join(name),
                        to: target,
                        tree: false,
                        excludes: ExcludeRules::default(),
                        purge_files: &[],
                        backup: false,
                        optional: true,
                    });
                }
            }
            App::Ssh => entries.push(RestoreSpec {
                from: PathBuf::from("."),
                to: paths.ssh_dir(),
                tree: true,
                excludes: SSH_EXCLUDES,
                purge_files: &[],
                backup: true,
                optional: true,
            }),
            App::Repos => entries.push(RestoreSpec {
                from: PathBuf::from("repos.json"),
                to: paths.markers_dir().join("repos.json"),
                tree: false,
                excludes: ExcludeRules::default(),
                purge_files: &[],
                backup: true,
                optional: false,
            }),
            App::Claude => {
                for (from, to, tree) in claude_items(paths) {
                    entries.push(RestoreSpec {
                        excludes: claude_excludes(&from),
                        from,
                        to,
                        tree,
                        purge_files: &[],
                        backup: true,
                        optional: true,
                    });
                }
            }
        }
        RestorePlan {
            app: self,
            stamp: stamp.to_string(),
            entries,
        }
    }
}

/// `(path inside the snapshot, local path, is a folder)`. `~/.claude.json`
/// (account and MCP servers) sits beside the `~/.claude` folder.
fn claude_items(paths: &LocalPaths) -> Vec<(PathBuf, PathBuf, bool)> {
    let base = paths.home.join(".claude");
    let mut items = vec![(
        PathBuf::from(".claude.json"),
        paths.home.join(".claude.json"),
        false,
    )];
    for (names, tree) in [(&CLAUDE_FILES[..], false), (&CLAUDE_DIRS[..], true)] {
        for name in names {
            items.push((Path::new(".claude").join(name), base.join(name), tree));
        }
    }
    items
}

fn claude_excludes(rel: &Path) -> ExcludeRules {
    if rel.ends_with("plugins") {
        CLAUDE_PLUGIN_EXCLUDES
    } else {
        ExcludeRules::default()
    }
}

/// The PowerShell `Get-PearDesktopDataRoots` / `Get-PearDesktopTargets` scope
/// matrix: `(staged path, local path)` for every existing-or-not location.
pub fn pear_roots(paths: &LocalPaths) -> Vec<(PathBuf, PathBuf)> {
    pear_scopes(paths)
        .into_iter()
        .map(|(scope, app, target)| (PathBuf::from(scope).join(app), target))
        .collect()
}

pub fn pear_targets(paths: &LocalPaths) -> Vec<(&'static str, &'static str, PathBuf)> {
    let mut targets = Vec::new();
    for (scope, base) in [("roaming", &paths.appdata), ("local", &paths.local_appdata)] {
        for app in PEAR_APPS {
            targets.push((scope, app, base.join(app)));
        }
    }
    targets
}

fn pear_scopes(paths: &LocalPaths) -> Vec<(&'static str, &'static str, PathBuf)> {
    let mut roots = Vec::new();
    for (scope, base) in PEAR_SCOPES
        .iter()
        .zip([&paths.appdata, &paths.local_appdata])
    {
        for app in PEAR_APPS {
            roots.push((*scope, app, base.join(app)));
        }
    }
    roots
}

/// `<dest>.bak.<stamp>` for an existing destination, as the restore script does.
pub fn backup_path(dest: &Path, stamp: &str) -> PathBuf {
    PathBuf::from(format!("{}.bak.{stamp}", dest.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn paths() -> LocalPaths {
        LocalPaths {
            home: PathBuf::from("/home/u"),
            appdata: PathBuf::from("/home/u/AppData/Roaming"),
            local_appdata: PathBuf::from("/home/u/AppData/Local"),
            repo_root: PathBuf::from("/home/u/repos/skoopub"),
        }
    }

    #[test]
    fn firefox_ini_profiles_respect_relative_flag_and_dedup() {
        let ini = "[Profile0]\nName=default\nIsRelative=1\nPath=Profiles/abc.default\n\
                   [Profile1]\nName=abs\nIsRelative=0\nPath=X:\\profiles\\abs\n\
                   [Install123]\nDefault=Profiles/abc.default\n";
        let got = firefox_profile_dirs(ini, Path::new("/base"));
        assert_eq!(
            got,
            vec![
                PathBuf::from("/base/Profiles/abc.default"),
                PathBuf::from("X:\\profiles\\abs")
            ]
        );
    }

    #[test]
    fn opencode_debug_paths_override_only_named_keys() {
        let defaults = paths().opencode();
        let got = opencode_paths_from_debug(
            "config /mnt/oc/config\ndata   /mnt/oc/data\nunknown /nope\n",
            &defaults,
        );
        assert_eq!(got.config, PathBuf::from("/mnt/oc/config"));
        assert_eq!(got.data, PathBuf::from("/mnt/oc/data"));
        assert_eq!(got.state, defaults.state);
    }

    #[test]
    fn exclude_rules_apply_the_documented_lists() {
        assert!(FIREFOX_BACKUP_EXCLUDES.excludes_file("parent.lock"));
        assert!(!FIREFOX_BACKUP_EXCLUDES.excludes_file("places.sqlite"));
        assert!(PEAR_EXCLUDES.excludes_dir("Code Cache"));
        assert!(PEAR_EXCLUDES.excludes_dir("dawnwebgpuCache"));
        assert!(PEAR_EXCLUDES.excludes_file("lockfile"));
        assert!(!PEAR_EXCLUDES.excludes_file("Local State"));
        assert!(OPENCODE_CONFIG_EXCLUDES.excludes_file("service.json"));
        assert!(OPENCODE_CONFIG_EXCLUDES.excludes_file("auth.json"));
        assert!(OPENCODE_STATE_EXCLUDES.excludes_dir("locks"));
        assert!(OPENCODE_STATE_EXCLUDES.excludes_dir("pty"));
        assert!(matches_any(&ATUIN_PURGE_FILES, "history.db-wal"));
        assert!(matches_any(&ATUIN_PURGE_FILES, "meta.db-shm"));
        assert!(!matches_any(&ATUIN_PURGE_FILES, "history.db"));
    }

    #[test]
    fn ssh_selection_includes_keys_and_never_known_hosts() {
        for name in ["id_ed25519", "id_rsa.pub", "config", "key1", "KEY_2.PUB"] {
            assert!(ssh_key_name(name), "{name}");
        }
        for name in ["known_hosts", "known_hosts.old", "README", "config.bak"] {
            assert!(!ssh_key_name(name), "{name}");
        }
    }

    #[test]
    fn snapshot_layouts_match_the_scripts() {
        assert_eq!(
            App::Repos.snapshot_rel_path("S"),
            PathBuf::from("skoop-backups/repos/S/repos")
        );
        assert_eq!(
            App::Ssh.snapshot_rel_path("S"),
            PathBuf::from("skoop-backups/ssh/S/ssh")
        );
    }

    #[test]
    fn firefox_plan_stages_ini_files_and_each_profile() {
        let plan = App::Firefox.snapshot_plan(
            &paths(),
            "S",
            &[PathBuf::from(
                "/home/u/AppData/Roaming/Mozilla/Firefox/Profiles/abc",
            )],
        );
        let tos: Vec<_> = plan
            .sources
            .iter()
            .map(|s| s.to.to_string_lossy())
            .collect();
        assert_eq!(tos, ["profiles.ini", "installs.ini", "abc"]);
        assert_eq!(plan.required, vec![PathBuf::from("profiles.ini")]);
        assert_eq!(plan.min_files, 2);
        let profile = &plan.sources[2];
        assert!(profile.excludes.excludes_file("parent.lock"));
    }

    #[test]
    fn vicinae_plan_keeps_only_config_data_state_and_the_credential_key() {
        let plan = App::Vicinae.snapshot_plan(&paths(), "S", &[]);
        let tos: Vec<_> = plan
            .sources
            .iter()
            .map(|s| s.to.to_string_lossy())
            .collect();
        assert_eq!(
            tos,
            ["config", "data", "state", "keychain/vicinae-master-key"]
        );
        assert!(!tos.iter().any(|s| s == "cache"));
        assert!(plan.sources[3]
            .from
            .to_string_lossy()
            .contains("vicinae-master-key"));
    }

    #[test]
    fn atuin_plan_keeps_sidecars_but_restore_purges_them() {
        let backup = App::Atuin.snapshot_plan(&paths(), "S", &[]);
        let data = backup
            .sources
            .iter()
            .find(|s| s.to == PathBuf::from("data"))
            .unwrap();
        assert!(!data.excludes.excludes_file("history.db-wal"));
        let restore = App::Atuin.restore_plan(&paths(), "S");
        let data = restore.entries.last().unwrap();
        assert_eq!(data.purge_files, &ATUIN_PURGE_FILES);
        assert!(data.backup);
    }

    #[test]
    fn pear_plan_covers_both_scopes_and_both_product_names() {
        let plan = App::Pear.snapshot_plan(&paths(), "S", &[]);
        let tos: Vec<_> = plan.sources.iter().map(|s| s.to.clone()).collect();
        assert_eq!(
            tos,
            [
                PathBuf::from("roaming/YouTube Music"),
                PathBuf::from("roaming/Pear Desktop"),
                PathBuf::from("local/YouTube Music"),
                PathBuf::from("local/Pear Desktop")
            ]
        );
    }

    #[test]
    fn opencode_plan_excludes_service_json_and_locks_but_keeps_auth_export() {
        let plan = App::OpenCode.snapshot_plan(&paths(), "S", &[]);
        let config = &plan.sources[0];
        assert!(config.excludes.excludes_file("service.json"));
        assert!(config.excludes.excludes_file("auth.json"));
        let state = &plan.sources[1];
        assert!(state.excludes.excludes_dir("locks"));
        assert!(state.excludes.excludes_dir("pty"));
        let data = &plan.sources[2];
        assert_eq!(data.to, PathBuf::from("data"));
        assert!(data.from.ends_with(".local/share/opencode"));
        assert!(data.excludes.excludes_dir("log"));
        assert_eq!(plan.sources[3].to, PathBuf::from("auth/export.json"));
    }

    #[test]
    fn claude_snapshot_covers_session_transcripts_and_edit_history() {
        let plan = App::Claude.snapshot_plan(&paths(), "S", &[]);
        let tos: Vec<PathBuf> = plan.sources.iter().map(|source| source.to.clone()).collect();
        for expected in [
            ".claude/sessions",
            ".claude/session-env",
            ".claude/file-history",
            ".claude/projects",
            ".claude/history.jsonl",
        ] {
            let expected = PathBuf::from(expected);
            assert!(tos.contains(&expected), "{expected:?} in {tos:?}");
        }
    }

    #[test]
    fn ssh_and_repos_plans_use_the_documented_leaf_paths() {
        let ssh = App::Ssh.snapshot_plan(&paths(), "S", &[]);
        assert_eq!(ssh.sources[0].from, PathBuf::from("/home/u/.ssh"));
        assert_eq!(ssh.sources[0].to, PathBuf::from("."));
        assert!(ssh.sources[0].excludes.excludes_file("known_hosts"));
        assert_eq!(
            App::Ssh.restore_plan(&paths(), "S").entries[0].from,
            PathBuf::from(".")
        );
        let repos = App::Repos.snapshot_plan(&paths(), "S", &[]);
        assert_eq!(repos.sources[0].to, PathBuf::from("repos.json"));
        let restore = App::Repos.restore_plan(&paths(), "S");
        assert_eq!(
            restore.entries[0].to,
            PathBuf::from("/home/u/AppData/Local/skoop/repos.json")
        );
    }

    #[test]
    fn restore_plans_back_up_existing_destinations_except_credentials() {
        for app in App::ALL {
            let plan = app.restore_plan(&paths(), "S");
            assert!(!plan.entries.is_empty(), "{}", app.dir_name());
            for entry in &plan.entries {
                assert!(entry.from.is_relative(), "{}", app.dir_name());
                if entry.to.to_string_lossy().starts_with("credential:") {
                    assert!(!entry.backup);
                }
            }
        }
        let ff = App::Firefox.restore_plan(&paths(), "S");
        assert!(ff
            .entries
            .iter()
            .any(|e| e.to == paths().firefox_base().join("profiles.ini") && e.backup));
        assert!(ff
            .entries
            .iter()
            .any(|e| e.from == PathBuf::from(".") && e.tree));
        let oc = App::OpenCode.restore_plan(&paths(), "S");
        assert!(oc
            .entries
            .iter()
            .any(|e| e.to.to_string_lossy() == "credential:opencode auth import"));
    }

    #[test]
    fn backup_path_uses_the_compact_script_suffix() {
        assert_eq!(
            backup_path(Path::new("/x/profiles.ini"), "20261129-120000"),
            PathBuf::from("/x/profiles.ini.bak.20261129-120000")
        );
        // keep this helper honest about not consulting the clock
        assert_eq!(backup_path(Path::new("/x"), "S"), PathBuf::from("/x.bak.S"));
    }

    #[test]
    fn none_of_the_plan_functions_writes_files() {
        let scratch = std::env::temp_dir().join(format!("skoopub-plan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&scratch);
        let mut p = paths();
        p.home = scratch.clone();
        p.appdata = scratch.join("appdata");
        for app in App::ALL {
            let _ = app.snapshot_plan(&p, "S", &[]);
            let _ = app.restore_plan(&p, "S");
        }
        assert!(!scratch.exists());
        let _ = fs::remove_dir_all(&scratch);
    }
}
