use std::{
    cmp::Reverse,
    fs, io,
    path::{Component, Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use glob::{MatchOptions, Pattern};

use crate::{
    find_packages, find_user_packages, log_once, mount_order, name_download, Source, MODS, STORE,
};

const MATCH_OPTIONS: MatchOptions = MatchOptions {
    case_sensitive: false,
    require_literal_separator: true,
    require_literal_leading_dot: false,
};

const USER_PRESETS: &str = "userPresets.package";

/// The packs by product level. The base game is level 1, the first pack 2.
const PACK_ORDER: &[&str] = &[
    "EP1", "SP1", "EP2", "SP2", "EP3", "SP3", "EP4", "SP4", "EP5", "SP5", "EP6", "SP6", "SP7",
    "EP7", "EP8", "SP8", "EP9", "EP10", "SP9", "EP11",
];

/// Tunings of the scripts. The game mounts this package by name, not by a rule.
const GAMEPLAY_DATA: (&str, i32) = ("Game/Bin/Gameplay/GameplayData.package", -1000);

/// The game mounts the whole store as one database below its own packages.
const STORE_PRIORITY: i32 = -1200;

/// The patches of every product level, one `pNN.cfg` with its packages each.
const DELTA_PACKAGES: &str = "GameData/Shared/DeltaPackages";

/// An explicitly located base game and its discovered content sources.
#[derive(Debug)]
pub struct GameInstall {
    sources: Vec<Source>,
}

impl GameInstall {
    /// Discovers base and add-on content under the provided installation root.
    pub fn discover(root: &Path) -> Result<Self> {
        let root = root
            .canonicalize()
            .with_context(|| format!("cannot resolve {}", root.display()))?;
        ensure!(
            root.join("GameData").is_dir(),
            "no GameData directory in {}",
            root.display()
        );
        let mut install = Self {
            sources: Vec::new(),
        };
        install.add_layer(&root, "Base game", -10_000)?;
        let mut levels = vec![(1, "Base game")];
        let mut latest = root.clone();
        for (order, label) in PACK_ORDER.iter().enumerate() {
            let path = root.join(label);
            if path.join("GameData").is_dir() {
                install.add_layer(&path, label, -9_000 + order as i32 * 8)?;
                levels.push((order + 2, label));
                latest = path;
            }
        }
        for (level, label) in levels {
            install.add_delta_packages([&latest, &root], level, label)?;
        }
        Ok(install)
    }

    /// Discovers installed content and mounts an explicit user-data directory.
    /// The caller's path takes precedence over `OPENHOOD_USER_DIR`.
    pub fn discover_with_user_content(root: &Path, user_dir: Option<&Path>) -> Result<Self> {
        let install = Self::discover(root)?;
        let configured = std::env::var_os("OPENHOOD_USER_DIR")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        if let Some(user_dir) = user_dir.or(configured.as_deref()) {
            install.with_user_content(user_dir)
        } else {
            Ok(install)
        }
    }

    /// Adds a user-data directory explicitly supplied by the caller.
    ///
    /// Its Mods directory may define Priority and PackedFile rules in Resource.cfg.
    /// Like the game, a mount leaves out those of its packages that cannot be opened.
    pub fn with_user_content(mut self, root: &Path) -> Result<Self> {
        let installed = self.sources.len();
        let root = root
            .canonicalize()
            .with_context(|| format!("cannot resolve {}", root.display()))?;
        if let Some(path) = user_presets(&root)? {
            self.add_file(path, USER_PRESETS, 0);
        }
        let mods = root.join("Mods");
        if mods.is_dir() {
            let config = mods.join("Resource.cfg");
            // The game mounts nothing of a file it cannot read to its end, and
            // goes on without a look at the result.
            let rules = read_rules(&mods, &config).unwrap_or_else(|error| {
                log_once(format!(
                    "VFS_CONFIG_SKIPPED path={:?} error={error:#}",
                    config.display().to_string()
                ));
                Some(Vec::new())
            });
            if let Some(rules) = rules {
                self.add_matching(&mods, find_user_packages(&mods), &rules, MODS);
            } else {
                for (folder, priority) in [("DCCache", 500), ("Packages", 500), ("Overrides", 1000)]
                {
                    let path = mods.join(folder);
                    if path.is_dir() {
                        for file in find_user_packages(&path) {
                            self.add_file(file, MODS, priority);
                        }
                    }
                }
            }
        }
        // The game does not mount these as packages of one list, so that its
        // rule for equal priorities says nothing about them. Of two files the
        // last one wins, and a mod wins over all of its priority.
        for (name, priority) in [
            ("Collections", 500),
            ("Library", 500),
            ("InstalledWorlds", 500),
            (STORE, STORE_PRIORITY),
        ] {
            let path = root.join(name);
            if path.is_dir() {
                for file in find_user_packages(&path).into_iter().rev() {
                    self.add_file(file, name, priority);
                }
            }
        }
        for source in &mut self.sources[installed..] {
            source.optional = true;
        }
        Ok(self)
    }

    /// Returns the ordered package sources for the installation.
    pub fn sources(&self) -> &[Source] {
        &self.sources
    }

    fn add_layer(&mut self, root: &Path, label: &str, fallback: i32) -> Result<()> {
        let mut rules = Vec::new();
        for name in ["GameData/Shared", "GameData/Win32", "Game/Bin"] {
            if let Some(config) = read_rules(root, &root.join(name).join("Resource.cfg"))? {
                rules.extend(config);
            }
        }
        let mut files = Vec::new();
        for name in ["GameData", "Game/Bin", "Thumbnails", "Caches"] {
            let path = root.join(name);
            if path.is_dir() {
                files.extend(find_packages(&path)?);
            }
        }
        let deltas = root.join(DELTA_PACKAGES);
        files.retain(|path| !path.starts_with(&deltas));
        let mut unmatched = self.add_matching(root, files, &rules, label);
        unmatched.sort_by_cached_key(|path| mount_order(path));
        let gameplay_data = root.join(GAMEPLAY_DATA.0);
        for path in unmatched {
            let priority = if path == gameplay_data {
                GAMEPLAY_DATA.1
            } else {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase();
                if name.starts_with("autobuild") {
                    fallback + 3
                } else if name.starts_with("deltabuild") || name.starts_with("deltapackage") {
                    fallback + 2
                } else if name.starts_with("fullbuild") {
                    fallback + 1
                } else {
                    fallback
                }
            };
            self.add_file(path, label, priority);
        }
        Ok(())
    }

    /// Mounts the patches of one installed level. The game looks for the
    /// level's file under the latest installed pack, then under the base game,
    /// and mounts nothing else from these directories.
    fn add_delta_packages(&mut self, roots: [&Path; 2], level: usize, label: &str) -> Result<()> {
        for root in roots {
            let directory = root.join(DELTA_PACKAGES);
            let config = directory.join(format!("p{level:02}.cfg"));
            if !config.is_file() {
                continue;
            }
            let rules = read_delta_rules(&config)?;
            self.add_matching(&directory, find_packages(&directory)?, &rules, label);
            break;
        }
        Ok(())
    }

    /// Mounts the files that the rules name, in the order in which the rules
    /// meet them, and returns the others.
    fn add_matching(
        &mut self,
        scope: &Path,
        files: Vec<PathBuf>,
        rules: &[Rule],
        label: &str,
    ) -> Vec<PathBuf> {
        let mut matched = Vec::new();
        let mut unmatched = Vec::new();
        for path in files {
            match matching_rule(scope, &path, rules) {
                Some((priority, Reverse(rule))) => matched.push((rule, path, priority)),
                None => unmatched.push(path),
            }
        }
        matched.sort_by_cached_key(|(rule, path, _)| (*rule, mount_order(path)));
        for (_, path, priority) in matched {
            self.add_file(path, label, priority);
        }
        unmatched
    }

    fn add_file(&mut self, path: PathBuf, label: &str, priority: i32) {
        self.sources.push(Source {
            path,
            priority,
            label: label.to_owned(),
            optional: false,
        });
    }
}

/// Finds the one world among `sources` whose path matches. A town can lie both
/// in the installation and in the player's folder: the installation's is taken,
/// as in the list of towns of the main menu.
pub fn find_world<'a>(
    sources: impl Iterator<Item = &'a Source> + Clone,
    matches: impl Fn(&Path) -> bool,
) -> Result<Option<&'a Path>> {
    for of_player in [false, true] {
        let mut found = sources
            .clone()
            .filter(|source| source.optional == of_player)
            .map(Source::path)
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("world"))
                    && matches(path)
            });
        if let Some(world) = found.next() {
            ensure!(found.next().is_none(), "the world name is ambiguous");
            return Ok(Some(world));
        }
    }
    Ok(None)
}

