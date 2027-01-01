// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
use crate::workspace::TooltipBelowExt as _;

const PATH_MIN_W: f32 = 300.0;
const FILTER_MIN_W: f32 = 220.0;
const REPLACE_MIN_W: f32 = 210.0;
const TEMPLATE_MIN_W: f32 = 220.0;
const NUMBER_FIELD_W: f32 = 84.0;
const PRESET_MIN_W: f32 = 180.0;
const EDIT_MIN_W: f32 = 220.0;
const TSV_HINT_MIN_W: f32 = 240.0;
const OPTION_GAP_X: f32 = 16.0;
const TEMPLATE_TOKENS: &str =
    "{name}  {name:2:3}  {parent}  {n:03}  {date}  {created}  {today}  {ext}";

fn form_column() -> Div {
    column().w_full().min_w_0()
}

fn wrap_row() -> Div {
    row().flex_wrap().w_full()
}

fn group_row() -> Div {
    row().flex_wrap().max_w_full()
}

fn wrap_slot(min_w: f32, child: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(theme::scaled_px(min_w))
        .max_w_full()
        .child(child)
}

impl Panel {
    pub(super) fn controls(&self, w: &Window, cx: &mut Context<Self>) -> Div {
        match self.tool {
            Tool::Plan => self.plan_controls(w, cx),
            Tool::Diff => self.diff_controls(w, cx),
            Tool::Rename => self.rename_controls(w, cx),
            Tool::Pins => self.pins_list(cx),
        }
    }

    fn path_pair(&self, w: &Window, cx: &mut Context<Self>) -> Div {
        wrap_row()
            .child(wrap_slot(PATH_MIN_W, self.path_field(0, w, cx)))
            .child(wrap_slot(PATH_MIN_W, self.path_field(1, w, cx)))
    }

    fn labeled_field(
        &self,
        label: &'static str,
        index: usize,
        min_w: f32,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        row()
            .flex_1()
            .min_w(theme::scaled_px(min_w))
            .max_w_full()
            .child(hint(label).flex_none())
            .child(
                field(&self.inputs[index], w, cx)
                    .flex_1()
                    .min_w_0()
                    .debug_selector(move || format!("workbench-field-{index}")),
            )
    }

    fn number_field(
        &self,
        label: &'static str,
        index: usize,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        row()
            .child(hint(label).flex_none())
            .child(field(&self.inputs[index], w, cx).w(theme::scaled_px(NUMBER_FIELD_W)))
    }

    fn plan_controls(&self, w: &Window, cx: &mut Context<Self>) -> Div {
        let filters = wrap_row()
            .child(self.labeled_field("包含", 2, FILTER_MIN_W, w, cx))
            .child(self.labeled_field("排除", 3, FILTER_MIN_W, w, cx));
        let options = wrap_row()
            .gap_x(theme::scaled_px(OPTION_GAP_X))
            .gap_y(theme::s_8())
            .child(Self::toggle(
                "workbench-plan-recursive",
                "含子目录",
                self.recursive,
                cx,
                |s, on| {
                    s.recursive = on;
                },
            ))
            .child(Self::toggle(
                "workbench-plan-content",
                "按内容核对",
                self.content,
                cx,
                |s, on| {
                    s.content = on;
                },
            ))
            .child(hint("只读预览 · 点击方向切换同步项").min_w_0());

        form_column()
            .child(self.path_pair(w, cx))
            .child(filters)
            .child(options)
    }

    fn diff_controls(&self, w: &Window, cx: &mut Context<Self>) -> Div {
        let mut body = form_column().child(self.path_pair(w, cx));
        if self.page.is_none() && self.page_no == 0 {
            return body;
        }

        let idle = self.activity == Activity::Idle;
        let has_more = matches!(&self.page, Some(page) if page.more);
        let mut pager = group_row().child(hint(format!("第 {} 页", self.page_no + 1)).flex_none());
        if self.page_no > 0 || has_more {
            pager = pager
                .child(action(
                    "workbench-diff-prev-page",
                    "上一页",
                    ButtonVariant::Standard,
                    idle && self.page_no > 0,
                    cx,
                    |s, _, cx| {
                        if s.page_no > 0 {
                            s.page_no -= 1;
                            s.compare(cx);
                        }
                    },
                ))
                .child(action(
                    "workbench-diff-next-page",
                    "下一页",
                    ButtonVariant::Standard,
                    idle && has_more,
                    cx,
                    |s, _, cx| {
                        if matches!(&s.page, Some(p) if p.more) {
                            s.page_no += 1;
                            s.compare(cx);
                        }
                    },
                ));
        }

        let mut nav = wrap_row().justify_between().child(pager);
        if let Some(page) = &self.page {
            let count = page.diff.hunks.len();
            let current = (self.hunk + 1).min(count);
            let hunks = group_row()
                .child(action(
                    "workbench-diff-prev-hunk",
                    "上一处",
                    ButtonVariant::Standard,
                    count > 0,
                    cx,
                    |s, _, cx| s.jump_hunk(false, cx),
                ))
                .child(action(
                    "workbench-diff-next-hunk",
                    "下一处",
                    ButtonVariant::Standard,
                    count > 0,
                    cx,
                    |s, _, cx| s.jump_hunk(true, cx),
                ))
                .child(
                    hint(format!(
                        "差异 {current} / {count}  ·  −{} +{}",
                        page.diff.removed, page.diff.added
                    ))
                    .flex_none(),
                );
            nav = nav.child(hunks);
            body = body
                .child(nav)
                .child(hint(format!("{}  ↔  {}", page.labels[0], page.labels[1])).min_w_0());
            if page.more || page.offset > 0 || page.diff.coarse {
                body = body
                    .child(hint("大文件或密集差异按块显示，跨页插入可能导致对齐偏移。").min_w_0());
            }
        } else {
            body = body.child(nav);
        }
        body
    }

