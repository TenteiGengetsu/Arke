//! On-demand comparison of two roots. Only differences and incomplete checks reach the UI.
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::{
    collections::BTreeMap,
    fs::{self, File, Metadata},
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(Default)]
/// Per-operation progress.
pub struct Progress {
    /// Stop request.
    pub stop: AtomicBool,
    /// Pause between reads.
    pub paused: AtomicBool,
    /// Entries visited.
    pub seen: AtomicUsize,
}
impl Progress {
    /// Request cancellation.
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
    /// Wait through a pause then check for cancellation.
    pub fn cancelled(&self) -> bool {
        while self.paused.load(Ordering::Relaxed) && !self.stop.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(35));
        }
        self.stop.load(Ordering::Relaxed)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Reason to display a row.
pub enum State {
    /// Left only.
    Left,
    /// Right only.
    Right,
    /// Left is newer.
    NewLeft,
    /// Right is newer.
    NewRight,
    /// Different data with equivalent timestamps.
    Conflict,
    /// File versus directory.
    Type,
    /// Link or special file skipped.
    Link,
    /// Incomplete read.
    Unreadable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Proposed operation in the read-only plan.
pub enum Direction {
    /// Leave untouched.
    Skip,
    /// Left to right.
    ToRight,
    /// Right to left.
    ToLeft,
}
/// A difference or a skipped check.
pub struct Difference {
    /// Relative paths preserving spelling.
    pub names: [PathBuf; 2],
    /// File lengths in bytes.
    pub sizes: [u64; 2],
    /// Classification.
    pub state: State,
    /// Diagnostic for incomplete reads.
    pub detail: String,
    /// User-selected direction.
    pub dir: Direction,
    /// Both sides are ordinary files.
    pub pair: bool,
    /// A directory marker, never the sum of a subtree.
    pub directory: bool,
}
impl Difference {
    /// Whether the source exists and can be planned.
    pub fn allows(&self, d: Direction) -> bool {
        use State::*;
        match d {
            Direction::Skip => true,
            Direction::ToLeft => matches!(self.state, Right | NewLeft | NewRight | Conflict),
            Direction::ToRight => matches!(self.state, Left | NewLeft | NewRight | Conflict),
        }
    }
    /// Bytes from proposed source.
    pub fn bytes(&self) -> u64 {
        match self.dir {
            Direction::Skip => 0,
            Direction::ToRight => self.sizes[0],
            Direction::ToLeft => self.sizes[1],
        }
    }
}
fn patterns(spec: &str) -> Result<GlobSet, String> {
    let mut b = GlobSetBuilder::new();
    for term in spec.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        b.add(
            GlobBuilder::new(term.trim_end_matches('/'))
                .case_insensitive(true)
                .literal_separator(true)
                .build()
                .map_err(|e| e.to_string())?,
        );
    }
    b.build().map_err(|e| e.to_string())
}
fn matches(set: &GlobSet, p: &Path) -> bool {
    set.is_match(p) || p.file_name().is_some_and(|n| set.is_match(Path::new(n)))
}
/// Settings captured at scan start.
pub struct Options {
    /// Descend into folders.
    pub recursive: bool,
    /// Verify file bytes.
    pub content: bool,
    /// Semicolon-separated inclusion globs.
    pub include: String,
    /// Patterns pruned before traversal.
    pub exclude: String,
}
fn linked(m: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.is_symlink()
    }
}
type Children = BTreeMap<String, [Option<PathBuf>; 2]>;
fn list(
    root: &Path,
    rel: &Path,
    side: usize,
    items: &mut Children,
    exclude: &GlobSet,
    progress: &Progress,
) -> io::Result<()> {
    for entry in fs::read_dir(root.join(rel))? {
        if progress.cancelled() {
            break;
        }
        let name = entry?.file_name();
        let p = rel.join(&name);
        if matches(exclude, &p) {
            continue;
        }
        let key = name
            .to_str()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "non-Unicode name"))?
            .to_lowercase();
        if items.entry(key).or_default()[side].replace(p).is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ambiguous case variants",
            ));
        }
    }
    Ok(())
}
fn compare(
    a: &Metadata,
    b: &Metadata,
    paths: &[PathBuf; 2],
    content: bool,
    p: &Progress,
) -> io::Result<Option<State>> {
    let x = a.modified()?;
    let y = b.modified()?;
    if content && a.len() == b.len() {
        let same = super::panecompare::same_reader(
            &mut File::open(&paths[0])?,
            &mut File::open(&paths[1])?,
            &mut |_| {},
            &|| p.cancelled(),
        )?;
        if same != Some(false) {
            return Ok(None);
        }
    }
    let close = x
        .duration_since(y)
        .or_else(|_| y.duration_since(x))
        .is_ok_and(|d| d < crate::compare::TIME_TOLERANCE);
    Ok(if close {
        (content || a.len() != b.len()).then_some(State::Conflict)
    } else if x > y {
        Some(State::NewLeft)
    } else {
        Some(State::NewRight)
    })
}
/// The caller owns the plan. A cancelled scan never returns a partial executable result.
pub fn scan(roots: &[PathBuf; 2], opts: &Options, p: &Progress) -> Result<Vec<Difference>, String> {
    use State::*;
    let inc = patterns(&opts.include)?;
    let exc = patterns(&opts.exclude)?;
    for root in roots {
        let meta = fs::symlink_metadata(root).map_err(|e| format!("{}: {e}", root.display()))?;
        if linked(&meta) || !meta.is_dir() {
            return Err(format!("需要本地普通目录 · {}", root.display()));
        }
    }
    let mut queue = vec![([PathBuf::new(), PathBuf::new()], [true, true])];
    let mut out = Vec::new();
    while let Some((rel, exists)) = queue.pop() {
        if p.cancelled() {
            break;
        }
        let mut children = Children::new();
        let mut failure = None;
        for i in 0..2 {
            if exists[i]
                && let Err(e) = list(&roots[i], &rel[i], i, &mut children, &exc, p)
            {
                failure = Some(format!("{}: {e}", roots[i].join(&rel[i]).display()));
                break;
            }
        }
        if let Some(detail) = failure {
            out.push(Difference {
                names: rel,
                sizes: [0; 2],
                state: Unreadable,
                detail,
                dir: Direction::Skip,
                pair: false,
                directory: false,
            });
            continue;
        }
        for pair in children.into_values() {
            if p.cancelled() {
                break;
            }
            p.seen.fetch_add(1, Ordering::Relaxed);
            let Some(file) = pair.iter().flatten().next().and_then(|v| v.file_name()) else {
                continue;
            };
            let names =
                std::array::from_fn(|i| pair[i].clone().unwrap_or_else(|| rel[i].join(file)));
            let paths: [PathBuf; 2] = std::array::from_fn(|i| roots[i].join(&names[i]));
            let mut row = Difference {
                names,
                sizes: [0; 2],
                state: Unreadable,
                detail: String::new(),
                dir: Direction::Skip,
                pair: false,
                directory: false,
            };
            let mut read = || -> io::Result<Option<State>> {
                let meta = |i: usize| {
                    pair[i]
                        .as_ref()
                        .map(|_| fs::symlink_metadata(&paths[i]))
                        .transpose()
                };
                let (a, b) = (meta(0)?, meta(1)?);
                let mut dirs = [false; 2];
                for (i, m) in [a.as_ref(), b.as_ref()].into_iter().enumerate() {
                    if let Some(m) = m {
                        if linked(m) || (!m.is_file() && !m.is_dir()) {
                            return Ok(Some(Link));
                        }
                        dirs[i] = m.is_dir();
                        if m.is_file() {
                            row.sizes[i] = m.len()
                        }
                    }
                }
                if dirs[0] || dirs[1] {
                    row.directory = true;
                    if a.is_some() && b.is_some() && dirs[0] != dirs[1] {
                        return Ok(Some(Type));
                    }
                    if opts.recursive {
                        queue.push((row.names.clone(), dirs));
                    }
                    if !inc.is_empty() {
                        return Ok(None);
                    }
                } else if !inc.is_empty() && !matches(&inc, &row.names[0]) {
                    return Ok(None);
                }
                match (&a, &b) {
                    (Some(a), Some(b)) if a.is_file() => {
                        row.pair = true;
                        compare(a, b, &paths, opts.content, p)
                    }
                    (Some(_), None) => Ok(Some(Left)),
                    (None, Some(_)) => Ok(Some(Right)),
                    _ => Ok(None),
                }
            };
            match read() {
                Ok(None) => continue,
                Ok(Some(state)) => {
                    row.state = state;
                    row.dir = match state {
                        Left | NewLeft => Direction::ToRight,
                        Right | NewRight => Direction::ToLeft,
                        _ => Direction::Skip,
                    };
                }
                Err(e) => {
                    row.detail = e.to_string();
                    row.pair = false;
                }
            }
            out.push(row);
        }
    }
    if p.cancelled() {
        Err("已取消 · 未生成计划".into())
    } else {
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_and_excluded() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let roots = [a.path().to_owned(), b.path().to_owned()];
        let stamp = std::time::SystemTime::now();
        for (i, d) in roots.iter().enumerate() {
            fs::create_dir(d.join("翻译")).unwrap();
            let f = d.join("翻译/a.json");
            fs::write(&f, [i as u8]).unwrap();
            File::options()
                .write(true)
                .open(f)
                .unwrap()
                .set_modified(stamp)
                .unwrap();
        }
        fs::create_dir(a.path().join(".git")).unwrap();
        fs::write(a.path().join(".git/key"), "skip").unwrap();
        let mut opt = Options {
            recursive: true,
            content: false,
            include: "*.json".into(),
            exclude: ".git;*.tmp".into(),
        };
        let p = Progress::default();
        assert!(scan(&roots, &opt, &p).unwrap().is_empty());
        opt.content = true;
        let rows = scan(&roots, &opt, &p).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, State::Conflict);
        assert_eq!(rows[0].dir, Direction::Skip);
        p.cancel();
        assert!(scan(&roots, &opt, &p).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(a.path(), a.path().join("loop")).unwrap();
        let rows = scan(
            &[a.path().into(), b.path().into()],
            &Options {
                recursive: true,
                content: true,
                include: String::new(),
                exclude: String::new(),
            },
            &Progress::default(),
        )
        .unwrap();
        assert_eq!(rows[0].state, State::Link);
        assert!(!rows[0].allows(Direction::ToRight));
    }
}
