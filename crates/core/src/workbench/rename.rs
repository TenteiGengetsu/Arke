// Adapted from gelenmedya/rustyfiles v1.3.5, crates/rf-core/src/rename.rs
// Copyright (c) 2026 Özer Güzel (gelenmedya) · MIT, see LICENSE-MIT.
//! Bulk rename: pure name computation + validation (no I/O).
//!
//! [`compute`] maps every input name to its new name (or a [`RenameError`]); duplicates between
//! the new names, collisions with sibling files that are not part of the batch, Windows-invalid
//! characters, reserved device names and empty names are all reported per item.
//! [`plan`] turns the result into a swap-safe sequence of renames.

use std::collections::{HashMap, HashSet};

use regex::RegexBuilder;

#[derive(Debug, Clone, PartialEq, Eq)]
/// One input for a rule.
pub struct RenameItem {
    /// Original leaf.
    pub name: String,
    /// Parent folder name.
    pub parent: String,
    /// Folders keep dots in stems.
    pub is_dir: bool,
    /// Modified time, ms since the Unix epoch (used by `{date}`).
    pub modified_ms: i64,
    /// Created time, ms since the Unix epoch (used by `{created}`; 0 when unknown).
    pub created_ms: i64,
}

impl RenameItem {
    /// Construct an input without creation time.
    pub fn new(name: impl Into<String>, is_dir: bool, modified_ms: i64) -> Self {
        Self {
            name: name.into(),
            parent: String::new(),
            is_dir,
            modified_ms,
            created_ms: 0,
        }
    }

