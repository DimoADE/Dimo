---
summary: 桌面窗口与应用感知及自动化控制插件，安装即启用 OS 级桌面访问，提供无障碍树快照、截图、校验、后台/前台键鼠输入、应用黑名单保护与全局紧急停止。
---
# 电脑控制 (Computer Use Plugin for Dimo)

桌面窗口与应用感知及自动化控制插件，安装并启用插件后即可使用 OS 级桌面控制能力，为 Dimo Agent 提供无障碍树读取、截图、谓词验证、后台/前台输入投递、应用启动与剪贴板协同能力。

## 功能概览

- **安装即用 + OS 级快速授权**：启用插件即自动开启电脑控制，无需逐窗口手动共享或额外开启总开关；卸载或禁用插件即完全关闭。
- **18 条 CLI 命令（`dimo x computer`）与配套 Skill**：
  - 感知与校验：`apps`、`windows`、`snapshot`、`screenshot`、`verify`
  - 动作与输入：`click`、`drag`、`scroll`、`type`、`press-key`、`hold-key`、`set-value`、`restore`、`invoke-menu`
  - 窗口与剪贴板：`launch-app`、`set-window-frame`、`clipboard-read`、`clipboard-write`
- **后台与前台输入投递**：默认通过无障碍动作、SendMessage 和虚拟指针在后台投递操作，无需抢占当前焦点窗口。
- **全局停止快捷键与紧急停止**：支持自定义全局停止快捷键（默认 `Ctrl+Alt+Shift+.` / `Cmd+Opt+Shift+.`），按下即刻中断正在执行的驱动动作。
- **禁止访问的应用名单（黑名单）**：内置终端、浏览器、密码管理器、通讯工具等敏感分类预设，支持自定义添加应用名称、Bundle ID 或可执行文件名，严格阻断黑名单与 Dimo 自身窗口访问。
