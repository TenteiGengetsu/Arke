//! Read-only side-by-side text pages. Keep line endings in the comparison keys.
use super::{
    filediff::{self, LineDiff},
    scan::Progress,
};
use arke_formats::text::{bom_len, decode_text};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read},
    path::Path,
};

/// Bounded side-by-side text view.
pub struct Page {
    /// Source lines with terminators.
    pub lines: [Vec<String>; 2],
    /// Encoding per input.
    pub labels: [String; 2],
    /// Aligned rows and navigation anchors.
    pub diff: LineDiff,
    /// Number of preceding lines per source.
    pub offset: usize,
    /// At least one source continues.
    pub more: bool,
}
// Fixed line windows keep both sides aligned by source line for long inputs.
const PAGE: usize = 8192;
fn read(
    path: &Path,
    offset: usize,
    p: &Progress,
    legacy: &dyn Fn(&[u8]) -> String,
) -> io::Result<(Vec<String>, String, bool)> {
    let mut r = BufReader::new(File::open(path)?);
    let mut data = Vec::new();
    let mut lines = Vec::new();
    let mut label = String::new();
    let mut utf16 = None;
    let mut total = 0;
    for i in 0..offset + PAGE {
        if p.cancelled() {
            return Err(io::Error::other("已取消"));
        }
        data.clear();
        const LIMIT: usize = 32 * 1024 * 1024;
        loop {
            if p.cancelled() {
                return Err(io::Error::other("已取消"));
            }
            let n = r
                .by_ref()
                .take((LIMIT + 1 - data.len()) as u64)
                .read_until(b'\n', &mut data)?;
            if data.len() > LIMIT {
                return Err(io::Error::other("单行超过 32 MiB"));
            }
            if n == 0 {
                break;
            }
            if i == 0 {
                utf16 = match data.get(..2) {
                    Some([255, 254]) => Some(true),
                    Some([254, 255]) => Some(false),
                    _ => None,
                };
            }
            let Some(little) = utf16 else { break };
            if data.len() % 2 == 1 {
                let mut next = [0];
                r.read_exact(&mut next)?;
                data.push(next[0]);
            }
            let eol = if little { [10, 0] } else { [0, 10] };
            if data.ends_with(&eol) {
                break;
            }
        }
        if data.is_empty() {
            break;
        }
        if i >= offset || i == 0 {
            let bom = bom_len(&data);
            let text = if let Some(le) = utf16 {
                if data.len() % 2 != 0 {
                    return Err(io::Error::other("UTF-16 数据不完整"));
                }
                let units = data.chunks_exact(2).map(|v| {
                    if le {
                        u16::from_le_bytes([v[0], v[1]])
                    } else {
                        u16::from_be_bytes([v[0], v[1]])
                    }
                });
                if i == 0 {
                    label = if le {
                        "UTF-16 LE · BOM"
                    } else {
                        "UTF-16 BE · BOM"
                    }
                    .into()
                }
                char::decode_utf16(units)
                    .collect::<Result<String, _>>()
                    .map_err(io::Error::other)?
            } else {
                let (mut line, enc) =
                    decode_text(&data, legacy).ok_or_else(|| io::Error::other("不能按文本读取"))?;
                if bom != 0 {
                    line.insert(0, '\u{feff}')
                }
                if i == 0 {
                    label = format!("{}{}", enc.label(), if bom != 0 { " · BOM" } else { "" })
                }
                line
            };
            if i >= offset {
                total += text.len();
                if total > 32 * 1024 * 1024 {
                    return Err(io::Error::other(
                        "单页文本超过 32 MiB，无法在内存预算内比较",
                    ));
                }
                lines.push(text)
            }
        }
    }
    Ok((lines, label, !r.fill_buf()?.is_empty()))
}
/// Compare a zero-based page with the platform legacy decoder.
pub fn compare(
    paths: &[std::path::PathBuf; 2],
    page: usize,
    p: &Progress,
    legacy: &dyn Fn(&[u8]) -> String,
) -> Result<Page, String> {
    let offset = page * PAGE;
    let load =
        |path: &Path| read(path, offset, p, legacy).map_err(|e| format!("{}: {e}", path.display()));
    let (a, l, m) = load(&paths[0])?;
    let (b, r, n) = load(&paths[1])?;
    let diff = filediff::diff_lines(&a, &b, &|| p.cancelled()).ok_or("已取消")?;
    Ok(Page {
        lines: [a, b],
        labels: [l, r],
        diff,
        offset,
        more: m || n,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utf16_newline_inside_code_unit() {
        let d = tempfile::tempdir().unwrap();
        let paths = [d.path().join("le"), d.path().join("be")];
        let input = "\u{feff}\u{0a2a}\u{4e0a}😀\r\n末";
        for (i, path) in paths.iter().enumerate() {
            let bytes: Vec<u8> = input
                .encode_utf16()
                .flat_map(|u| {
                    if i == 0 {
                        u.to_le_bytes()
                    } else {
                        u.to_be_bytes()
                    }
                })
                .collect();
            std::fs::write(path, bytes).unwrap();
        }
        let page = compare(&paths, 0, &Progress::default(), &|_| unreachable!()).unwrap();
        assert!(page.diff.is_same());
        assert_eq!(page.lines[0].len(), 2);
        assert_eq!(page.lines[1].concat(), input);
    }
    #[test]
    fn continuation_and_coarse_diff() {
        let d = tempfile::tempdir().unwrap();
        let paths = [d.path().join("a"), d.path().join("b")];
        for (i, p) in paths.iter().enumerate() {
            std::fs::write(p, format!("{}末行{i}", format!("v{i}\n").repeat(PAGE))).unwrap();
        }
        let load = |n| compare(&paths, n, &Progress::default(), &|_| unreachable!()).unwrap();
        let first = load(0);
        assert!(first.more && first.diff.coarse);
        let next = load(1);
        assert_eq!(next.offset, PAGE);
        assert_eq!(next.lines[0], ["末行0"]);
        assert!(!next.more);
    }
    #[test]
    fn unicode_endings() {
        let d = tempfile::tempdir().unwrap();
        let paths = [d.path().join("a"), d.path().join("b")];
        std::fs::write(&paths[0], "\u{feff}中文😀\r\n第2行\n").unwrap();
        std::fs::write(&paths[1], "中文😀\n第2行").unwrap();
        let page = compare(&paths, 0, &Progress::default(), &|_| unreachable!()).unwrap();
        assert_eq!(page.diff.removed, 2);
        assert_eq!(page.lines[0][0], "\u{feff}中文😀\r\n");
        assert_eq!(filediff::changed_span("文甲😀", "文乙😀"), (3..6, 3..6));
    }
}
