// SPDX-License-Identifier: AGPL-3.0-only
//! On-demand tools. Only the entry buttons and command IDs live on the folder page.
use super::Workspace;
use crate::{
    components::field,
    custom_commands::RunCustomCommand,
    explorer::{Explorer, Services, ops::JobEnv},
    settings::SettingsStore,
    shell::{FileId, FileOp, OpOutcome},
    text_input::{InputEvent, TextInput},
    theme::{self, UiFont as _},
};
use arke_core::workbench::{
    batch, filediff,
    rename::{CaseKind, Mode, RenameSpec},
    scan::{self, Direction, Progress, State},
    text,
};
use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, ScrollStrategy, SharedString, TitlebarOptions,
    UniformListScrollHandle, Window, WindowBounds, WindowOptions, div, prelude::*, px, size,
    uniform_list,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Plan,
    Diff,
    Rename,
    Pins,
}
impl Tool {
    fn title(self) -> &'static str {
        match self {
            Self::Plan => "目录比较 · 同步预览",
            Self::Diff => "文本差异",
            Self::Rename => "高级改名",
            Self::Pins => "工作区按钮",
        }
    }
}
fn row() -> Div {
    div().flex().flex_none().items_center().gap_2().min_w_0()
}
fn button<T: 'static>(
    label: impl Into<SharedString>,
    cx: &Context<T>,
    f: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> AnyElement {
    let label = label.into();
    div()
        .id(label.clone())
        .flex_none()
        .cursor_pointer()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(theme::surface())
        .hover(|s| s.bg(theme::here_fill()))
        .child(label)
        .on_click(cx.listener(move |this, _, w, cx| f(this, w, cx)))
        .into_any_element()
}
fn save(key: String, value: Value, cx: &mut App) {
    SettingsStore::global(cx).update(cx, |s, cx| {
        s.update(
            move |prefs| {
                prefs.other.insert(key, value);
            },
            cx,
        );
    });
    cx.refresh_windows();
}
fn pins(key: &str, cx: &mut App) -> Vec<String> {
    SettingsStore::global(cx)
        .read(cx)
        .settings
        .other
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
impl Workspace {
    fn pin_key(&self, cx: &App) -> String {
        self.shown_workspace_name(cx).map_or_else(
            || "workbench.unnamed".into(),
            |name| format!("workbench.pins.{name}"),
        )
    }
    pub(super) fn workbench_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut bar = row()
            .id("workbench-tools")
            .debug_selector(|| "workbench-tools".into())
            .overflow_x_scroll()
            .px_2()
            .py_1()
            .text_size(theme::fs_13());
        for (i, tool) in [Tool::Plan, Tool::Diff, Tool::Rename, Tool::Pins]
            .into_iter()
            .enumerate()
        {
            bar = bar.child(
                div()
                    .debug_selector(move || format!("workbench-tool-{i}"))
                    .child(button(tool.title(), cx, move |this, _, cx| {
                        this.open_tool(tool, cx);
                    })),
            );
        }
        let pinned = pins(&self.pin_key(cx), cx);
        if !pinned.is_empty() {
            let view = self.active_view().clone();
            let targets = view.read(cx).menu_targets();
            let commands = view.update(cx, |e, cx| e.custom_rows(&targets, cx));
            for id in pinned {
                if let Some(&(key, ref name)) = commands.iter().find(|(key, _)| *key == id) {
                    bar = bar.child(
                        div()
                            .id(key)
                            .debug_selector(move || format!("workbench-{key}"))
                            .child(button(name.clone(), cx, move |ws, w, cx| {
                                ws.active_view().clone().update(cx, |e, cx| {
                                    e.on_run_custom(&RunCustomCommand(key), w, cx);
                                });
                            })),
                    );
                }
            }
        }
        bar.into_any_element()
    }
    fn open_tool(&self, tool: Tool, cx: &mut Context<Self>) {
        let active = self.active_view().read(cx);
        let root = active.current_path().map_or_default(Path::to_owned);
        let mut paths: Vec<_> = active.menu_targets().into_iter().map(|(p, _)| p).collect();
        let mut pair = [PathBuf::new(), PathBuf::new()];
        for (i, spot) in self.shown().spots().enumerate() {
            let e = self.view_at(spot).read(cx);
            if tool == Tool::Diff {
                if let [(p, false)] = e.menu_targets().as_slice() {
                    pair[i].clone_from(p);
                }
            } else if let Some(dir) = e.current_path() {
                dir.clone_into(&mut pair[i]);
            }
        }
        if tool == Tool::Diff && paths.len() == 2 {
            pair = [paths.remove(0), paths.remove(0)];
        }
        if tool != Tool::Rename {
            paths.clear();
        }
        Panel::open(
            tool,
            self.services.clone(),
            self.pin_key(cx),
            root,
            paths,
            pair,
            cx,
        );
    }
}
const PRESETS: &str = "workbench.rename.presets";
#[derive(PartialEq, Eq)]
enum Activity {
    Idle,
    Reading,
    Writing,
}
struct Panel {
    tool: Tool,
    services: Services,
    pin_key: String,
    root: PathBuf,
    paths: Vec<PathBuf>,
    inputs: Vec<Entity<TextInput>>,
    message: String,
    activity: Activity,
    progress: Arc<Progress>,
    recursive: bool,
    content: bool,
    changes: Vec<scan::Difference>,
    page: Option<text::Page>,
    page_no: usize,
    hunk: usize,
    scroll: UniformListScrollHandle,
    mode: usize,
    ext: bool,
    tsv: Option<Arc<String>>,
    edits: HashMap<PathBuf, String>,
    editing: Option<PathBuf>,
    preview: Option<batch::Preview>,
    undo: batch::Changes,
    ids: HashMap<PathBuf, FileId>,
    revision: usize,
}
enum Output {
    Plan(Vec<scan::Difference>),
    Diff(text::Page),
    Preview(batch::Preview, HashMap<PathBuf, FileId>),
    Written(batch::Changes, HashMap<PathBuf, FileId>),
}
impl Drop for Panel {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}
impl Panel {
    fn open(
        tool: Tool,
        services: Services,
        pin_key: String,
        root: PathBuf,
        paths: Vec<PathBuf>,
        pair: [PathBuf; 2],
        cx: &mut App,
    ) {
        let bounds = Bounds::centered(None, size(px(1040.), px(660.)), cx);
        let result = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(tool.title().into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx: &mut Context<Self>| {
                    let weak = cx.weak_entity();
                    window.on_window_should_close(cx, move |_, cx| {
                        weak.upgrade()
                            .is_none_or(|panel| panel.read(cx).activity != Activity::Writing)
                    });
                    let fields: Vec<(&str, String)> = match tool {
                        Tool::Plan | Tool::Diff => vec![
                            ("左侧路径", pair[0].display().to_string()),
                            ("右侧路径", pair[1].display().to_string()),
                            ("包含文件，例如 *.json;*.txt", String::new()),
                            ("排除，例如 .git;cache;**/译稿/**", String::new()),
                        ],
                        Tool::Rename => vec![
                            ("模板或查找内容", "{name}_{n:03}".into()),
                            ("替换为", String::new()),
                            ("起始", "1".into()),
                            ("步长", "1".into()),
                            ("预设名称", String::new()),
                            ("修正后的完整文件名", String::new()),
                        ],
                        Tool::Pins => vec![],
                    };
                    let inputs = fields
                        .into_iter()
                        .enumerate()
                        .map(|(i, (hint, value))| {
                            let input = cx.new(|cx| TextInput::new(hint, cx));
                            input.update(cx, |v, cx| v.set_text(value, cx));
                            cx.subscribe(&input, move |this, _, ev: &InputEvent, cx| {
                                if matches!(ev, InputEvent::Changed) && i < 4 {
                                    this.invalidate();
                                    cx.notify();
                                }
                            })
                            .detach();
                            input
                        })
                        .collect();
                    let mut panel = Self {
                        tool,
                        services,
                        pin_key,
                        root,
                        paths,
                        inputs,
                        message: String::new(),
                        activity: Activity::Idle,
                        progress: Arc::default(),
                        recursive: true,
                        content: true,
                        changes: vec![],
                        page: None,
                        page_no: 0,
                        hunk: 0,
                        scroll: UniformListScrollHandle::new(),
                        mode: 0,
                        ext: false,
                        tsv: None,
                        edits: HashMap::new(),
                        editing: None,
                        preview: None,
                        undo: vec![],
                        ids: HashMap::new(),
                        revision: 0,
                    };
                    if tool == Tool::Diff && pair.iter().all(|v| !v.as_os_str().is_empty()) {
                        panel.compare(cx);
                    }
                    panel
                })
            },
        );
        if let Err(error) = result {
            log::error!("{}: {error}", tool.title());
        }
    }
    fn invalidate(&mut self) {
        self.revision += 1;
        self.preview = None;
        self.page = None;
        self.page_no = 0;
        self.changes = vec![];
        self.hunk = 0;
        self.message.clear();
        if self.activity != Activity::Writing {
            self.progress.cancel();
        }
    }
    fn value(&self, i: usize, cx: &App) -> String {
        self.inputs[i].read(cx).text().to_owned()
    }
    fn set(&self, i: usize, value: String, cx: &mut App) {
        self.inputs[i].update(cx, |v, cx| v.set_text(value, cx));
    }
    fn pair(&self, cx: &App) -> [PathBuf; 2] {
        std::array::from_fn(|i| self.value(i, cx).into())
    }
    fn run(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Progress) -> Result<Output, String> + Send + 'static,
    ) {
        self.progress = Arc::default();
        if self.activity == Activity::Idle {
            self.activity = Activity::Reading;
        }
        self.message.clear();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        let p = Arc::clone(&self.progress);
        let rev = self.revision;
        let task = cx.background_spawn(async move { work(&p) });
        if self.tool == Tool::Plan {
            let token = Arc::clone(&self.progress);
            cx.spawn(async move |weak, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(180))
                        .await;
                    if !weak
                        .update(cx, |this, cx| {
                            cx.notify();
                            this.activity != Activity::Idle && Arc::ptr_eq(&this.progress, &token)
                        })
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.activity = Activity::Idle;
                cx.notify();
                if this.revision != rev {
                    return;
                }
                match result {
                    Ok(Output::Plan(changes)) => {
                        this.message = format!(
                            "已检查 {} 项，差异或跳过 {} 项",
                            this.progress.seen.load(Ordering::Relaxed),
                            changes.len()
                        );
                        this.changes = changes;
                    }
                    Ok(Output::Diff(page)) => {
                        this.hunk = 0;
                        if let Some(&i) = page.diff.hunks.first() {
                            this.scroll.scroll_to_item(i, ScrollStrategy::Top);
                        }
                        this.page = Some(page);
                    }
                    Ok(Output::Preview(preview, ids)) => {
                        this.ids = ids;
                        this.message = format!(
                            "已预览 {} 项，冲突 {} 项，未匹配 {} 项",
                            preview.rows.len(),
                            preview
                                .rows
                                .iter()
                                .filter(|r| !r.problem.is_empty())
                                .count(),
                            preview.notes.len()
                        );
                        this.preview = Some(preview);
                    }
                    Ok(Output::Written(undo, ids)) => {
                        this.ids = ids;
                        this.message = if undo.is_empty() {
                            "已撤销"
                        } else {
                            "改名完成，可在关闭窗口前撤销"
                        }
                        .into();
                        this.undo = undo;
                        this.preview = None;
                    }
                    Err(e) => this.message = e,
                }
            });
        })
        .detach();
        cx.notify();
    }
    fn compare(&mut self, cx: &mut Context<Self>) {
        let pair = self.pair(cx);
        if pair.iter().any(|p| {
            !p.is_absolute()
                || arke_core::site::off_disk(p)
                || arke_core::archive_path::in_archive(p)
        }) {
            self.message = "请填入两个本地绝对路径".into();
            cx.notify();
            return;
        }
        if self.tool == Tool::Plan {
            let opts = scan::Options {
                recursive: self.recursive,
                content: self.content,
                include: self.value(2, cx),
                exclude: self.value(3, cx),
            };
            self.changes = vec![];
            self.run(cx, move |p| scan::scan(&pair, &opts, p).map(Output::Plan));
        } else {
            let shell = Arc::clone(&self.services.shell);
            let page = self.page_no;
            self.page = None;
            self.run(cx, move |p| {
                text::compare(&pair, page, p, &|bytes| shell.decode_ansi(bytes)).map(Output::Diff)
            });
        }
    }

    fn rule(&self, cx: &App) -> Result<RenameSpec, String> {
        let first = self.value(0, cx);
        let mode = match self.mode {
            0 => Mode::Pattern {
                pattern: first,
                start: self
                    .value(2, cx)
                    .parse()
                    .map_err(|e| format!("起始值应为整数 · {e}"))?,
                step: self
                    .value(3, cx)
                    .parse()
                    .map_err(|e| format!("步长应为整数 · {e}"))?,
            },
            1 | 2 => Mode::FindReplace {
                find: first,
                replace: self.value(1, cx),
                regex: self.mode == 2,
                case_insensitive: false,
            },
            3 => Mode::Case(CaseKind::Lower),
            4 => Mode::Case(CaseKind::Upper),
            _ => Mode::Case(CaseKind::Title),
        };
        let mut spec = RenameSpec::new(mode);
        spec.include_ext = self.ext;
        Ok(spec)
    }
    fn preview(&mut self, cx: &mut Context<Self>) {
        self.invalidate();
        if !self.root.is_absolute()
            || arke_core::site::off_disk(&self.root)
            || arke_core::archive_path::in_archive(&self.root)
        {
            self.message = "请选择本地文件夹内的项目".into();
            cx.notify();
            return;
        }
        let rule = if self.tsv.is_some() {
            RenameSpec::new(Mode::Case(CaseKind::Lower))
        } else {
            match self.rule(cx) {
                Ok(s) => s,
                Err(e) => {
                    self.message = e;
                    cx.notify();
                    return;
                }
            }
        };
        let (root, paths, tsv, edits) = (
            self.root.clone(),
            self.paths.clone(),
            self.tsv.clone(),
            self.edits.clone(),
        );
        let shell = Arc::clone(&self.services.shell);
        self.run(cx, move |progress| {
            let mut ids = HashMap::new();
            for path in &paths {
                if progress.cancelled() {
                    return Err("已取消".into());
                }
                if let Some(id) = shell.file_id(path) {
                    ids.insert(path.clone(), id);
                }
            }
            batch::preview(
                &root,
                &paths,
                &rule,
                tsv.as_deref().map(String::as_str),
                &edits,
            )
            .map(|preview| Output::Preview(preview, ids))
        });
    }
    fn write(&mut self, undo: bool, w: &mut Window, cx: &mut Context<Self>) {
        let steps = if undo {
            self.undo.clone()
        } else {
            let Some(preview) = &self.preview else { return };
            match preview.steps() {
                Ok(steps) => steps,
                Err(e) => {
                    self.message = e;
                    cx.notify();
                    return;
                }
            }
        };
        let env = JobEnv::outside_pane(&self.services, Explorer::owner_from(w), cx);
        let mut ids = self.ids.clone();
        let shell = Arc::clone(&self.services.shell);
        self.activity = Activity::Writing;
        self.run(cx, move |_| {
            let reverse = batch::execute(&steps, |from, to| {
                if let Some(&expected) = ids.get(from)
                    && shell.file_id(from) != Some(expected)
                {
                    return Err("源项目已被替换，请重新检查选区".into());
                }
                match std::fs::symlink_metadata(to) {
                    Ok(_) => return Err("目标已存在，停止改名".into()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.to_string()),
                }
                let new_name = to
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or("目标名称无效")?
                    .to_owned();
                match env
                    .rename(
                        &FileOp::Rename {
                            path: from.to_owned(),
                            new_name,
                        },
                        false,
                    )
                    .result
                {
                    Ok(OpOutcome::Done) => {
                        if let Some(id) = ids.remove(from) {
                            ids.insert(to.to_owned(), id);
                        }
                        Ok(())
                    }
                    Ok(OpOutcome::Cancelled) => Err("已取消".into()),
                    Err(e) => Err(e.to_string()),
                }
            })?;
            Ok(Output::Written(if undo { vec![] } else { reverse }, ids))
        });
    }
    fn preset(&mut self, save_it: bool, cx: &mut Context<Self>) {
        let key = self.value(4, cx);
        let mut presets = SettingsStore::global(cx)
            .read(cx)
            .settings
            .other
            .get(PRESETS)
            .cloned()
            .unwrap_or_else(|| json!({}));
        if key.trim().is_empty() {
            self.message = "请输入预设名称".into();
        } else if save_it {
            let values: Vec<_> = (0..4).map(|i| self.value(i, cx)).collect();
            presets[&key] = json!((self.mode, self.ext, values));
            save(PRESETS.into(), presets, cx);
            self.message = format!("已保存规则 · {key}");
        } else if let Some(value) = presets.get(&key) {
            match serde_json::from_value::<(usize, bool, [String; 4])>(value.clone()) {
                Ok((mode, ext, values)) => {
                    self.invalidate();
                    self.mode = mode;
                    self.ext = ext;
                    self.edits.clear();
                    self.tsv = None;
                    self.editing = None;
                    for (i, v) in values.into_iter().enumerate() {
                        self.set(i, v, cx);
                    }
                }
                Err(e) => self.message = e.to_string(),
            }
        } else {
            self.message = "找不到该预设".into();
        }
        cx.notify();
    }
    fn pin_controls(&self, cx: &mut Context<Self>) -> Div {
        let pinned = pins(&self.pin_key, cx);
        let mut body = div().flex().flex_col().gap_2().child(format!(
            "{}  ·  在设置中创建命令，按固定顺序显示。",
            self.pin_key
                .strip_prefix("workbench.pins.")
                .unwrap_or("未命名工作区")
        ));
        let store = SettingsStore::global(cx);
        for command in &store.read(cx).settings.commands {
            let id = command.key();
            let text = if pinned.iter().any(|s| s == id) {
                "取消固定"
            } else {
                "固定"
            };
            body = body.child(
                row()
                    .id(id)
                    .child(button(text, cx, move |this, _, cx| {
                        let mut ids = pins(&this.pin_key, cx);
                        if ids.iter().any(|s| s == id) {
                            ids.retain(|s| s != id);
                        } else {
                            ids.push(id.to_owned());
                        }
                        save(this.pin_key.clone(), json!(ids), cx);
                        cx.notify();
                    }))
                    .child(command.name.clone()),
            );
        }
        body
    }
    fn rename_controls(&self, w: &Window, cx: &mut Context<Self>) -> Div {
        let mut body = div().flex().flex_col().gap_2().child(format!(
            "{}  ·  已选 {} 项  ·  逐行修正优先于 TSV 和规则",
            self.root.display(),
            self.paths.len()
        ));
        if !self.undo.is_empty() {
            return body.child(button("撤销本批改名", cx, |s, w, cx| {
                s.write(true, w, cx);
            }));
        }
        let mut modes = row();
        for (i, label) in ["模板", "普通替换", "正则替换", "小写", "大写", "首字母大写"]
            .iter()
            .enumerate()
        {
            modes = modes.child(button(
                mark(self.mode == i && self.tsv.is_none(), label),
                cx,
                move |s, _, cx| {
                    s.invalidate();
                    s.tsv = None;
                    s.mode = i;
                    cx.notify();
                },
            ));
        }
        body = body.child(
            modes.child(button(mark(self.ext, "含扩展名"), cx, |s, _, cx| {
                s.invalidate();
                s.ext = !s.ext;
                cx.notify();
            })),
        );
        let input = |i| field(&self.inputs[i], w, cx).flex_1().min_w_0();
        if self.tsv.is_some() {
            body = body.child(
                "当前使用剪贴板 TSV · 原相对路径 + Tab + 新文件名（含扩展名）。选择上方规则退出。",
            );
        } else if self.mode == 0 {
            body = body
                .child(
                    row()
                        .child(input(0))
                        .child("起始")
                        .child(field(&self.inputs[2], w, cx).w(px(90.)))
                        .child("步长")
                        .child(field(&self.inputs[3], w, cx).w(px(90.))),
                )
                .child("{name}  {name:2:3}  {parent}  {n:03}  {date}  {created}  {today}  {ext}");
        } else if self.mode < 3 {
            body = body.child(row().child(input(0)).child("→").child(input(1)));
        }
        let mut actions = row()
            .child(input(4))
            .child(button("保存规则", cx, |s, _, cx| s.preset(true, cx)))
            .child(button("载入", cx, |s, _, cx| s.preset(false, cx)))
            .child(button("粘贴 TSV", cx, |s, _, cx| {
                if let Some(tsv) = cx.read_from_clipboard().and_then(|clip| clip.text()) {
                    s.tsv = Some(Arc::new(tsv));
                    s.preview(cx);
                } else {
                    s.message = "剪贴板中没有文本".into();
                    cx.notify();
                }
            }))
            .child(button("预览", cx, |s, _, cx| s.preview(cx)));
        if !self.edits.is_empty() {
            actions = actions.child(button("清空修正", cx, |s, _, cx| {
                s.edits.clear();
                s.editing = None;
                s.preview(cx);
            }));
        }
        if self.preview.is_some() && self.editing.is_none() {
            actions = actions.child(button("执行改名", cx, |s, w, cx| s.write(false, w, cx)));
        }
        body = body.child(actions);
        if let Some(path) = &self.editing {
            body = body.child(
                row()
                    .child(
                        path.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                    )
                    .child(input(5))
                    .child(button("应用修正", cx, |s, _, cx| {
                        if let Some(path) = s.editing.take() {
                            s.edits.insert(path, s.value(5, cx));
                            s.preview(cx);
                        }
                    }))
                    .child(button("取消修正", cx, |s, _, cx| {
                        s.editing = None;
                        cx.notify();
                    })),
            );
        }
        body
    }
    fn compare_controls(&self, w: &Window, cx: &mut Context<Self>) -> Div {
        let input = |i| field(&self.inputs[i], w, cx).flex_1().min_w_0();
        let mut body = div().flex().flex_col().gap_2().child(
            row()
                .child("左")
                .child(input(0))
                .child("右")
                .child(input(1))
                .child(button("比较", cx, |s, _, cx| s.compare(cx))),
        );
        if self.tool == Tool::Plan {
            let mut n = 0;
            let mut dirs = 0;
            let mut size = 0;
            for change in &self.changes {
                if change.dir != Direction::Skip {
                    if change.directory {
                        dirs += 1;
                    } else {
                        n += 1;
                    }
                    size += change.bytes();
                }
            }
            body = body.child(row().child(input(2)).child(input(3))).child(
                row()
                    .child(button(
                        mark(self.recursive, "含子目录"),
                        cx,
                        |s, _, cx| {
                            s.recursive = !s.recursive;
                            s.invalidate();
                            cx.notify();
                        },
                    ))
                    .child(button(
                        mark(self.content, "按内容核对"),
                        cx,
                        |s, _, cx| {
                            s.content = !s.content;
                            s.invalidate();
                            cx.notify();
                        },
                    ))
                    .child(format!(
                        "只读计划  ·  {} 个文件，{dirs} 个目录  ·  {} 字节  ·  点击箭头切换方向",
                        n, size
                    )),
            );
        } else {
            let mut nav = row().child(format!("第 {} 页", self.page_no + 1));
            if self.page_no > 0 {
                nav = nav.child(button("上一页", cx, |s, _, cx| {
                    s.page_no -= 1;
                    s.compare(cx);
                }));
            }
            if let Some(page) = &self.page {
                if page.more {
                    nav = nav.child(button("下一页", cx, |s, _, cx| {
                        s.page_no += 1;
                        s.compare(cx);
                    }));
                }
                let count = page.diff.hunks.len();
                if count > 0 {
                    for (label, step) in [("上一处", count - 1), ("下一处", 1)] {
                        nav = nav.child(button(label, cx, move |s, _, cx| {
                            if let Some(page) = &s.page {
                                s.hunk = (s.hunk + step) % count;
                                s.scroll
                                    .scroll_to_item(page.diff.hunks[s.hunk], ScrollStrategy::Top);
                                cx.notify();
                            }
                        }));
                    }
                }
                nav = nav.child(format!(
                    "{} / {} · −{} +{} · {}  ↔  {}",
                    (self.hunk + 1).min(count),
                    count,
                    page.diff.removed,
                    page.diff.added,
                    page.labels[0],
                    page.labels[1]
                ));
                if page.more || page.offset > 0 || page.diff.coarse {
                    body = body.child("大文件或密集差异按块显示，跨页插入可能导致对齐偏移。");
                }
            }
            body = body.child(nav);
        }
        body
    }

    fn text_cells(page: &text::Page, i: usize) -> Vec<AnyElement> {
        let mut cells = Vec::with_capacity(2);
        let r = page.diff.rows[i];
        let lines = [r.left, r.right];
        let visible: [String; 2] = std::array::from_fn(|j| {
            lines[j].map_or_else(String::new, |idx| {
                let s = &page.lines[j][idx as usize];
                let body = s
                    .strip_suffix("\r\n")
                    .or_else(|| s.strip_suffix('\n'))
                    .unwrap_or(s);
                let end = if s.ends_with("\r\n") {
                    " ⟨CRLF⟩"
                } else if s.ends_with('\n') {
                    " ⟨LF⟩"
                } else {
                    " ⟨EOF⟩"
                };
                body.replace('\u{feff}', "⟨BOM⟩").replace('\t', "    ") + end
            })
        });
        let (a, b) = filediff::changed_span(&visible[0], &visible[1]);
        for (j, span) in [a, b].into_iter().enumerate() {
            let mut cell = row()
                .id(("side", j))
                .flex_1()
                .overflow_x_scroll()
                .font_family(theme::mono_font());
            if let Some(idx) = lines[j] {
                let s = &visible[j];
                let mut code = div().flex().flex_none().whitespace_nowrap();
                code = code.child(s[..span.start].to_owned());
                if !span.is_empty() {
                    code = code.child(
                        div()
                            .bg(if j == 0 {
                                theme::danger_wash(true)
                            } else {
                                theme::selection()
                            })
                            .child(s[span.clone()].to_owned()),
                    );
                }
                cell = cell
                    .child(
                        div()
                            .text_color(theme::text_muted())
                            .child((page.offset + idx as usize + 1).to_string()),
                    )
                    .child(code.child(s[span.end..].to_owned()));
            }
            cells.push(cell.into_any_element());
        }
        cells
    }
    fn item(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let mut line = row()
            .id(i)
            .h(px(34.))
            .w_full()
            .border_b_1()
            .border_color(theme::line())
            .overflow_hidden();
        if let Some(page) = &self.page {
            line = line.children(Self::text_cells(page, i));
        } else if let Some(preview) = &self.preview {
            if let Some(r) = preview.rows.get(i) {
                let path = r.path.clone();
                let name = r.new_name.clone();
                line = line
                    .child(button("修正", cx, move |s, _, cx| {
                        s.editing = Some(path.clone());
                        s.set(5, name.clone(), cx);
                        cx.notify();
                    }))
                    .child(
                        div().flex_1().truncate().child(
                            r.path
                                .strip_prefix(&self.root)
                                .unwrap_or(&r.path)
                                .display()
                                .to_string(),
                        ),
                    )
                    .child("→")
                    .child(div().flex_1().truncate().child(r.new_name.clone()))
                    .child(div().text_color(theme::danger()).child(r.problem.clone()));
            } else {
                line = line.child(preview.notes[i - preview.rows.len()].clone());
            }
        } else {
            let c = &self.changes[i];
            let label = match c.state {
                State::Left => "仅左",
                State::Right => "仅右",
                State::NewLeft => "左新",
                State::NewRight => "右新",
                State::Conflict => "冲突",
                State::Type => "类型不同",
                State::Link => "链接或特殊项",
                State::Unreadable => "无法读取",
            };
            let direction = match c.dir {
                Direction::Skip => "跳过",
                Direction::ToRight => "左 → 右",
                Direction::ToLeft => "右 → 左",
            };
            line = line
                .child(button(direction, cx, move |s, _, cx| {
                    use Direction::{Skip, ToLeft, ToRight};
                    let c = &mut s.changes[i];
                    c.dir = match c.dir {
                        Skip if c.allows(ToRight) => ToRight,
                        Skip | ToRight if c.allows(ToLeft) => ToLeft,
                        _ => Skip,
                    };
                    cx.notify();
                }))
                .child(label)
                .child(div().flex_1().truncate().child(format!(
                    "{}  {}",
                    c.names[0].display(),
                    c.detail
                )))
                .child(format!("{} B", c.bytes()));
            if c.pair {
                line = line.child(button("文本差异", cx, move |s, _, cx| {
                    let pair = s.pair(cx);
                    Self::open(
                        Tool::Diff,
                        s.services.clone(),
                        s.pin_key.clone(),
                        s.root.clone(),
                        vec![],
                        std::array::from_fn(|j| pair[j].join(&s.changes[i].names[j])),
                        cx,
                    );
                }));
            }
        }
        line.into_any_element()
    }
}
fn mark(on: bool, s: &str) -> String {
    if on { format!("✓ {s}") } else { s.to_owned() }
}
impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .ui_font()
            .text_size(theme::fs_13())
            .text_color(theme::text())
            .bg(theme::paper());
        if self.activity != Activity::Idle {
            let mut info = row().child(if self.activity == Activity::Writing {
                "执行改名中，请等待操作结束".into()
            } else {
                format!(
                    "处理中 · 已检查 {} 项",
                    self.progress.seen.load(Ordering::Relaxed)
                )
            });
            if self.tool == Tool::Plan {
                info = info.child(button(
                    if self.progress.paused.load(Ordering::Relaxed) {
                        "继续"
                    } else {
                        "暂停"
                    },
                    cx,
                    |s, _, cx| {
                        s.progress.paused.fetch_xor(true, Ordering::Relaxed);
                        cx.notify();
                    },
                ));
            }
            if matches!(self.tool, Tool::Plan | Tool::Diff) {
                info = info.child(button("取消", cx, |s, _, _| s.progress.cancel()));
            }
            return body.child(info);
        }
        body = body.child(match self.tool {
            Tool::Pins => div()
                .id("pins")
                .overflow_y_scroll()
                .child(self.pin_controls(cx))
                .into_any_element(),
            Tool::Rename => self.rename_controls(w, cx).into_any_element(),
            _ => self.compare_controls(w, cx).into_any_element(),
        });
        if !self.message.is_empty() {
            body = body.child(
                div()
                    .id("status")
                    .max_h(px(100.))
                    .overflow_y_scroll()
                    .child(self.message.clone()),
            );
        }
        let count = self.page.as_ref().map_or_else(
            || {
                self.preview
                    .as_ref()
                    .map_or(self.changes.len(), |p| p.rows.len() + p.notes.len())
            },
            |page| page.diff.rows.len(),
        );
        if count > 0 {
            body = body.child(
                uniform_list(
                    "workbench-results",
                    count,
                    cx.processor(|s, range: std::ops::Range<usize>, _, cx| {
                        range.map(|i| s.item(i, cx)).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .flex_1()
                .min_h_0(),
            );
        }
        body
    }
}
