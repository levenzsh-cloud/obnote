# 每日回顾（daily-review）

声明式插件示例：无代码，`plugin.json` 动作 DSL 由宿主解释执行。侧边栏视图显示
今日日期、Vault 全部笔记计数，并抽一篇旧笔记回顾；同一天内固定同一篇，
日期变化时自动轮换到下一篇。

## 功能

- 命令「打开每日回顾」/ Ribbon 日历图标：打开侧边栏视图。
- 视图：`今天是 {{today}}，Vault 共 N 篇笔记` + 「今日抽一篇」卡片
  （标题、路径、标签）。
- 「换一篇」按钮：立即前进到下一篇（事件 `next`，带完整 actions + schema）。
- 「刷新」按钮：事件 `refresh` 未定义处理函数，宿主回退为重跑当前视图
  （重新计数、同一天抽选不变）。

## 权限

只申请 `vault:read`，与实际调用严格对齐（声明式插件有静态权限最小化校验，
多要/少要都会拒绝加载）：

| 调用 | 用途 | 权限 |
|---|---|---|
| `vault.listNotes` | 全部笔记计数 | `vault:read` |
| `data.query`（`limit: 200`） | 抽选候选池 | `vault:read` |
| `storage.get` / `storage.set` | 轮换计数 `counter`、上次日期 `lastDate` | 无 |
| 通知/打开视图 | — | 无 |

## DSL 实现要点与局限

- **没有随机函数，也没有取模和变量下标**（`pool.notes[counter]` 写不了，
  模板路径只能是字面量如 `pool.notes.0`）。抽选靠 `storage` 计数确定性轮换：
  `forEach` 扫描候选池，`index == counter` 时把该篇写入变量。
  效果是按索引顺序逐篇轮换、不重复直到绕回开头——是「轮换」不是「随机」。
- **每日固定**：视图动作先读 `storage.lastDate`，与内置变量 `today`
  （UTC 日期 `YYYY-MM-DD`）不同才前进一格并写回；同一天多次打开/刷新不变。
  注意 `today` 是 UTC 日期，与本地日期可能差一天（宿主限制）。
- **候选池上限 200 篇**：`data.query` 取前 200 篇为抽选池，计数则用
  `vault.listNotes` 的全量长度，所以总数准确、抽选只覆盖前 200 篇。
  上限的原因是动作步数预算 500：扫描每篇消耗 1 步（一个 `if`），
  200 篇留有充足余量。
- **`if` 条件是裸表达式，不带 `{{ }}`**：如 `{"if": "index == counter"}`。
  解释器把条件字符串直接交给表达式求值器；写成 `{{index == counter}}`
  会恒为假（`docs/plugin-sdk.md` 的示例写法与实现不一致，以实现为准）。
  模板 `{{...}}` 用在其余位置（`set` 的 value、`notice`、schema 文本等）。
- 空 Vault 时卡片显示「（暂无笔记）」，计数为 0，不报错。

## 安装

无需构建。把本目录复制到 Vault 的插件目录（文件夹名必须与 manifest 的
`id` 一致，即 `daily-review`）：

```sh
cp -r examples/plugins/daily-review <你的Vault>/.obnote/plugins/
```

然后在 ObNote「设置 → 第三方插件」中打开「信任此 Vault」，启用「每日回顾」
并批准 `vault:read`。安装不自动启用。轮换状态存在插件目录的 `data.json`
（宿主维护），删除它即重置轮换。
