# 笔记浏览器（note-browser）

声明式插件示例：无代码，`plugin.json` 动作 DSL 由宿主解释执行。最小示例——
一条命令打开侧边栏视图，列出全部笔记及字数。适合作为写声明式插件的起点
（格式说明见 `docs/plugin-sdk.md`「声明式插件」节）。

## 功能

- 命令「打开笔记浏览器」/ Ribbon 列表图标：打开侧边栏视图。
- 视图：标题、总数与今日日期（内置变量 `today`，UTC）、全部笔记列表
  （标题 + 字数 hint）。

## 权限

只申请 `vault:read`：唯一 host 调用是 `vault.listNotes`。
声明式插件有静态权限最小化校验，manifest 权限必须恰好等于动作实际用到的
集合，多要/少要都会拒绝加载。

## DSL 实现要点

- `vault.listNotes` 返回信封 `{notes: [{path, title, wordCount, tags}]}`，
  数组在 `notes.notes`，计数是 `notes.notes.length`——不要直接遍历信封对象。
- `forEach` 的 `do: []` 为空、只用 `collect` 收集每轮的 `value`，
  不消耗每篇的动作步数预算；收集出的 `{label, title, hint}` 数组用整串
  模板 `"items": "{{rows}}"` 塞进 `list` 节点（整串模板保留 JSON 类型）。
- 本插件不设扫描上限：`list` 渲染上限为 200 项（宿主 `MAX_CHILDREN`），
  笔记更多时列表截断显示，但总数行仍准确。

## 安装

无需构建。把本目录复制到 Vault 的插件目录（文件夹名必须与 manifest 的
`id` 一致，即 `note-browser`）：

```sh
cp -r examples/plugins/note-browser <你的Vault>/.obnote/plugins/
```

然后在 ObNote「设置 → 第三方插件」中打开「信任此 Vault」，启用「笔记浏览器」
并批准 `vault:read`。安装不自动启用。