fn user_presets(root: &Path) -> io::Result<Option<PathBuf>> {
    // A case-sensitive profile may contain several spellings of the same file.
    let mut matches = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.eq_ignore_ascii_case(USER_PRESETS) && entry.file_type()?.is_file() {
            if name == USER_PRESETS {
                return Ok(Some(entry.path()));
            }
            matches.push(entry.path());
        }
    }
    Ok(matches.into_iter().min())
}

struct Rule {
    pattern: Pattern,
    priority: i32,
}

fn read_rules(scope: &Path, path: &Path) -> Result<Option<Vec<Rule>>> {
    name_download(path);
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    let config = String::from_utf8_lossy(&bytes);
    let directory = path
        .parent()
        .and_then(|parent| parent.strip_prefix(scope).ok())
        .unwrap_or(Path::new(""));
    let mut rules = Vec::new();
    let mut priority = 0;
    let mut conditional = 0usize;
    for (line_index, line) in config.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.trim();
        let (directive, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        if directive.eq_ignore_ascii_case("select") {
            conditional += 1;
            continue;
        }
        if directive.eq_ignore_ascii_case("end") {
            conditional = conditional.saturating_sub(1);
        }
        if conditional != 0 {
            continue;
        }
        let args = args.trim();
        if directive.eq_ignore_ascii_case("priority") {
            // The game takes exactly one word here.
            let mut words = args.split_whitespace();
            let number = words.next().filter(|_| words.next().is_none());
            priority = number.and_then(leading_number).with_context(|| {
                format!("invalid priority at {}:{}", path.display(), line_index + 1)
            })?;
        }
        if directive.eq_ignore_ascii_case("packedfile") {
            let pattern = packed_file(args).with_context(|| {
                format!(
                    "invalid PackedFile at {}:{}",
                    path.display(),
                    line_index + 1
                )
            })?;
            if let Some(pattern) = within_scope(directory, pattern) {
                // Only `*` and `?` are special to the game.
                let mut pattern = pattern.replace('[', "[[]");
                if Pattern::new(&pattern).is_err() {
                    while pattern.contains("**") {
                        pattern = pattern.replace("**", "*");
                    }
                }
                let pattern = Pattern::new(&pattern).with_context(|| {
                    format!(
                        "invalid PackedFile at {}:{}",
                        path.display(),
                        line_index + 1
                    )
                })?;
                rules.push(Rule { pattern, priority });
            }
        }
    }
    Ok(Some(rules))
}