    fn jump_hunk(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(page) = &self.page else { return };
        let count = page.diff.hunks.len();
        if count == 0 {
            return;
        }
        self.hunk = if forward {
            (self.hunk + 1) % count
        } else {
            (self.hunk.min(count - 1) + count - 1) % count
        };
        self.scroll
            .scroll_to_item(page.diff.hunks[self.hunk], ScrollStrategy::Top);
        cx.notify();
    }

    fn rename_controls(&self, w: &Window, cx: &mut Context<Self>) -> Div {
        let idle = self.activity == Activity::Idle;
        let name = self.root.file_name().map_or_else(
            || self.root.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        let header = row()
            .child(
                hint(name)
                    .flex_1()
                    .truncate()
                    .id("rename-root")
                    .tooltip_below(self.root.display().to_string()),
            )
            .child(
                hint(format!(
                    "已选 {} 项  ·  逐行修正优先于 TSV 和规则",
                    self.paths.len()
                ))
                .flex_none(),
            );
        let mode_row = wrap_row()
            .justify_between()
            .child(self.mode_switch(cx).min_w_0().max_w_full())
            .child(Self::toggle(
                "workbench-rename-ext",
                "含扩展名",
                self.ext,
                cx,
                |s, on| {
                    s.ext = on;
                },
            ));

        let mut body = form_column()
            .child(header)
            .child(mode_row)
            .child(self.rename_rule_section(idle, w, cx))
            .child(self.rename_tools_row(idle, w, cx));
        if let Some(path) = &self.editing {
            body = body.child(self.rename_edit_section(path, idle, w, cx));
        }
        body
    }

    fn rename_rule_section(&self, idle: bool, w: &Window, cx: &mut Context<Self>) -> Div {
        if self.tsv.is_some() {
            return wrap_row()
                .justify_between()
                .child(
                    hint("当前使用剪贴板 TSV · 原相对路径 + Tab + 新文件名（含扩展名）。选择上方规则退出。")
                        .flex_1()
                        .min_w(theme::scaled_px(TSV_HINT_MIN_W))
                        .max_w_full(),
                )
                .child(action(
                    "workbench-rename-exit-tsv", "退出 TSV", ButtonVariant::Subtle, idle, cx,
                    |s, _, cx| { s.invalidate(); s.tsv = None; cx.notify(); },
                ));
        }

        match self.mode {
            0 => form_column()
                .child(
                    wrap_row()
                        .child(self.labeled_field("模板", 0, TEMPLATE_MIN_W, w, cx))
                        .child(self.number_field("起始", 2, w, cx))
                        .child(self.number_field("步长", 3, w, cx)),
                )
                .child(hint(TEMPLATE_TOKENS).min_w_0()),
            1 | 2 => wrap_row()
                .child(self.labeled_field(
                    if self.mode == 2 { "正则" } else { "查找" },
                    0,
                    REPLACE_MIN_W,
                    w,
                    cx,
                ))
                .child(self.labeled_field("替换为", 1, REPLACE_MIN_W, w, cx)),
            _ => hint("按所选大小写规则转换文件名，可配合“含扩展名”控制作用范围。").min_w_0(),
        }
    }

    fn rename_tools_row(&self, idle: bool, w: &Window, cx: &mut Context<Self>) -> Div {
        let mut tools = group_row()
            .child(action(
                "workbench-rename-save-preset",
                "保存规则",
                ButtonVariant::Standard,
                idle,
                cx,
                |s, _, cx| s.preset(true, cx),
            ))
            .child(action(
                "workbench-rename-load-preset",
                "载入",
                ButtonVariant::Standard,
                idle,
                cx,
                |s, _, cx| s.preset(false, cx),
            ))
            .child(action(
                "workbench-rename-paste-tsv",
                "粘贴 TSV",
                ButtonVariant::Standard,
                idle,
                cx,
                |s, _, cx| {
                    if let Some(tsv) = cx.read_from_clipboard().and_then(|clip| clip.text()) {
                        s.tsv = Some(Arc::new(tsv));
                        s.preview(cx);
                    } else {
                        s.message = "剪贴板中没有文本".into();
                        cx.notify();
                    }
                },
            ));

        if !self.edits.is_empty() {
            tools = tools.child(action(
                "workbench-rename-clear-edits",
                "清空修正",
                ButtonVariant::QuietDanger,
                idle,
                cx,
                |s, _, cx| {
                    s.edits.clear();
                    s.editing = None;
                    s.preview(cx);
                },
            ));
        }

        wrap_row()
            .child(self.labeled_field("预设", 4, PRESET_MIN_W, w, cx))
            .child(tools)
    }

    fn rename_edit_section(
        &self,
        path: &Path,
        idle: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let actions = group_row()
            .child(action(
                "workbench-rename-apply-edit",
                "应用修正",
                ButtonVariant::Soft,
                idle,
                cx,
                |s, _, cx| {
                    if let Some(path) = s.editing.take() {
                        s.edits.insert(path, s.value(5, cx));
                        s.preview(cx);
                    }
                },
            ))
            .child(action(
                "workbench-rename-cancel-edit",
                "取消修正",
                ButtonVariant::Standard,
                true,
                cx,
                |s, _, cx| {
                    s.editing = None;
                    cx.notify();
                },
            ));

        form_column()
            .child(hint(format!("单条修正 · {name}")).min_w_0())
            .child(
                wrap_row()
                    .child(self.labeled_field("新名称", 5, EDIT_MIN_W, w, cx))
                    .child(actions),
            )
    }
}
