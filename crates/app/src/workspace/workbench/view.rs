// SPDX-License-Identifier: AGPL-3.0-only
//! Common window frame and controls for the four tools.
use super::*;
use crate::chrome::ChromeExt as _;
use crate::workspace::TooltipBelowExt as _;
use gpui::{ClickEvent, WindowControlArea, svg};

pub(super) fn column() -> Div {
    div().flex().flex_col().gap(theme::s_8()).min_w_0()
}

pub(super) fn action(
    id: &'static str,
    label: &'static str,
    variant: ButtonVariant,
    enabled: bool,
    cx: &Context<Panel>,
    f: impl Fn(&mut Panel, &mut Window, &mut Context<Panel>) + 'static,
) -> Button {
    Button::new(id, label)
        .variant(variant)
        .disabled(!enabled)
        .key_stop()
        .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| f(this, w, cx)))
}

pub(super) fn hint(text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .text_size(theme::fs_13())
        .text_color(theme::text_muted())
        .child(text.into())
}

impl Tool {
    const fn icon(self) -> Icon {
        match self {
            Self::Plan => Icon::Compare,
            Self::Diff => Icon::ViewList,
            Self::Rename => Icon::Rename,
            Self::Pins => Icon::Pin,
        }
    }
}

impl Panel {
    // Expose the result in the task switcher without leaking either input path.
    fn sync_result_title(&mut self, window: &mut Window) {
        let count = match self.tool {
            Tool::Plan if matches!(self.outcome, Outcome::Plan(_)) => Some(self.changes.len()),
            Tool::Diff => self.page.as_ref().map(|p| p.diff.hunks.len()),
            Tool::Rename => self.preview.as_ref().map(|p| p.rows.len()),
            _ => None,
        };
        if count != self.title_count {
            let title = self.tool.title();
            if let Some(n) = count {
                let unit = match self.tool {
                    Tool::Rename => "项预览",
                    Tool::Diff => "处差异",
                    _ => "项结果",
                };
                window.set_window_title(&format!("{title} · {n} {unit}"));
            } else {
                window.set_window_title(title);
            }
            self.title_count = count;
        }
    }

    fn title_bar(&self, window: &Window) -> Div {
        row()
            .h(theme::scaled_px(44.))
            .child(
                row()
                    .id("workbench-title")
                    .caption_area(WindowControlArea::Drag)
                    .flex_1()
                    .h_full()
                    .px(theme::s_16())
                    .text_color(if window.is_window_active() {
                        theme::text()
                    } else {
                        theme::text_muted()
                    })
                    .child(
                        svg()
                            .path(self.tool.icon().path())
                            .size(theme::icon())
                            .flex_none()
                            .text_color(theme::text_muted()),
                    )
                    .child(self.tool.title())
                    .when(self.tool == Tool::Plan, |d| d.child(hint("只读"))),
            )
            .child(
                div()
                    .pr(theme::s_8())
                    .child(crate::explorer::caption_buttons(window)),
            )
    }

    pub(super) fn toggle(
        id: &'static str,
        label: &'static str,
        on: bool,
        cx: &Context<Self>,
        f: fn(&mut Self, bool),
    ) -> Checkbox {
        let panel = cx.weak_entity();
        Checkbox::new(id, label, on)
            .key_stop()
            .on_toggle(move |on, _, cx| {
                let _ = panel.update(cx, |s, cx| {
                    f(s, on);
                    s.invalidate();
                    cx.notify();
                });
            })
    }

