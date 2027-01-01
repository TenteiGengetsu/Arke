// SPDX-License-Identifier: AGPL-3.0-only
//! On-demand tools. Only pinned command IDs live in the pane.
mod forms;
mod view;
use super::{TooltipBelowExt as _, Workspace};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::components::{Button, ButtonVariant, Checkbox, IconButton, Segmented, segment};
use crate::keynav::KeyStop as _;
use crate::{
    components::field,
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
use gpui::{FocusHandle, KeyBinding, Subscription, WeakEntity};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use view::{action, column, hint};

gpui::actions!(
    workbench,
    [CloseTool, EscapeTool, NextToolControl, PrevToolControl]
);
pub(crate) fn bind_keys(cx: &mut App) {
    let scope = Some("Workbench");
    cx.bind_keys([
        KeyBinding::new("escape", EscapeTool, scope),
        KeyBinding::new("ctrl-w", CloseTool, scope),
        KeyBinding::new("tab", NextToolControl, scope),
        KeyBinding::new("shift-tab", PrevToolControl, scope),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Tool {
    Plan,
    Diff,
    Rename,
    Pins,
}
impl Tool {
    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::Plan => "目录比较 · 同步预览",
            Self::Diff => "文本差异",
            Self::Rename => "高级改名",
            Self::Pins => "工作区命令",
        }
    }
}
const DIRECTION_W: f32 = 76.;
const STATE_W: f32 = 94.;
const SIZE_W: f32 = 106.;
const ACTION_W: f32 = 88.;
const EDIT_W: f32 = 60.;
fn plan_slot(width: f32) -> Div {
    div()
        .flex()
        .items_center()
        .flex_none()
        .w(theme::scaled_px(width))
}
fn row() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::s_8())
        .min_w_0()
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
    pub(super) fn command_pins(&self, cx: &mut App) -> Vec<&'static str> {
        let settings = &SettingsStore::global(cx).read(cx).settings;
        if settings.commands.is_empty() {
            return Vec::new();
        }
        let Some(ids) = settings
            .other
            .get(&self.pin_key(cx))
            .and_then(Value::as_array)
        else {
            return Vec::new();
        };
        ids.iter()
            .filter_map(Value::as_str)
            .filter_map(|id| crate::custom_commands::find(&settings.commands, id))
            .map(crate::custom_commands::CustomCommand::key)
            .collect()
    }

    pub(super) fn open_active_tool(&self, tool: Tool, window: &Window, cx: &mut Context<Self>) {
        let view = self.active_view();
        let targets = if matches!(tool, Tool::Pins) {
            Vec::new()
        } else {
            view.read(cx).menu_targets()
        };
        self.open_tool(tool, view, &targets, window, cx);
    }

    pub(super) fn open_tool(
        &self,
        tool: Tool,
        view: &Entity<Explorer>,
        targets: &[(PathBuf, bool)],
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let root = view.read(cx).current_path().map_or_default(Path::to_owned);
        let mut pair = [PathBuf::new(), PathBuf::new()];
        let mut paths = Vec::new();
        match (tool, targets) {
            (Tool::Diff, [(left, false), (right, false)])
            | (Tool::Plan, [(left, true), (right, true)]) => pair = [left.clone(), right.clone()],
            (Tool::Plan | Tool::Diff, _) => {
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
                if !self.shown().is_two()
                    && let [(folder, true)] = targets
                    && tool == Tool::Plan
                {
                    pair[0].clone_from(folder);
                }
            }
            (Tool::Rename, _) => paths.extend(targets.iter().map(|(p, _)| p.clone())),
            (Tool::Pins, _) => {}
        }
        Panel::open(
            Opening {
                tool,
                services: self.services.clone(),
                pin_key: self.pin_key(cx),
                root,
                paths,
                pair,
                workspace: cx.weak_entity(),
                owner: window.window_handle(),
            },
            window,
            cx,
        );
    }
}

struct Opening {
    tool: Tool,
    services: Services,
    pin_key: String,
    root: PathBuf,
    paths: Vec<PathBuf>,
    pair: [PathBuf; 2],
    workspace: WeakEntity<Workspace>,
    owner: gpui::AnyWindowHandle,
}

