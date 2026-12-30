//! Folders and patterns the index skips.
//!
//! Built-in rules leave out operating system folders, caches and other
//! places people do not search, on each platform. Users can turn them off
//! and add their own folders and regular expressions. A rule that matches a
//! folder skips everything inside it. Rules apply below the configured
//! search sources, never to a source itself.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use regex::{Regex, RegexBuilder, RegexSet, RegexSetBuilder};
use serde::{Deserialize, Serialize};

const MAX_PATTERN_BYTES: usize = 1 << 20;

/// What the user chose in Settings.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct IgnoreSettings {
    /// Apply the built-in rules for this operating system.
    pub use_defaults: bool,
    /// Folders to skip, with everything inside them.
    #[serde(with = "crate::native_paths")]
    pub paths: Vec<PathBuf>,
    /// Regular expressions matched against full paths, ignoring case.
    pub patterns: Vec<String>,
}

impl Default for IgnoreSettings {
    fn default() -> Self {
        Self {
            use_defaults: true,
            paths: Vec::new(),
            patterns: Vec::new(),
        }
    }
}

/// A built-in rule with the reason it exists, for display in Settings.
#[derive(Clone, Debug)]
pub struct DefaultRule {
    pub rule: Rule,
    pub reason: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Rule {
    Folder(PathBuf),
    Pattern(String),
}

impl Rule {
    pub fn label(&self) -> String {
        match self {
            Self::Folder(path) => path.display().to_string(),
            Self::Pattern(pattern) => pattern.clone(),
        }
    }
}

/// Check a pattern before saving it.
pub fn validate_pattern(pattern: &str) -> Result<(), String> {
    if pattern.trim().is_empty() {
        return Err("Enter a regular expression.".into());
    }
    compile_one(pattern).map(|_| ())
}

fn compile_one(pattern: &str) -> Result<Regex, String> {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .size_limit(MAX_PATTERN_BYTES)
        .build()
        .map_err(|error| match error {
            regex::Error::CompiledTooBig(_) => "This pattern is too complex.".to_owned(),
            other => format!("Invalid regular expression: {other}"),
        })
}

/// Compiled rules, cheap to test against every scanned path.
#[derive(Clone, Debug, Default)]
pub struct IgnoreRules {
    folders: Vec<PathBuf>,
    patterns: Vec<String>,
    set: Option<RegexSet>,
}

impl IgnoreRules {
    pub fn new(settings: &IgnoreSettings) -> Result<Self, String> {
        let mut folders = Vec::new();
        let mut patterns = Vec::new();
        if settings.use_defaults {
            for rule in default_rules() {
                match rule.rule {
                    Rule::Folder(path) => folders.push(path),
                    Rule::Pattern(pattern) => patterns.push(pattern),
                }
            }
        }
        folders.extend(settings.paths.iter().cloned());
        for pattern in &settings.patterns {
            compile_one(pattern).map_err(|error| format!("{pattern}: {error}"))?;
            patterns.push(pattern.clone());
        }
        Self::build(
            folders.iter().map(|path| comparable(path)).collect(),
            patterns,
        )
    }