    pub(super) fn path_field(&self, i: usize, w: &Window, cx: &mut Context<Self>) -> Div {
        let dir = self.tool == Tool::Plan;
        let label = match (dir, i) {
            (true, 0) => "左侧目录",
            (true, _) => "右侧目录",
            (false, 0) => "左侧文件",
            (false, _) => "右侧文件",
        };
        let text = self.value(i, cx);
        column()
            .flex_1()
            .min_w(theme::scaled_px(190.))
            .child(hint(label))
            .child(
                row()
                    .child(
                        field(&self.inputs[i], w, cx)
                            .flex_1()
                            .min_w_0()
                            .id(("path", i))
                            .when(!text.is_empty(), |d| d.tooltip_below(text)),
                    )
                    .child(
                        IconButton::new(("browse", i), Icon::Folder, format!("浏览{label}"))
                            .key_stop()
                            .on_click(cx.listener(move |s, _, w, cx| {
                                let current = PathBuf::from(s.value(i, cx));
                                let request = crate::shell::PickRequest {
                                    folders: dir,
                                    title: format!("选择{label}"),
                                    folder: if dir {
                                        current.is_absolute().then_some(current)
                                    } else {
                                        current
                                            .parent()
                                            .filter(|d| d.is_absolute())
                                            .map(Path::to_path_buf)
                                    },
                                    ..Default::default()
                                };
                                crate::pick_file::pick_file(
                                    &s.services.shell,
                                    request,
                                    w,
                                    cx,
                                    move |s, path, cx| {
                                        s.invalidate();
                                        s.set(i, path.display().to_string(), cx);
                                        cx.notify();
                                    },
                                );
                            }))
                            .into_div()
                            .tooltip_below(format!("浏览{label}")),
                    ),
            )
    }

