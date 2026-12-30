# Windows 内存验收

在同一台 Windows 11、同一 Rust 工具链、相同编译参数下测量原版及个人分支。初始基线为上游 v0.15.2（a49b6f8），同时保留首次测量作为后续升级的固定参照。升级后另与对应的干净上游版本比较，避免逐版累积内存增长。

脚本需要 PowerShell 7。每轮以不同的空白便携配置启动两份本地 EXE，交替启动顺序，默认各 5 次。工具只关闭它启动的测试窗口，关闭超时会报错。每次稳定 30 秒后采样 5 次，先取每次的中位数，再取每组中位数。以主进程 Private Bytes 和 Working Set 两者都符合阈值为通过条件。另记峰值工作集与句柄数，不把编译内存、安装包体积或只读算法测试等同于应用内存。

```powershell
$pair = @{ Base = '.\baseline.exe'; Head = '.\candidate.exe' }
.\tools\memory-bench\compare.ps1 @pair -Scenario Idle -Folder .\empty
.\tools\memory-bench\compare.ps1 @pair -Scenario Browse -Folder .\fixture
.\tools\memory-bench\compare.ps1 @pair -Scenario AfterTools -Folder .\fixture
```

- Idle 使用空文件夹，增幅上限 3%。Browse 使用同一份有代表性的本地文件夹，上限 5%。不同版本须保持窗口尺寸、缩放、视图和文件集一致。
- AfterTools 是交互验收。每次候选进程执行 50 轮打开目录比较、完成扫描、打开并关闭一对文本差异、关闭比较、打开高级改名预览并关闭的操作。原版按相同路径浏览并返回。回到起始目录再按 Enter 取样，增幅上限 5%。只用测试文件，不执行改名。另观察句柄是否持续上涨。
- 请在支持硬链接的 NTFS 工作目录运行。每次新建独立测量目录，保留 samples.csv、本次便携数据及两份程序副本。每轮使用各自的硬链接，避免进程退出后 Windows 暂时锁定 EXE 导致采样中断。若新版本添加常驻子进程，应把子进程也计入，当前脚本只测独立主进程。不要把带本地路径的测试目录提交到公开仓库。
- GitHub 验证使用与上游性能工作流一致的 thin LTO 和 16 个代码生成单元，分别构建同一基线与候选。在同一台 runner 上对比空目录和上游源码目录。只有输出两组数据并通过才算自动测量成功。托管环境缺少桌面或渲染设备时按未验证处理。交互场景和个人电脑完整 release 的数字仍需单独记录。