    fn build(folders: Vec<PathBuf>, patterns: Vec<String>) -> Result<Self, String> {
        let set = if patterns.is_empty() {
            None
        } else {
            Some(
                RegexSetBuilder::new(&patterns)
                    .case_insensitive(true)
                    .size_limit(MAX_PATTERN_BYTES * 4)
                    .build()
                    .map_err(|error| format!("Invalid ignore patterns: {error}"))?,
            )
        };
        Ok(Self {
            folders,
            patterns,
            set,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.set.is_none()
    }

    /// The rules for scanning one search source. A rule never hides a source
    /// the user added: rules that match the source or a folder above it are
    /// left out, so a source inside an ignored folder is still indexed.
    pub fn for_root(&self, root: &Path) -> Self {
        if self.is_empty() {
            return Self::default();
        }
        let root_key = comparable(root);
        let folders = self
            .folders
            .iter()
            .filter(|folder| !root_key.starts_with(folder))
            .cloned()
            .collect();
        let mut covering = Vec::new();
        if let Some(set) = &self.set {
            for ancestor in root.ancestors() {
                for spelling in pattern_paths(&ancestor.to_string_lossy()) {
                    covering.extend(set.matches(&spelling));
                }
            }
        }
        let patterns = self
            .patterns
            .iter()
            .enumerate()
            .filter(|(index, _)| !covering.contains(index))
            .map(|(_, pattern)| pattern.clone())
            .collect();
        // The patterns already compiled together, so a subset compiles too.
        Self::build(folders, patterns).unwrap_or_default()
    }

    /// Whether the index skips `path`. A folder that matches is skipped
    /// together with its contents, so callers test folders before
    /// descending into them.
    pub fn ignores(&self, path: &Path) -> bool {
        if self.is_empty() {
            return false;
        }
        if !self.folders.is_empty() {
            let candidate = comparable(path);
            if self
                .folders
                .iter()
                .any(|folder| candidate.starts_with(folder))
            {
                return true;
            }
        }
        self.set.as_ref().is_some_and(|patterns| {
            pattern_paths(&path.to_string_lossy()).any(|text| patterns.is_match(&text))
        })
    }

    /// Whether a scan of `root` never reaches `path`, because it or a folder
    /// between them is skipped. A pattern can match only the folder.
    pub fn ignores_below(&self, root: &Path, path: &Path) -> bool {
        !self.is_empty()
            && path
                .ancestors()
                .take_while(|&ancestor| ancestor != root)
                .any(|ancestor| self.ignores(ancestor))
    }
}

/// Keep explicitly verbatim regexes working and also try the ordinary spelling
/// people use for drive-anchored rules. Never change the path used for I/O.
fn pattern_paths(text: &str) -> impl Iterator<Item = Cow<'_, str>> {
    let original = std::iter::once(Cow::Borrowed(text));
    #[cfg(windows)]
    {
        original.chain(crate::native_paths::ordinary_windows_path(text))
    }
    #[cfg(not(windows))]
    original
}

/// Paths compare without case on Windows and macOS, like their file systems.
fn comparable(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        crate::native_paths::windows_path_key(path)
    }
    #[cfg(target_os = "macos")]
    {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    path.to_path_buf()
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn folder(path: PathBuf, reason: &'static str) -> DefaultRule {
    DefaultRule {
        rule: Rule::Folder(path),
        reason,
    }
}

fn pattern(pattern: &str, reason: &'static str) -> DefaultRule {
    DefaultRule {
        rule: Rule::Pattern(pattern.to_owned()),
        reason,
    }
}

/// Built-in rules for this operating system.
#[cfg(windows)]
pub fn default_rules() -> Vec<DefaultRule> {
    let mut rules = Vec::new();
    let system = env_path("SystemRoot").unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    // Most of the Windows folder is components, caches and logs. Fonts,
    // Media and Web stay searchable.
    for name in [
        "WinSxS",
        "System32",
        "SysWOW64",
        "SystemApps",
        "SystemResources",
        "servicing",
        "Installer",
        "assembly",
        "Microsoft.NET",
        "SoftwareDistribution",
        "Prefetch",
        "Temp",
        "Logs",
        "Panther",
        "LiveKernelReports",
        "InfusedApps",
        "WaaS",
        "CbsTemp",
        "DriverStore",
    ] {
        rules.push(folder(system.join(name), "Windows system files"));
    }
    if let Some(program_data) = env_path("ProgramData") {
        rules.push(folder(
            program_data.join(r"Microsoft\Windows\WER"),
            "Windows error reports",
        ));
        rules.push(folder(
            program_data.join("Package Cache"),
            "Installer caches",
        ));
    }
    if let Some(local) = env_path("LOCALAPPDATA") {
        rules.push(folder(local.join("Temp"), "Temporary files"));
        rules.push(folder(local.join("CrashDumps"), "Crash dumps"));
        rules.push(folder(
            local.join(r"Microsoft\Windows\INetCache"),
            "Browser caches",
        ));
        rules.push(folder(
            local.join(r"Microsoft\Windows\Explorer"),
            "Thumbnail caches",
        ));
        rules.push(folder(local.join("D3DSCache"), "Graphics caches"));
    }
    rules.push(pattern(
        r"^[a-z]:\\(\$Recycle\.Bin|System Volume Information|\$WinREAgent|\$SysReset|Config\.Msi|Recovery)(\\|$)",
        "Recycle bins and system restore data on every drive",
    ));
    rules.push(pattern(
        r"^[a-z]:\\(pagefile|hiberfil|swapfile)\.sys$",
        "Memory files at the root of a drive",
    ));
    rules.push(pattern(
        r"\\AppData\\Local\\.*\\(Cache|Code Cache|GPUCache|ShaderCache|Service Worker\\CacheStorage)(\\|$)",
        "Browser and app caches",
    ));
    rules
}

/// Built-in rules for this operating system.
#[cfg(target_os = "macos")]
pub fn default_rules() -> Vec<DefaultRule> {
    let mut rules = vec![
        folder("/System".into(), "macOS system files"),
        folder("/private/var/vm".into(), "Memory files"),
        folder("/private/var/folders".into(), "Temporary files and caches"),
        folder("/private/tmp".into(), "Temporary files"),
        folder("/Library/Caches".into(), "Caches"),
        pattern(
            r"^/(\.Spotlight-V100|\.fseventsd|\.DocumentRevisions-V100|\.Trashes|\.vol)(/|$)",
            "System metadata at the root of a volume",
        ),
        pattern(
            r"^/Volumes/[^/]+/(\.Spotlight-V100|\.fseventsd|\.DocumentRevisions-V100|\.Trashes)(/|$)",
            "System metadata on other volumes",
        ),
    ];
    if let Some(home) = env_path("HOME") {
        rules.push(folder(home.join("Library/Caches"), "Caches"));
        rules.push(folder(home.join("Library/Logs"), "Logs"));
    }
    rules
}

/// Built-in rules for this operating system.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn default_rules() -> Vec<DefaultRule> {
    let mut rules = vec![
        folder("/proc".into(), "Kernel and process information"),
        folder("/sys".into(), "Kernel and device information"),
        folder("/dev".into(), "Devices"),
        folder("/run".into(), "Runtime state"),
        folder("/tmp".into(), "Temporary files"),
        folder("/var/tmp".into(), "Temporary files"),
        folder("/var/cache".into(), "Caches"),
        folder("/var/lib/docker".into(), "Container storage"),
        folder("/var/lib/containers".into(), "Container storage"),
        pattern(r"/lost\+found$", "File system recovery folders"),
    ];
    let cache =
        env_path("XDG_CACHE_HOME").or_else(|| env_path("HOME").map(|home| home.join(".cache")));
    if let Some(cache) = cache {
        rules.push(folder(cache, "Caches"));
    }
    if let Some(home) = env_path("HOME") {
        rules.push(folder(home.join(".local/share/Trash"), "Trash"));
    }
    rules
}

/// Examples shown in Settings next to the pattern field.
pub const PATTERN_EXAMPLES: [(&str, &str); 4] = if cfg!(windows) {
    [
        (r"\\node_modules$", "every node_modules folder"),
        (r"\\\.git$", "Git metadata folders"),
        (r"\.(tmp|bak)$", "files ending in .tmp or .bak"),
        (r"^d:\\scratch\\", "everything under D:\\scratch"),
    ]
} else {
    [
        (r"/node_modules$", "every node_modules folder"),
        (r"/\.git$", "Git metadata folders"),
        (r"\.(tmp|bak)$", "files ending in .tmp or .bak"),
        (r"^/mnt/scratch/", "everything under /mnt/scratch"),
    ]
};

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(paths: &[&str], patterns: &[&str], use_defaults: bool) -> IgnoreRules {
        IgnoreRules::new(&IgnoreSettings {
            use_defaults,
            paths: paths.iter().map(PathBuf::from).collect(),
            patterns: patterns.iter().map(|text| text.to_string()).collect(),
        })
        .unwrap()
    }