    pub(super) fn mode_switch(&self, cx: &mut Context<Self>) -> Div {
        let mut track = Segmented::new().flex_wrap();
        for (i, label) in ["模板", "普通替换", "正则替换", "小写", "大写", "首字母大写"]
            .into_iter()
            .enumerate()
        {
            let active = self.mode == i && self.tsv.is_none();
            let choice = div()
                .id(("rename-mode", i))
                .a11y(gpui::Role::Button, label)
                .aria_toggled(crate::a11y::toggled(active))
                .key_stop()
                .cursor_pointer()
                .h(theme::h_ctl_sm())
                .flex()
                .flex_none()
                .items_center()
                .px(theme::s_8())
                .child(label)
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.invalidate();
                    s.tsv = None;
                    s.mode = i;
                    cx.notify();
                }));
            track = track.child(segment(choice, active, theme::text_muted()));
        }
        track.into_div()
    }

    fn manage_commands(cx: &Context<Self>) -> Button {
        action(
            "manage-commands",
            "前往自定义命令设置",
            ButtonVariant::Standard,
            true,
            cx,
            |s, w, cx| {
                let parent = s.workspace.clone();
                let owner = s.owner;
                w.remove_window();
                cx.defer(move |cx| {
                    let _ = owner.update(cx, move |_, w, cx| {
                        w.activate_window();
                        let _ = parent.update(cx, |ws, cx| ws.open_settings_for_menu(w, cx));
                    });
                });
            },
        )
    }

    pub(super) fn pins_list(&self, cx: &mut Context<Self>) -> Div {
        let ids = pins(&self.pin_key, cx);
        let store = SettingsStore::global(cx);
        let commands = &store.read(cx).settings.commands;
        let scope = self
            .pin_key
            .strip_prefix("workbench.pins.")
            .unwrap_or("未命名工作区");
        let mut list = column().child(hint(format!(
            "{scope}  ·  固定后按选区和扩展名显示在工具栏"
        )));
        if commands.is_empty() {
            list = list.child(
                self.empty(
                    "还没有自定义命令",
                    "在设置中添加命令后，即可将它固定到这个工作区。",
                )
                .child(Self::manage_commands(cx)),
            );
            return list.h_full();
        }
        for command in commands {
            let id = command.key();
            let pinned = ids.iter().any(|s| s == id);
            let label = if pinned { "取消固定" } else { "固定" };
            let name = command.name.clone();
            let mut scope = Vec::new();
            if command.files {
                scope.push(if command.types.is_empty() {
                    "文件".to_owned()
                } else {
                    format!(".{}", command.types.join("  ."))
                });
            }
            if command.folders {
                scope.push("文件夹".into());
            }
            if command.background {
                scope.push("空白处".into());
            }
            let scope = if scope.is_empty() {
                "未设置触发条件".to_owned()
            } else {
                scope.join("  ·  ")
            };
            list = list.child(
                row()
                    .id(id)
                    .py(theme::s_8())
                    .border_b_1()
                    .border_color(theme::line())
                    .child(
                        svg()
                            .path(Icon::Terminal.path())
                            .size(theme::icon())
                            .text_color(theme::text_muted()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(name.clone())
                            .id("command-name")
                            .tooltip_below(name),
                    )
                    .child(
                        hint(scope.clone())
                            .flex_1()
                            .truncate()
                            .id("command-scope")
                            .tooltip_below(scope),
                    )
                    .child(action(
                        "pin",
                        label,
                        ButtonVariant::Standard,
                        true,
                        cx,
                        move |s, _, cx| {
                            let mut ids = pins(&s.pin_key, cx);
                            if ids.iter().any(|v| v == id) {
                                ids.retain(|v| v != id);
                            } else {
                                ids.push(id.to_owned());
                            }
                            save(s.pin_key.clone(), json!(ids), cx);
                            cx.notify();
                        },
                    )),
            );
        }
        list
    }

    fn empty(&self, title: &'static str, message: &'static str) -> Div {
        column()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .p(theme::s_16())
            .child(
                svg()
                    .path(self.tool.icon().path())
                    .size(theme::scaled_px(32.))
                    .text_color(theme::text_muted()),
            )
            .child(
                div()
                    .text_size(theme::fs_14())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(hint(message).text_center())
    }

    fn results(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.page.as_ref().map_or_else(
            || {
                self.preview
                    .as_ref()
                    .map_or(self.changes.len(), |p| p.rows.len() + p.notes.len())
            },
            |p| p.diff.rows.len(),
        );
        if self.activity != Activity::Idle {
            let (title, message) = if self.activity == Activity::Writing {
                ("正在改名", "请等待写入完成后再关闭窗口。")
            } else if self.progress.stop.load(Ordering::Relaxed) {
                ("正在取消", "正在结束本次任务。")
            } else if self.progress.paused.load(Ordering::Relaxed) {
                ("已暂停", "点击“继续”恢复比较，或取消本次扫描。")
            } else {
                ("正在处理", "完成后将在此显示结果。")
            };
            return self.empty(title, message).into_any_element();
        }
        if matches!(self.outcome, Outcome::Cancelled) {
            return self
                .empty("已取消", "可调整选项并重新比较。")
                .into_any_element();
        }
        if matches!(self.outcome, Outcome::Failed) {
            let tip = match self.tool {
                Tool::Rename if !self.undo.is_empty() => "请检查文件状态和下方的错误说明。",
                Tool::Rename => "请检查文件状态和规则，重新预览后再执行。",
                _ => "请检查路径和下方的错误说明，然后重试。",
            };
            return self.empty("操作未完成", tip).into_any_element();
        }
        if count == 0 {
            let (title, message) = match self.tool {
                Tool::Plan if matches!(self.outcome, Outcome::Plan(_)) => {
                    ("未发现差异", "当前规则下没有需要处理的项目。")
                }
                Tool::Plan => (
                    "比较两个目录",
                    "选择左右目录后点击“比较”。同步计划只供预览，不会修改文件。",
                ),
                Tool::Diff if self.page.is_some() => ("没有可显示的行", "当前页没有文本内容。"),
                Tool::Diff => (
                    "查看文本差异",
                    "选择两个文件，或在文件列表中选中两个文本文件后打开。",
                ),
                Tool::Rename if self.paths.is_empty() => (
                    "尚未选择项目",
                    "返回文件列表选中文件或文件夹，再打开“高级改名”。",
                ),
                Tool::Rename if !self.undo.is_empty() => {
                    ("改名完成", "关闭窗口前可以撤销本批改名。")
                }
                Tool::Rename => (
                    "预览新名称",
                    "选择规则或粘贴 TSV 映射，预览并检查冲突后再执行。",
                ),
                Tool::Pins => unreachable!(),
            };
            return self.empty(title, message).into_any_element();
        }
        let header = match self.tool {
            Tool::Plan => row()
                .child(plan_slot(DIRECTION_W).child(hint("同步方向")))
                .child(plan_slot(STATE_W).child(hint("状态")))
                .child(hint("项目").flex_1())
                .child(plan_slot(SIZE_W).justify_end().child(hint("源大小")))
                .child(plan_slot(ACTION_W).justify_end().child(hint("操作"))),
            Tool::Diff => row()
                .child(hint("左侧文件").flex_1())
                .child(hint("右侧文件").flex_1()),
            Tool::Rename => row()
                .child(plan_slot(EDIT_W).child(hint("操作")))
                .child(hint("原名称").flex_1())
                .child(hint("新名称与冲突").flex_1()),
            Tool::Pins => unreachable!(),
        };
        column()
            .flex_1()
            .min_h_0()
            .child(header)
            .child(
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
            )
            .into_any_element()
    }

    fn idle_actions(&self, cx: &mut Context<Self>) -> Div {
        use ButtonVariant::{Primary, Standard};
        let mut actions = row().flex_wrap().justify_end();
        match self.tool {
            Tool::Plan | Tool::Diff => {
                let ready = self.inputs[..2]
                    .iter()
                    .all(|v| !v.read(cx).text().is_empty());
                actions = actions.child(action(
                    "workbench-compare",
                    "比较",
                    Primary,
                    ready,
                    cx,
                    |s, _, cx| s.compare(cx),
                ));
            }
            Tool::Rename if !self.undo.is_empty() => {
                actions = actions.child(action(
                    "workbench-undo",
                    "撤销本批改名",
                    Standard,
                    true,
                    cx,
                    |s, w, cx| s.write(true, w, cx),
                ));
            }
            Tool::Rename if self.paths.is_empty() => {
                actions = actions.child(action(
                    "select-items",
                    "返回选择项目",
                    Primary,
                    true,
                    cx,
                    |_, w, _| w.remove_window(),
                ));
            }
            Tool::Rename => {
                let previewed = self.preview.is_some();
                actions = actions.child(action(
                    "workbench-preview",
                    "预览",
                    if previewed { Standard } else { Primary },
                    self.editing.is_none(),
                    cx,
                    |s, _, cx| s.preview(cx),
                ));
                if previewed {
                    actions = actions.child(action(
                        "workbench-apply",
                        "执行改名",
                        Primary,
                        matches!(self.outcome, Outcome::Renamable) && self.editing.is_none(),
                        cx,
                        |s, w, cx| s.write(false, w, cx),
                    ));
                }
            }
            Tool::Pins => {
                actions = actions.child(Self::manage_commands(cx));
            }
        }
        actions
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        use ButtonVariant::Standard;
        let busy = self.activity != Activity::Idle;
        let status = if self.activity == Activity::Writing {
            "正在写入，请保持窗口打开".to_owned()
        } else if busy && self.tool == Tool::Plan {
            format!("已检查 {} 项", self.progress.seen.load(Ordering::Relaxed))
        } else if let Outcome::Plan(summary) = &self.outcome {
            format!(
                "{}  ·  计划 {} 个文件，{} 个目录，{} 字节",
                self.message, summary.files, summary.dirs, summary.bytes
            )
        } else if self.tool == Tool::Diff && self.page.is_some() {
            if self.page.as_ref().is_some_and(|p| p.diff.hunks.is_empty()) {
                "本页内容相同"
            } else {
                "只读对照"
            }
            .to_owned()
        } else {
            self.message.clone()
        };
        let mut actions = row().flex_wrap().justify_end();
        if busy {
            if self.tool == Tool::Plan {
                let label = if self.progress.paused.load(Ordering::Relaxed) {
                    "继续"
                } else {
                    "暂停"
                };
                actions = actions.child(action(
                    "pause",
                    label,
                    Standard,
                    !self.progress.stop.load(Ordering::Relaxed),
                    cx,
                    |s, _, cx| {
                        s.progress.paused.fetch_xor(true, Ordering::Relaxed);
                        cx.notify();
                    },
                ));
            }
            if matches!(self.tool, Tool::Plan | Tool::Diff) {
                actions = actions.child(action(
                    "cancel",
                    "取消",
                    Standard,
                    !self.progress.stop.load(Ordering::Relaxed),
                    cx,
                    |s, _, cx| {
                        s.progress.cancel();
                        cx.notify();
                    },
                ));
            }
        } else {
            actions = self.idle_actions(cx);
        }
        row()
            .px(theme::s_16())
            .py(theme::s_12())
            .child(
                div()
                    .id("workbench-status")
                    .flex_1()
                    .min_w_0()
                    .max_h(theme::scaled_px(76.))
                    .overflow_y_scroll()
                    .a11y_live(gpui::Role::Status, status.clone())
                    .child(hint(status)),
            )
            .child(actions)
    }

    fn escape(&mut self, _: &EscapeTool, w: &mut Window, cx: &mut Context<Self>) {
        if self.activity == Activity::Writing {
            return;
        }
        if self.editing.take().is_some() {
            w.focus(&self.focus, cx);
            cx.notify();
        } else if !self.undo.is_empty() {
            self.message = "关闭后将无法撤销本批改名。确认关闭请按 Ctrl+W。".into();
            cx.notify();
        } else {
            w.remove_window();
        }
    }

    fn close(&mut self, _: &CloseTool, w: &mut Window, _: &mut Context<Self>) {
        if self.activity != Activity::Writing {
            w.remove_window();
        }
    }
}

impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_result_title(w);
        let title = self.title_bar(w);
        let pins_empty = self.tool == Tool::Pins
            && SettingsStore::global(cx)
                .read(cx)
                .settings
                .commands
                .is_empty();
        let controls =
            self.tool != Tool::Rename || (!self.paths.is_empty() && self.undo.is_empty());
        let mut body = column()
            .relative()
            .flex_1()
            .min_h_0()
            .mx(theme::s_8())
            .rounded(theme::r_paper())
            .overflow_hidden()
            .bg(theme::paper())
            .p(theme::s_16())
            .gap(theme::s_16())
            .children(crate::explorer::backdrop::layer(w, cx));
        if controls && self.activity != Activity::Writing {
            let form = self.controls(w, cx);
            body = body.child(
                div()
                    .id("workbench-form")
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(self.tool == Tool::Pins, gpui::Styled::flex_1)
                    .when(self.tool != Tool::Pins, |d| {
                        d.max_h(w.viewport_size().height * 0.52)
                    })
                    .child(form),
            );
        }
        if self.tool != Tool::Pins {
            body = body
                .child(div().h(px(1.)).flex_none().bg(theme::line()))
                .child(self.results(cx));
        }
        div()
            .id("workbench")
            .a11y_lazy(gpui::Role::Dialog, || self.tool.title().to_owned())
            .key_context("Workbench")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::close))
            .on_action(cx.listener(Self::escape))
            .on_action(|_: &NextToolControl, w, cx| w.focus_next(cx))
            .on_action(|_: &PrevToolControl, w, cx| w.focus_prev(cx))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::frame())
            .ui_font()
            .text_color(theme::text())
            .text_size(theme::fs_13())
            .child(title)
            .child(body)
            .when(!pins_empty, |d| d.child(self.footer(cx)))
            .when(pins_empty, |d| d.pb(theme::s_8()))
    }
}
