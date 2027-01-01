//! Plans for the advanced rename dialog. Paths always stay under their original parent.
use super::rename::{self, RenameItem, RenameSpec};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
#[derive(Clone, Debug, PartialEq, Eq)]
/// One proposed edit.
pub struct Row {
    /// Original absolute path.
    pub path: PathBuf,
    /// Proposed leaf with extension.
    pub new_name: String,
    /// Blocking issue, empty if valid.
    pub problem: String,
}
#[derive(Default, Debug)]
/// Validated batch in selection order.
pub struct Preview {
    /// One item per original path.
    pub rows: Vec<Row>,
    /// Unmatched translation entries.
    pub notes: Vec<String>,
}
/// Ordered source and destination paths.
pub type Changes = Vec<(PathBuf, PathBuf)>;
fn key(s: &str) -> String {
    s.replace('\\', "/").to_lowercase()
}
fn ms(time: std::io::Result<SystemTime>) -> i64 {
    time.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64)
}
fn parse_map(s: &str) -> Result<HashMap<String, String>, String> {
    let mut map = HashMap::new();
    for (i, line) in s.trim_start_matches('\u{feff}').lines().enumerate() {
        let Some((old, new)) = line.split_once('\t') else {
            return Err(format!("第 {} 行需要两列 TSV", i + 1));
        };
        if old.is_empty() || new.is_empty() || new.contains('\t') {
            return Err(format!("第 {} 行列数或名称无效", i + 1));
        }
        if map.insert(key(old), new.to_owned()).is_some() {
            return Err(format!("重复路径 · {old}"));
        }
    }
    Ok(map)
}
/// Compute a read-only preview with edits taking precedence.
pub fn preview(
    root: &Path,
    paths: &[PathBuf],
    spec: &RenameSpec,
    tsv: Option<&str>,
    edits: &HashMap<PathBuf, String, impl std::hash::BuildHasher>,
) -> Result<Preview, String> {
    if paths.is_empty() {
        return Err("先选中要更名的文件".into());
    }
    let mut mapping = tsv.map(parse_map).transpose()?;
    let mut out = Preview::default();
    let mut items = Vec::with_capacity(paths.len());
    let mut old = HashSet::new();
    for path in paths {
        let meta = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("文件名无法读取")?;
        if !old.insert(path.clone()) {
            return Err(format!("重复选择 · {}", path.display()));
        }
        let mut item = RenameItem::new(name, meta.is_dir(), ms(meta.modified()))
            .with_created(ms(meta.created()));
        item.parent = path
            .parent()
            .and_then(Path::file_name)
            .map_or_default(|n| n.to_string_lossy().into_owned());
        items.push(item);
    }
    let regex = rename::find_regex(spec);
    let mut counts = HashMap::new();
    for (i, path) in paths.iter().enumerate() {
        let rel = path
            .strip_prefix(root)
            .map_err(|err| format!("选区不在当前目录下 · {} · {err}", path.display()))?;
        if path.ancestors().skip(1).any(|p| old.contains(p)) {
            return Err("请分开改名父目录和它的子项".into());
        }
        let mapped = mapping
            .as_mut()
            .and_then(|m| m.remove(&key(&rel.to_string_lossy())));
        let result = if let Some(edit) = edits.get(path) {
            Ok(edit.clone())
        } else if mapping.is_some() {
            mapped.ok_or_else(|| "缺少映射".to_string())
        } else {
            rename::transform(&items[i], i, spec, regex.as_ref()).map_err(|e| format!("{e:?}"))
        };
        let mut row = Row {
            path: path.clone(),
            new_name: String::new(),
            problem: String::new(),
        };
        match result {
            Ok(name) => {
                row.new_name = name;
                if let Err(err) = rename::validate(&row.new_name) {
                    row.problem = format!("无效名称 · {err:?}");
                } else {
                    *counts
                        .entry((path.parent(), row.new_name.to_lowercase()))
                        .or_insert(0) += 1;
                }
            }
            Err(s) => row.problem = s,
        }
        out.rows.push(row);
    }
    if let Some(m) = mapping {
        for name in m.keys() {
            out.notes.push(format!("未选中的映射 · {name}"));
        }
    }
    let mut occupied = HashSet::new();
    let mut dirs = HashSet::new();
    for path in paths {
        let dir = path.parent().ok_or("不能改名根目录")?;
        if dirs.insert(dir) {
            for file in fs::read_dir(dir).map_err(|e| e.to_string())? {
                let file = file.map_err(|e| e.to_string())?;
                if !old.contains(&file.path()) {
                    occupied.insert((Some(dir), file.file_name().to_string_lossy().to_lowercase()));
                }
            }
        }
    }
    for r in &mut out.rows {
        let k = (r.path.parent(), r.new_name.to_lowercase());
        if counts.get(&k).is_some_and(|n| *n > 1) {
            r.problem = "多个条目指向同名目标".into();
        } else if occupied.contains(&k) {
            r.problem = "已存在同名项目".into();
        }
    }
    Ok(out)
}
impl Preview {
    /// Produce a swap-safe sequence after conflicts are resolved.
    pub fn steps(&self) -> Result<Changes, String> {
        if !self.notes.is_empty() || self.rows.iter().any(|r| !r.problem.is_empty()) {
            return Err("请先解决预览中的冲突或未匹配项".into());
        }
        let mut groups = BTreeMap::<&Path, Vec<(String, String)>>::new();
        for r in &self.rows {
            let d = r.path.parent().ok_or("不能改名根目录")?;
            let file = r
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("文件名无法读取")?;
            groups
                .entry(d)
                .or_default()
                .push((file.into(), r.new_name.clone()));
        }
        let mut steps = vec![];
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        for (dir, pairs) in groups {
            for s in rename::plan(&pairs, |i| format!(".arke-stage-{id}-{i}")) {
                steps.push((dir.join(s.from), dir.join(s.to)));
            }
        }
        if steps.is_empty() {
            return Err("没有需要修改的名称".into());
        }
        Ok(steps)
    }
}
/// Apply and compensate in reverse order on failure. The passed operation must refuse replacement.
pub fn execute(
    steps: &[(PathBuf, PathBuf)],
    mut apply: impl FnMut(&Path, &Path) -> Result<(), String>,
) -> Result<Changes, String> {
    let mut undo = Changes::new();
    for (from, to) in steps {
        if let Err(e) = apply(from, to) {
            let mut report = format!("{} → {} · {e}", from.display(), to.display());
            for (a, b) in undo.iter().rev() {
                if let Err(msg) = apply(a, b) {
                    report = format!(
                        "{report}\n回滚失败 {} → {} · {msg}",
                        a.display(),
                        b.display()
                    );
                }
            }
            return Err(report);
        }
        undo.push((to.clone(), from.clone()));
    }
    undo.reverse();
    Ok(undo)
}
#[cfg(test)]
mod tests {
    use super::rename::Mode;
    use super::*;
    fn run(from: &Path, to: &Path) -> Result<(), String> {
        if to.exists() {
            return Err("occupied".into());
        }
        fs::rename(from, to).map_err(|e| e.to_string())
    }
    #[test]
    fn tsv_swap_and_undo() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let a = root.join("甲");
        let b = root.join("乙");
        fs::write(&a, "A").unwrap();
        fs::write(&b, "B").unwrap();
        let spec = RenameSpec::new(Mode::Case(rename::CaseKind::Lower));
        let make = |s: &str| {
            preview(
                root,
                &[b.clone(), a.clone()],
                &spec,
                Some(s),
                &HashMap::new(),
            )
            .unwrap()
            .steps()
        };
        assert!(make("甲\t乙").is_err());
        assert!(make("甲\tNUL\n乙\tb").is_err());
        assert!(make("甲\tA\n乙\ta").is_err());
        let steps = make("甲\t乙\n乙\t甲").unwrap();
        let undo = execute(&steps, run).unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"B");
        execute(&undo, run).unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"A");
        let mut count = 0;
        assert!(
            execute(&steps, |a, b| {
                count += 1;
                if count == 3 {
                    Err("interrupt".into())
                } else {
                    run(a, b)
                }
            })
            .is_err()
        );
        assert_eq!(fs::read(&b).unwrap(), b"B");
        assert_eq!(fs::read_dir(root).unwrap().count(), 2);
    }
    #[test]
    fn case_only_and_existing_sibling() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let a = root.join("a B.txt");
        fs::write(&a, "one").unwrap();
        fs::write(root.join("taken.txt"), "two").unwrap();
        let rule = RenameSpec::new(Mode::Case(rename::CaseKind::Upper));
        let preview_for =
            |s: Option<&str>| preview(root, std::slice::from_ref(&a), &rule, s, &HashMap::new());
        assert!(
            preview_for(Some("a B.txt\tTAKEN.txt"))
                .unwrap()
                .steps()
                .is_err()
        );
        assert!(preview_for(Some("a B.txt\tnew.txt\na b.TXT\tother.txt")).is_err());
        assert_eq!(
            preview_for(Some("a B.txt\tx.txt\nmissing\ty"))
                .unwrap()
                .notes
                .len(),
            1
        );
        let steps = preview_for(None).unwrap().steps().unwrap();
        assert_eq!(steps.len(), 2);
        let inverse = execute(&steps, run).unwrap();
        assert_eq!(fs::read(root.join("A B.txt")).unwrap(), b"one");
        execute(&inverse, run).unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"one");
        assert_eq!(fs::read(root.join("taken.txt")).unwrap(), b"two");
    }

    #[test]
    fn a_late_collision_restores_earlier_renames() {
        let dir = tempfile::tempdir().unwrap();
        let [a, b, new_a, new_b] = ["a", "b", "new-a", "new-b"].map(|n| dir.path().join(n));
        fs::write(&a, "first").unwrap();
        fs::write(&b, "second").unwrap();
        fs::write(&new_b, "occupied").unwrap();
        let steps = [(a.clone(), new_a.clone()), (b.clone(), new_b.clone())];
        assert!(execute(&steps, run).unwrap_err().contains("occupied"));
        assert!(!new_a.exists());
        assert_eq!(fs::read(a).unwrap(), b"first");
        assert_eq!(fs::read(b).unwrap(), b"second");
        assert_eq!(fs::read(new_b).unwrap(), b"occupied");
    }

    #[test]
    fn rename_modes() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("A甲.png");
        fs::write(&path, "x").unwrap();
        let check = |mode| {
            preview(
                d.path(),
                std::slice::from_ref(&path),
                &RenameSpec::new(mode),
                None,
                &HashMap::new(),
            )
            .unwrap()
            .rows
            .remove(0)
            .new_name
        };
        assert_eq!(
            check(Mode::Pattern {
                pattern: "{name:2:1}_{n:03}".into(),
                start: 2,
                step: 2
            }),
            "甲_002.png"
        );
        assert_eq!(
            check(Mode::FindReplace {
                find: "^A(.*)".into(),
                replace: "$1_test".into(),
                case_insensitive: false,
                regex: true
            }),
            "甲_test.png"
        );
    }
}