    #[test]
    fn folders_skip_their_contents_but_not_their_siblings() {
        let base = std::env::temp_dir();
        let skipped = base.join("skip-me");
        let rules = rules(&[skipped.to_str().unwrap()], &[], false);
        assert!(rules.ignores(&skipped));
        assert!(rules.ignores(&skipped.join("inner").join("file.txt")));
        assert!(!rules.ignores(&base.join("skip-me-too")));
        assert!(!rules.ignores(&base));
    }

    #[cfg(windows)]
    #[test]
    fn windows_ignore_rules_accept_both_spellings_of_drives_and_shares() {
        let defaults = rules(&[], &[], true);
        assert!(defaults.ignores(Path::new(r"\\?\D:\$Recycle.Bin\discarded")));
        let rules = rules(
            &[r"C:\cache", r"\\?\UNC\server\share\cache"],
            &[r"^d:\\scratch\\", r"^\\\\\?\\D:\\explicit\\"],
            false,
        );
        assert!(rules.ignores(Path::new(r"\\?\C:\CACHE\file")));
        assert!(rules.ignores(Path::new(r"\\server\share\Cache\file")));
        assert!(rules.ignores(Path::new(r"\\?\D:\scratch\file")));
        assert!(rules.ignores(Path::new(r"\\?\D:\explicit\file")));
        let chosen = Path::new(r"\\?\D:\scratch\chosen");
        assert!(!rules.for_root(chosen).ignores(&chosen.join("file")));
    }