#[derive(Default)]
struct Summary {
    files: usize,
    dirs: usize,
    bytes: u128,
}

impl Summary {
    fn add(&mut self, c: &scan::Difference) {
        if c.dir != Direction::Skip {
            self.files += usize::from(!c.directory);
            self.dirs += usize::from(c.directory);
            self.bytes += u128::from(c.bytes());
        }
    }
    fn cycle(&mut self, c: &mut scan::Difference) {
        use Direction::{Skip, ToLeft, ToRight};
        if c.dir != Skip {
            self.files -= usize::from(!c.directory);
            self.dirs -= usize::from(c.directory);
            self.bytes -= u128::from(c.bytes());
        }
        c.dir = match c.dir {
            Skip if c.allows(ToRight) => ToRight,
            Skip | ToRight if c.allows(ToLeft) => ToLeft,
            _ => Skip,
        };
        self.add(c);
    }
}

const PRESETS: &str = "workbench.rename.presets";
#[derive(PartialEq, Eq)]
enum Activity {
    Idle,
    Reading,
    Writing,
}
enum Outcome {
    Empty,
    Cancelled,
    Failed,
    Plan(Summary),
    Renamable,
}

// Release driver buffers once after a burst of tool windows.
// Reopening a tool cancels the pending request. No list or window is retained.
#[cfg(windows)]
struct PendingRelease {
    _task: gpui::Task<()>,
}
#[cfg(windows)]
impl gpui::Global for PendingRelease {}

#[cfg(windows)]
fn release_after_close(cx: &mut App) {
    cx.defer(|cx| {
        if cx.windows().iter().any(|w| w.downcast::<Panel>().is_some()) {
            return;
        }
        let delay = cx.background_executor().timer(Duration::from_secs(2));
        let task = cx.background_spawn(async move {
            delay.await;
            gpui_windows::trim_unused_gpu_buffers();
        });
        cx.set_global(PendingRelease { _task: task });
    });
}