/// The number at the start of the text, as `wcstol` with base 0 reads it: a
/// prefix selects the base, the rest is ignored and the value is clamped.
fn leading_number(text: &str) -> Option<i32> {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let hexadecimal = unsigned
        .strip_prefix("0x")
        .or_else(|| unsigned.strip_prefix("0X"))
        .filter(|digits| digits.starts_with(|digit: char| digit.is_ascii_hexdigit()));
    let (digits, radix) = match hexadecimal {
        Some(digits) => (digits, 16),
        None if unsigned.starts_with('0') => (unsigned, 8),
        None => (unsigned, 10),
    };
    let mut digits = digits.chars().map_while(|digit| digit.to_digit(radix));
    let first = i64::from(digits.next()?);
    let value = digits.fold(first, |value, digit| {
        (value * i64::from(radix) + i64::from(digit)).min(1 << 31)
    });
    let value = if text.starts_with('-') { -value } else { value };
    Some(value.clamp(i32::MIN.into(), i32::MAX.into()) as i32)
}

fn packed_file(args: &str) -> Option<&str> {
    if let Some(quoted) = args.strip_prefix('"') {
        quoted.split_once('"').map(|(pattern, _)| pattern)
    } else {
        args.split_whitespace().next()
    }
}

/// Reads a `pNN.cfg`. A line whose effect is not known is named in the log
/// and skipped, with the packages whose priority would depend on it.
fn read_delta_rules(path: &Path) -> Result<Vec<Rule>> {
    let bytes = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    let config = String::from_utf8_lossy(&bytes);
    let mut rules = Vec::new();
    let mut priority = None;
    let mut conditional = 0usize;
    for (index, line) in config.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (directive, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let args = args.trim();
        let known = match directive.to_ascii_lowercase().as_str() {
            "select" => {
                conditional += 1;
                false
            }
            "end" => {
                conditional = conditional.saturating_sub(1);
                false
            }
            _ if conditional != 0 => false,
            // Names for groups and types; they mount nothing.
            "group" | "filetype" => true,
            "priority" => {
                let number = args.split_whitespace().next();
                priority = number.and_then(|number| number.parse().ok());
                priority.is_some()
            }
            "packedfile" => {
                let pattern = packed_file(args)
                    .and_then(|pattern| within_scope(Path::new(""), pattern))
                    .and_then(|pattern| Pattern::new(&pattern).ok());
                let rule = pattern.zip(priority);
                let known = rule.is_some();
                rules.extend(rule.map(|(pattern, priority)| Rule { pattern, priority }));
                known
            }
            _ => false,
        };
        if !known {
            eprintln!(
                "VFS_CONFIG_SKIPPED path={:?} line={} text={line:?}",
                path.display().to_string(),
                index + 1
            );
        }
    }
    Ok(rules)
}

fn within_scope(directory: &Path, pattern: &str) -> Option<String> {
    let pattern = pattern.replace('\\', "/");
    if pattern.contains(':') {
        return None;
    }
    let mut parts = Vec::new();
    for part in directory
        .components()
        .chain(Path::new(&pattern).components())
    {
        match part {
            Component::Normal(part) => parts.push(part.to_str()?),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

/// The highest priority among the rules that name the file, and the first of
/// the rules that give it.
fn matching_rule(scope: &Path, path: &Path, rules: &[Rule]) -> Option<(i32, Reverse<usize>)> {
    let relative = path.strip_prefix(scope).ok()?;
    let path = relative.to_string_lossy().replace('\\', "/");
    rules
        .iter()
        .enumerate()
        .filter(|(_, rule)| rule.pattern.matches_with(&path, MATCH_OPTIONS))
        .map(|(index, rule)| (rule.priority, Reverse(index)))
        .max()
}