    #[test]
    fn patterns_match_full_paths_without_case() {
        let rules = rules(&[], &[r"node_modules$", r"\.TMP$"], false);
        let base = std::env::temp_dir();
        assert!(rules.ignores(&base.join("project").join("node_modules")));
        assert!(rules.ignores(&base.join("draft.tmp")));
        assert!(!rules.ignores(&base.join("node_modules_notes.txt")));
    }

    #[test]
    fn a_source_inside_an_ignored_folder_is_still_indexed() {
        let base = std::env::temp_dir();
        let ignored = base.join("cache");
        let source = ignored.join("chosen source");
        let rules = rules(
            &[ignored.to_str().unwrap()],
            &[r"\\chosen source", r"\.tmp$"],
            false,
        );
        assert!(rules.ignores(&source.join("file.txt")));
        let scoped = rules.for_root(&source);
        assert!(!scoped.ignores(&source.join("file.txt")));
        assert!(scoped.ignores(&source.join("draft.tmp")));
        assert!(rules.for_root(&base).ignores(&ignored));
    }

    #[test]
    fn invalid_patterns_are_reported() {
        assert!(validate_pattern("(").is_err());
        assert!(validate_pattern("  ").is_err());
        assert!(validate_pattern(r"\.log$").is_ok());
        let error = IgnoreRules::new(&IgnoreSettings {
            use_defaults: false,
            paths: Vec::new(),
            patterns: vec!["[".into()],
        })
        .unwrap_err();
        assert!(error.starts_with("["));
    }

    #[test]
    fn built_in_rules_compile_and_examples_are_valid() {
        let defaults = rules(&[], &[], true);
        assert!(!defaults.is_empty());
        for (example, _) in PATTERN_EXAMPLES {
            validate_pattern(example).unwrap();
        }
        #[cfg(windows)]
        {
            let system = env_path("SystemRoot").unwrap();
            assert!(defaults.ignores(&system.join("WinSxS").join("x.dll")));
            assert!(!defaults.ignores(&system.join("Fonts").join("arial.ttf")));
            assert!(defaults.ignores(Path::new(r"D:\$Recycle.Bin\S-1-5\file.txt")));
            assert!(defaults.ignores(Path::new(r"C:\pagefile.sys")));
            assert!(!defaults.ignores(Path::new(r"C:\Users\me\pagefile.sys")));
            assert!(defaults.ignores(Path::new(
                r"C:\Users\me\AppData\Local\Google\Chrome\User Data\Default\Cache\data_1"
            )));
            assert!(!defaults.ignores(Path::new(r"C:\Users\me\Documents\Cache\notes.txt")));
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            assert!(defaults.ignores(Path::new("/proc/1/status")));
            assert!(!defaults.ignores(Path::new("/home/me/proc/notes")));
        }
    }

    #[test]
    fn settings_default_to_the_built_in_rules() {
        let settings: IgnoreSettings = serde_json::from_str("{}").unwrap();
        assert!(settings.use_defaults);
        assert!(settings.paths.is_empty());
    }
}
