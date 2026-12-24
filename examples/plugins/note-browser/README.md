# 笔记浏览器（note-browser）

TSX 示例插件：最小示例——一条命令打开侧边栏视图，列出全部笔记及
字数，点击打开。适合作为写 TSX 插件的起点（见 `docs/plugin-sdk.md`）。

权限：只申请 `vault:read`（唯一 host 调用 `vault.listNotes`，
打开笔记走 `ui.openNote` 无需权限）。

安装：应用内市场一键安装，或把本目录复制到
`<你的Vault>/.obnote/plugins/note-browser/`，再到设置 → 第三方插件
信任 Vault、启用并批准权限。安装不自动启用。