struct Panel {
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
    workspace: WeakEntity<Workspace>,
    owner: gpui::AnyWindowHandle,
    outcome: Outcome,
    title_count: Option<usize>,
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
    Plan(Vec<scan::Difference>, Summary),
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
    fn open(open: Opening, source: &Window, cx: &mut App) {
        let Opening {
            tool,
            services,
            pin_key,
            root,
            paths,
            pair,
            workspace,
            owner,
        } = open;
        #[cfg(windows)]
        if cx.has_global::<PendingRelease>() {
            cx.remove_global::<PendingRelease>();
        }
        let display = source.display(cx);
        let display_id = display.as_ref().map(|d| d.id());
        let mut extent = match tool {
            Tool::Pins => size(theme::scaled_px(660.), theme::scaled_px(480.)),
            _ => size(theme::scaled_px(1000.), theme::scaled_px(640.)),
        };
        if let Some(screen) = display {
            let room = screen.bounds().size;
            extent.width = extent.width.min(room.width - px(36.));
            extent.height = extent.height.min(room.height - px(80.));
        }
        let bounds = Bounds::centered(display_id, extent, cx);
        let result = cx.open_window(
            WindowOptions {
                display_id,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(tool.title().into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                window_decorations: Some(crate::chrome::DECORATIONS),
                focus: true,
                app_id: crate::app_windows::window_app_id(),
                window_min_size: Some(size(
                    theme::scaled_px(570.).min(extent.width),
                    theme::scaled_px(390.).min(extent.height),
                )),
                window_background: if theme::mica() {
                    gpui::WindowBackgroundAppearance::MicaBackdrop
                } else {
                    gpui::WindowBackgroundAppearance::Opaque
                },
                ..Default::default()
            },
            move |window, cx| {
                if let Some(hwnd) = crate::shell::window_ref(window) {
                    crate::platform::sys::label_app_window(hwnd);
                }
                crate::workspace::apply_theme(window, cx);
                cx.new(|cx: &mut Context<Self>| {
                    let focus = cx.focus_handle();
                    window.focus(&focus, cx);
                    let store = SettingsStore::global(cx);
                    let subscriptions = vec![
                        #[cfg(windows)]
                        cx.on_release(|_, cx| release_after_close(cx)),
                        cx.observe_window_appearance(window, |_, w, cx| {
                            crate::workspace::apply_theme(w, cx);
                            w.refresh();
                        }),
                        cx.observe_in(&store, window, |_, _, w, cx| {
                            crate::workspace::apply_theme(w, cx);
                            cx.notify();
                        }),
                        cx.observe_window_activation(window, |_, _, cx| cx.notify()),
                    ];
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
                            let input = cx.new(|cx| TextInput::new(hint, cx).key_stop());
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
                        _subscriptions: subscriptions,
                        focus,
                        workspace,
                        owner,
                        outcome: Outcome::Empty,
                        title_count: None,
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
        self.outcome = Outcome::Empty;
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
    fn report_progress(&self, cx: &mut Context<Self>) {
        if self.tool == Tool::Plan {
            let token = Arc::clone(&self.progress);
            cx.spawn(async move |weak, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(180))
                        .await;
                    if !weak
                        .update(cx, |this, cx| {
                            if this.activity == Activity::Idle
                                || !Arc::ptr_eq(&this.progress, &token)
                            {
                                return false;
                            }
                            if !token.paused.load(Ordering::Relaxed) {
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            })
            .detach();
        }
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
        self.report_progress(cx);
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.activity = Activity::Idle;
                cx.notify();
                if this.revision != rev {
                    return;
                }
                match result {
                    Ok(Output::Plan(changes, summary)) => {
                        this.message = format!(
                            "已检查 {} 项，差异或跳过 {} 项",
                            this.progress.seen.load(Ordering::Relaxed),
                            changes.len()
                        );
                        this.outcome = Outcome::Plan(summary);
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
                        if preview.notes.is_empty()
                            && preview.rows.iter().all(|r| r.problem.is_empty())
                            && preview.rows.iter().any(|r| {
                                r.path
                                    .file_name()
                                    .is_some_and(|n| n != std::ffi::OsStr::new(&r.new_name))
                            })
                        {
                            this.outcome = Outcome::Renamable;
                        }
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
                        this.outcome = Outcome::Empty;
                        this.preview = None;
                    }
                    Err(e) => {
                        this.outcome = if this.progress.stop.load(Ordering::Relaxed) {
                            Outcome::Cancelled
                        } else {
                            Outcome::Failed
                        };
                        this.preview = None;
                        this.message = e;
                    }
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
            self.invalidate();
            self.run(cx, move |p| {
                let changes = scan::scan(&pair, &opts, p)?;
                let mut summary = Summary::default();
                for change in &changes {
                    summary.add(change);
                }
                Ok(Output::Plan(changes, summary))
            });
        } else {
            let shell = Arc::clone(&self.services.shell);
            let page = self.page_no;
            self.page = None;
            self.outcome = Outcome::Empty;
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
        // Writing removes the form and the focused action. Keep the dialog's key context.
        w.focus(&self.focus, cx);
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
                .h_full()
                .when(j == 1, |d| {
                    d.border_l_1()
                        .border_color(theme::line_strong())
                        .pl(theme::s_8())
                })
                .when(lines[j].is_none(), |d| d.bg(theme::line()))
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
                                theme::text_selection()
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
    fn change_label(change: &scan::Difference) -> &'static str {
        match change.state {
            State::Left => "仅左",
            State::Right => "仅右",
            State::NewLeft => "左新",
            State::NewRight => "右新",
            State::Conflict => "冲突",
            State::Type => "类型不同",
            State::Link => "链接或特殊项",
            State::Unreadable => "无法读取",
        }
    }

    fn change_row(
        &self,
        line: gpui::Stateful<Div>,
        i: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let c = &self.changes[i];
        let label = Self::change_label(c);
        let direction = match c.dir {
            Direction::Skip => "跳过",
            Direction::ToRight => "左 → 右",
            Direction::ToLeft => "右 → 左",
        };
        let detail = format!("{}  {}", c.names[0].display(), c.detail);
        let alert = matches!(c.state, State::Conflict | State::Type | State::Unreadable);
        let line = line
            .child(plan_slot(DIRECTION_W).child(action(
                "direction",
                direction,
                ButtonVariant::Standard,
                c.allows(Direction::ToRight) || c.allows(Direction::ToLeft),
                cx,
                move |s, _, cx| {
                    if let Outcome::Plan(summary) = &mut s.outcome
                        && let Some(change) = s.changes.get_mut(i)
                    {
                        summary.cycle(change);
                        cx.notify();
                    }
                },
            )))
            .child(
                plan_slot(STATE_W).child(
                    div()
                        .rounded(theme::s_4())
                        .px(theme::s_4())
                        .bg(if alert {
                            theme::danger_wash(false)
                        } else {
                            theme::signal_tint()
                        })
                        .child(label),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(detail.clone())
                    .id("change-path")
                    .tooltip_below(detail),
            )
            .child(plan_slot(SIZE_W).justify_end().child(
                if c.dir == Direction::Skip || c.directory {
                    "—".to_owned()
                } else {
                    format!("{} B", c.bytes())
                },
            ));
        let mut actions = plan_slot(ACTION_W).justify_end();
        if c.pair {
            actions = actions.child(action(
                "diff",
                "文本差异",
                ButtonVariant::Standard,
                true,
                cx,
                move |s, w, cx| {
                    let Some(change) = s.changes.get(i).filter(|c| c.pair) else {
                        return;
                    };
                    let pair = s.pair(cx);
                    Self::open(
                        Opening {
                            tool: Tool::Diff,
                            services: s.services.clone(),
                            pin_key: s.pin_key.clone(),
                            root: s.root.clone(),
                            paths: vec![],
                            workspace: s.workspace.clone(),
                            owner: s.owner,
                            pair: std::array::from_fn(|j| pair[j].join(&change.names[j])),
                        },
                        w,
                        cx,
                    );
                },
            ));
        }
        line.child(actions)
    }

    fn item(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let mut line = row()
            .id(i)
            .h(theme::h_ctl_sm() + theme::s_8())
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
                    .child(plan_slot(EDIT_W).child(action(
                        "edit",
                        "修正",
                        ButtonVariant::Standard,
                        true,
                        cx,
                        move |s, _, cx| {
                            s.editing = Some(path.clone());
                            s.set(5, name.clone(), cx);
                            cx.notify();
                        },
                    )))
                    .child(
                        div().flex_1().truncate().child(
                            r.path
                                .strip_prefix(&self.root)
                                .unwrap_or(&r.path)
                                .display()
                                .to_string(),
                        ),
                    )
                    .child(
                        row()
                            .flex_1()
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .id("rename-target")
                                    .tooltip_below(r.new_name.clone())
                                    .child(r.new_name.clone()),
                            )
                            .when(!r.problem.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex_1()
                                        .truncate()
                                        .text_color(theme::danger())
                                        .id("rename-conflict")
                                        .tooltip_below(r.problem.clone())
                                        .child(r.problem.clone()),
                                )
                            }),
                    );
            } else {
                line = line.child(preview.notes[i - preview.rows.len()].clone());
            }
        } else {
            line = self.change_row(line, i, cx);
        }
        line.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workbench_plan_uses_the_selected_source_size_without_recounting() {
        let mut summary = Summary::default();
        let mut file = scan::Difference {
            names: ["a.txt".into(), "a.txt".into()],
            sizes: [20, 45],
            state: State::Conflict,
            detail: String::new(),
            dir: Direction::Skip,
            pair: true,
            directory: false,
        };
        for (expected, files, bytes) in [
            (Direction::ToRight, 1, 20),
            (Direction::ToLeft, 1, 45),
            (Direction::Skip, 0, 0),
        ] {
            summary.cycle(&mut file);
            assert_eq!(
                (file.dir, summary.files, summary.bytes),
                (expected, files, bytes)
            );
        }
        let mut dir = scan::Difference {
            state: State::Right,
            sizes: [0; 2],
            directory: true,
            pair: false,
            ..file
        };
        summary.cycle(&mut dir);
        assert_eq!(
            (dir.dir, summary.dirs, summary.bytes),
            (Direction::ToLeft, 1, 0)
        );
        summary.cycle(&mut dir);
        assert_eq!((dir.dir, summary.dirs), (Direction::Skip, 0));
    }
}
