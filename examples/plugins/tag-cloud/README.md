# 标签云（tag-cloud）

声明式插件示例：无代码，`plugin.json` 动作 DSL 由宿主解释执行。侧边栏视图
逐篇列出笔记的标签（badge 行），并统计扫描篇数、有标签篇数与标签总次数。

## 功能

- 命令「打开标签云」/ Ribbon 标签图标：打开侧边栏视图。
- 视图：汇总行（扫描 N 篇、其中 M 篇有标签、共 K 个标签次）+ 每篇一张卡片，
  卡片标题为笔记标题，内容为一行 `#标签` badge；无标签的笔记显示「无标签」。
- 「刷新」按钮：事件 `refresh` 未定义处理函数，宿主回退为重跑当前视图。

## 权限

只申请 `vault:read`，与实际调用严格对齐（声明式插件有静态权限最小化校验，
多要/少要都会拒绝加载）：唯一 host 调用是 `data.query`（`limit: 80`），
取每篇的 `title` 与 `tags`。

## DSL 实现要点与局限

- **做不到真正的标签云聚合**：DSL 没有 map/字典计数、去重和排序，
  无法算出「每个标签出现几次」再按频次缩放字号。本示例退而求其次，
  按笔记逐篇展示标签 badge；能统计的只有总量（有标签篇数、标签总次数），
  靠外层 `forEach` 里累加 `tagTotal + badges.length` 实现。
  要做频次聚合需 WASM 插件（参考 `word-stats` 的标签分布表）。
- **嵌套 `forEach` + `collect`**：内层遍历 `n.tags` 收集 badge 节点数组
  `badges`（`do: []` 为空、只 collect，不消耗每标签的步数预算）；
  外层 collect 出卡片节点，卡片的 row 子节点用整串模板
  `"children": "{{badges}}"` 保留数组类型塞入。`list` 的 items 因此是
  Schema 节点数组，宿主逐项渲染。
- **扫描上限 80 篇**：每篇消耗约 4 个动作步（内层 forEach、两次累加/判断），
  80 篇约 320 步，在 500 步预算内；`data.query` 的 `limit: 80` 因此截断，
  超出部分不统计。汇总行明示上限，不冒充全量。
- **`if` 条件是裸表达式，不带 `{{ }}`**（如 `"n.tags.length > 0"`）；
  写成模板形式恒为假，见 `daily-review/README.md` 的说明。

## 安装

无需构建。把本目录复制到 Vault 的插件目录（文件夹名必须与 manifest 的
`id` 一致，即 `tag-cloud`）：

```sh
cp -r examples/plugins/tag-cloud <你的Vault>/.obnote/plugins/
```

然后在 ObNote「设置 → 第三方插件」中打开「信任此 Vault」，启用「标签云」
并批准 `vault:read`。安装不自动启用。
