# 每日回顾（daily-review）

TSX 示例插件：侧边栏视图显示今日日期、Vault 笔记总数，每天固定
抽一篇旧笔记回顾；「换一篇」前进一格，「打开这篇」直接打开。

轮换状态（`counter` / `lastDate`）存插件私有 storage：同一天多次
打开不变，日期变化自动轮换。权限：只申请 `vault:read`。

安装：应用内市场一键安装，或把本目录复制到
`<你的Vault>/.obnote/plugins/daily-review/`，再到设置 → 第三方插件
信任 Vault、启用并批准权限。安装不自动启用。
