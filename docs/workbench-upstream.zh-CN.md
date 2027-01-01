# 个人版上游核对记录

2027-01-01 第二轮开发，起点为个人分支 [3dfc4461](https://github.com/TenteiGengetsu/Arke/commit/3dfc44614f4d0a9c9e357bb31d8ae5b639ed3f13)。

## 稳定版本和主分支

本轮复核时，[上游最新正式发布 v0.15.2](https://github.com/Koimsurai/Arke/releases/tag/v0.15.2) 指向 `a49b6f815aa33fb1c9ad2e3602560ee473d2afd4`，已在当前 develop 的提交历史中。固定原版和对应最新稳定版为同一提交，二者共用同一份基线。上次基线到最新稳定版之间没有新增提交。

[正式版到上游 main 的全部差异](https://github.com/Koimsurai/Arke/compare/v0.15.2...df7325482a0a7b7622438f57830c3d098547f047) 共有五项。

| 上游提交 | 改动 | 本轮决定 |
|---|---|---|
| 33c48480 | 0.15 版 README | 保留个人 README |
| 4948b6c4 | taiki-e/install-action 更新 | 单独评估 CI 依赖 |
| dcf39d12 | raven-actions/actionlint 更新 | 单独评估 CI 依赖 |
| 00edfa53 | README 中的标签、搜索、暂存架与工作区图片 | 不引入无关图片 |
| df732548 | 隐私政策文档 | 上游原文可查，未变更个人版程序行为 |

这段差异没有 Windows、主题、窗口、工具栏、文件操作、崩溃、内存、数据安全或其他运行时代码变更。本轮没有需要合并或摘取的独立修复。上游版权、个人 README、RustyFiles MIT 许可、接收证书、个人版安装位置和配置隔离均沿用。

## 后续同步

在隔离克隆中对 develop 运行 `tools/upstream-sync/candidate.sh develop`，已实际取得上游正式标签，脚本返回 `Already contains v0.15.2`。本次走的是“已经包含”分支，没有实际产生候选或检验未来冲突。脚本按三段式稳定标签选择目标并记录已见的标签对象。后续仍要另行检查未发布的 main 修复、运行应用测试和内存对测。