    /// The item with its creation time (for `{created}`).
    #[must_use]
    pub fn with_created(mut self, created_ms: i64) -> Self {
        self.created_ms = created_ms;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Letter case transformation.
pub enum CaseKind {
    /// Convert to lowercase.
    Lower,
    /// Convert to uppercase.
    Upper,
    /// Capitalize words.
    Title,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Transformation applied to a selection.
pub enum Mode {
    /// Replace matches.
    FindReplace {
        /// Search pattern.
        find: String,
        /// Replacement text.
        replace: String,
        /// Ignore case when matching.
        case_insensitive: bool,
        /// Interpret pattern as regex.
        regex: bool,
    },
    /// `{n}` / `{n:03}` counter, `{name}` stem, `{ext}` (no dot), `{date}` modified, `{created}` created, `{today}` (YYYY-MM-DD).
    Pattern {
        /// Template with brace variables.
        pattern: String,
        /// First counter value.
        start: i64,
        /// Increment per item.
        step: i64,
    },
    /// Convert letter case.
    Case(CaseKind),
    /// Add surrounding text.
    PrefixSuffix {
        /// Text before name.
        prefix: String,
        /// Text after name.
        suffix: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Rule and validation context.
pub struct RenameSpec {
    /// Transformation.
    pub mode: Mode,
    /// Apply the mode to the whole name (including the extension) instead of the stem only.
    pub include_ext: bool,
    /// Names of sibling entries that are NOT part of the batch (collision check, case-insensitive).
    pub existing: Vec<String>,
}

impl RenameSpec {
    /// Create a stem-only rule.
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            include_ext: false,
            existing: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Reason a name is invalid.
pub enum RenameError {
    /// Empty name.
    Empty,
    /// Forbidden character.
    InvalidChars,
    /// Ends in dot or space.
    TrailingDotSpace,
    /// Reserved device name.
    Reserved,
    /// Over length limit.
    TooLong,
    /// Duplicate target.
    Duplicate,
    /// Occupied by sibling.
    Exists,
    /// Invalid search expression.
    BadRegex(String),
    /// The generated sequence number is outside the signed 64-bit range.
    CounterOverflow,
}

/// (stem, ext-with-dot). A leading dot alone (".gitignore") is not an extension.
pub fn split_ext(name: &str, is_dir: bool) -> (&str, &str) {
    if is_dir {
        return (name, "");
    }
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

fn format_date(ms: i64) -> String {
    if ms == 0 {
        return String::new();
    }
    let (y, m, d) = crate::time::civil_from_days(ms.div_euclid(86400000));
    format!("{y:04}-{m:02}-{d:02}")
}
/// Expands `{token}` placeholders in `pattern`: `lookup` gives the text for a token, or `None`
/// to keep `{token}` as it is (a typo then shows in the result instead of vanishing). A brace
/// that is never closed is kept too. The bulk rename and the folder organizer both expand
/// their templates with this, each with its own set of tokens.
pub fn expand_template(pattern: &str, mut lookup: impl FnMut(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let tok = &after[..close];
        if let Some(text) = lookup(tok) {
            out.push_str(&text);
        } else {
            out.push('{');
            out.push_str(tok);
            out.push('}');
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// The dates a pattern can take (YYYY-MM-DD): modified, created and today (issue 435).
struct Dates {
    modified: String,
    created: String,
    today: String,
}

/// Expands `{n}`, `{n:03}`, `{name}`, `{ext}`, `{date}`, `{created}`, `{today}`; unknown braces are kept literally.
fn expand_pattern(
    pattern: &str,
    n: i64,
    stem: &str,
    ext: &str,
    dates: &Dates,
    parent: &str,
) -> String {
    expand_template(pattern, |tok| match tok {
        "name" => Some(stem.to_string()),
        "parent" => Some(parent.into()),
        t if t.starts_with("name:") => {
            let (start, len) = t[5..].split_once(':')?;
            Some(
                stem.chars()
                    .skip(start.parse::<usize>().ok()?.saturating_sub(1))
                    .take(len.parse().ok()?)
                    .collect(),
            )
        }
        "ext" => Some(ext.trim_start_matches('.').to_string()),
        "date" => Some(dates.modified.clone()),
        "created" => Some(dates.created.clone()),
        "today" => Some(dates.today.clone()),
        "n" => Some(n.to_string()),
        t if t.starts_with("n:") => t[2..]
            .parse::<usize>()
            .ok()
            .map(|w| format!("{n:0w$}", w = w.min(32))),
        _ => None,
    })
}

// CONIN$/CONOUT$ and COM/LPT with a superscript ¹, ² or ³ are device names too, as archive
// extraction already treats them in rf-archive's windows_safe().
const RESERVED: [&str; 30] = [
    "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM1", "COM2", "COM3", "COM4", "COM5",
    "COM6", "COM7", "COM8", "COM9", "COM¹", "COM²", "COM³", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5",
    "LPT6", "LPT7", "LPT8", "LPT9", "LPT¹", "LPT²", "LPT³",
];

/// Whether Windows keeps this name for a device (CON, NUL, COM1, `COM¹`...), whatever comes after its first dot.
pub fn is_device_name(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_uppercase();
    RESERVED.contains(&base.as_str())
}

/// Validates a single file name against Windows rules.
pub fn validate(name: &str) -> Result<(), RenameError> {
    if name.trim().is_empty() {
        return Err(RenameError::Empty);
    }
    if name.chars().any(|c| {
        matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) < 32
    }) {
        return Err(RenameError::InvalidChars);
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err(RenameError::TrailingDotSpace);
    }
    if is_device_name(name) {
        return Err(RenameError::Reserved);
    }
    // Windows counts a name in UTF-16 units, not characters: 128 emoji are 256 units and cannot be made.
    if name.encode_utf16().count() > 255 {
        return Err(RenameError::TooLong);
    }
    Ok(())
}

/// The Find/Replace pattern, built once for all the items (not per item: with thousands of
/// files selected that was a regex build per file per keystroke).
pub(super) fn find_regex(spec: &RenameSpec) -> Option<Result<regex::Regex, RenameError>> {
    let Mode::FindReplace {
        find,
        case_insensitive,
        regex,
        ..
    } = &spec.mode
    else {
        return None;
    };
    if find.is_empty() {
        return None;
    }
    let pat = if *regex {
        find.clone()
    } else {
        regex::escape(find)
    };
    Some(
        RegexBuilder::new(&pat)
            .case_insensitive(*case_insensitive)
            .build()
            .map_err(|e| {
                RenameError::BadRegex(
                    e.to_string()
                        .lines()
                        .last()
                        .unwrap_or("")
                        .trim()
                        .to_string(),
                )
            }),
    )
}

/// `replace` with every `$1` written as `${1}`, for a pattern of `groups` groups (the whole match, `$0`, counted).
///
/// WHY: the regex crate takes all the letters, digits and `_` after a `$` as the group's name, so `$1_new` asked for a group called
/// "1_new", and what group 1 had found was dropped from the file's name. Here the number ends with its digits, as in other editors:
/// the longest one that is a group (`$10` with one group is group 1 and a "0"). A number no group has stays as it was typed.
fn numbered_groups(replace: &str, groups: usize) -> String {
    let mut out = String::with_capacity(replace.len() + 8);
    let mut rest = replace;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            // `$$`, `${name}` and `$name` are left to the crate, each taken whole: no group starts inside them. A brace that is never
            // closed is text, and must not find the `}` of a number written after it.
            let whole = match rest.as_bytes().first() {
                Some(b'$') => 1,
                Some(b'{') => rest.find('}').map_or(0, |end| end + 1),
                _ => 0,
            };
            out.push_str(if whole == 0 && rest.starts_with('{') {
                "$$"
            } else {
                "$"
            });
            out.push_str(&rest[..whole]);
            rest = &rest[whole..];
        } else if let Some(n) = (1..=digits)
            .rev()
            .find(|&n| rest[..n].parse::<usize>().is_ok_and(|g| g < groups))
        {
            out.push_str("${");
            out.push_str(&rest[..n]);
            out.push('}');
            rest = &rest[n..];
        } else {
            out.push_str("$$");
        }
    }
    out.push_str(rest);
    out
}

pub(super) fn transform(
    item: &RenameItem,
    idx: usize,
    spec: &RenameSpec,
    re: Option<&Result<regex::Regex, RenameError>>,
) -> Result<String, RenameError> {
    let (stem, ext) = split_ext(&item.name, item.is_dir);
    let (target, tail): (&str, &str) = if spec.include_ext {
        (&item.name, "")
    } else {
        (stem, ext)
    };
    let body = match &spec.mode {
        Mode::FindReplace { replace, regex, .. } => {
            if let Some(re) = re {
                let re = re.as_ref().map_err(Clone::clone)?;
                if *regex {
                    re.replace_all(target, numbered_groups(replace, re.captures_len()).as_str())
                        .into_owned()
                } else {
                    re.replace_all(target, regex::NoExpand(replace.as_str()))
                        .into_owned()
                }
            } else {
                target.to_string()
            }
        }
        Mode::Pattern {
            pattern,
            start,
            step,
        } => {
            let n = i64::try_from(idx)
                .ok()
                .and_then(|pos| step.checked_mul(pos))
                .and_then(|delta| start.checked_add(delta))
                .ok_or(RenameError::CounterOverflow)?;
            let name_tok = if spec.include_ext {
                item.name.as_str()
            } else {
                stem
            };
            // (a date is formatted only when the pattern uses it)
            let when = |tok: &str, ms: i64| {
                if pattern.contains(tok) {
                    format_date(ms)
                } else {
                    String::new()
                }
            };
            let dates = Dates {
                modified: when("{date", item.modified_ms),
                created: when("{created", item.created_ms),
                today: when("{today", jiff::Timestamp::now().as_millisecond()),
            };
            expand_pattern(pattern, n, name_tok, ext, &dates, &item.parent)
        }
        Mode::Case(k) => {
            // The extension (when included) is never cased with locale rules: ".AVI" must
            // become ".avi", not ".avı".
            let (words, ext_part) = if spec.include_ext {
                split_ext(target, item.is_dir)
            } else {
                (target, "")
            };
            let words = match k {
                CaseKind::Lower => words.to_lowercase(),
                CaseKind::Upper => words.to_uppercase(),
                CaseKind::Title => words
                    .split_inclusive(char::is_whitespace)
                    .map(|s| {
                        let mut it = s.chars();
                        it.next().map_or_else(String::new, |c| {
                            c.to_uppercase().to_string() + &it.as_str().to_lowercase()
                        })
                    })
                    .collect::<String>(),
            };
            let ext_part = match k {
                CaseKind::Upper => ext_part.to_ascii_uppercase(),
                _ => ext_part.to_ascii_lowercase(),
            };
            format!("{words}{ext_part}")
        }
        Mode::PrefixSuffix { prefix, suffix } => format!("{prefix}{target}{suffix}"),
    };
    Ok(format!("{body}{tail}"))
}

/// Computes new names. The result has the same length/order as `items`; an unchanged name is `Ok(old)`.
pub fn compute(items: &[RenameItem], spec: &RenameSpec) -> Vec<Result<String, RenameError>> {
    let re = find_regex(spec);
    let mut out: Vec<Result<String, RenameError>> = items
        .iter()
        .enumerate()
        .map(|(i, it)| {
            let n = transform(it, i, spec, re.as_ref())?;
            // (a name that stays needs no permission: "2026-12-27 12:30.png" is an ordinary one on Linux, and one such file among the
            // selected ones stopped the whole rename)
            if n != it.name {
                validate(&n)?;
            }
            Ok(n)
        })
        .collect();

    let mut count: HashMap<String, usize> = HashMap::new();
    for n in out.iter().flatten() {
        *count.entry(n.to_lowercase()).or_default() += 1;
    }
    let existing: HashSet<String> = spec.existing.iter().map(|s| s.to_lowercase()).collect();
    // (names that only stay are side by side already: "Makefile" and "makefile" on Linux, where they stopped the whole rename)
    let moving: HashSet<String> = items
        .iter()
        .zip(&out)
        .filter_map(|(it, r)| r.as_ref().ok().filter(|n| **n != it.name))
        .map(|n| n.to_lowercase())
        .collect();
    for r in &mut out {
        if let Ok(n) = r {
            let k = n.to_lowercase();
            if !moving.contains(&k) {
                continue;
            }
            if count.get(&k).copied().unwrap_or(0) > 1 {
                *r = Err(RenameError::Duplicate);
            } else if existing.contains(&k) {
                *r = Err(RenameError::Exists);
            }
        }
    }
    out
}

/// One rename inside a single folder (names only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// Current leaf.
    pub from: String,
    /// Next leaf, possibly temporary.
    pub to: String,
}

/// Turns `(old, new)` pairs into an ordered, swap-safe list of renames. Every pair whose target
/// equals another batch member's current name goes through a temporary name (`tmp(i)`, which must
/// not exist in the folder): first all moves-out, then the plain moves, then all moves-in.
/// Unchanged pairs are skipped; case-only renames also go through a temporary name.
pub fn plan(pairs: &[(String, String)], tmp: impl Fn(usize) -> String) -> Vec<Step> {
    let changed: Vec<(usize, &(String, String))> = pairs
        .iter()
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .collect();
    let olds: HashSet<String> = changed.iter().map(|(_, (a, _))| a.to_lowercase()).collect();
    let (mut out, mut direct, mut back) = (Vec::new(), Vec::new(), Vec::new());
    for (i, (old, new)) in changed {
        let case_only = old.to_lowercase() == new.to_lowercase();
        if case_only || olds.contains(&new.to_lowercase()) {
            let t = tmp(i);
            out.push(Step {
                from: old.clone(),
                to: t.clone(),
            });
            back.push(Step {
                from: t,
                to: new.clone(),
            });
        } else {
            direct.push(Step {
                from: old.clone(),
                to: new.clone(),
            });
        }
    }
    out.extend(direct);
    out.extend(back);
    out
}
