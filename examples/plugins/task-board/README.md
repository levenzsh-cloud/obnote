# 任务看板（task-board）

TSX 插件示例：`kind: "tsx"` + `main.tsx`，由宿主 QuickJS 运行时直接加载，
JSX 映射到宿主组件，无需构建。聚合全 Vault 的 Markdown 任务
（`- [ ]` / `- [x]`），在侧边栏分组显示，勾选直接写回原笔记对应行。

## 功能

- 命令「打开任务看板」（建议热键 `mod+shift+t`，`mod` = ⌘/Ctrl）/
  Ribbon 对勾图标：打开侧边栏视图。
- 视图：完成率进度条、任务总数徽标、过滤输入框（按任务文本或笔记名）、
  「显示已完成」开关、未完成 / 已完成两组列表，每条任务标注来源笔记，
  「打开」按钮跳转到原笔记。
- 勾选 Checkbox 立即写回原笔记：重新读取笔记后按「任务文本 + 同文本
  出现序号」定位那一行，只翻转勾选框字符，不依赖行号；找不到
  （任务已被改名或删除）时弹提示并自动刷新看板对齐。
- 订阅 `noteChanged` 事件：任何笔记保存 / 更新 / 重命名后看板自动
  重新扫描（包括本插件自己写回的那次，扫描是幂等的）。

## 权限

只申请两项，启用时逐项审批，之后每次调用宿主还会复检：

| 权限 | 用途 |
|---|---|
| `vault:read` | `vault.listNotes` / `vault.readNote` 扫描任务；`noteChanged` 事件订阅 |
| `vault:write` | `vault.updateNote` 把勾选状态写回原笔记 |

缺权限时调用会 reject，`error.code === "permission_denied"`，示例里
对读、写两种情况都做了专门提示。

## 演示点（对照 main.tsx）

- **声明与注册分离**：命令 / Ribbon / 视图 / 事件都在 `manifest.json`
  的 `contributes` 里声明，代码只用 `obnote.commands.register` /
  `obnote.views.register` / `obnote.events.on` 挂 handler。
- **组件与 hooks**：从 `"obnote"` import `View / Row / Column / Card /
  Text / Heading / Button / Input / Checkbox / Toggle / Badge /
  Progress / Divider` 与 `useState / useEffect / useMemo / useRef`
  （它们也是全局变量，不 import 同样能用；`obnote` 全局对象始终可用）。
- **Promise 化 Host API**：全部 `async/await`；扫描时分批并发读笔记，
  单篇读失败只记 `obnote.log` 跳过，不拖垮整板。
- **视图状态管理**：乐观更新勾选状态、写回失败回滚刷新；扫描并发
  合并（pending 补扫）+ generation 丢弃过期结果；`useEffect` 返回
  清理函数退订事件。
- **类型标注**：`TaskItem` 接口、`NoteInfo` 类型 import；编辑器提示
  见仓库 `docs/obnote.d.ts`，把它复制到本目录或在 `tsconfig.json`
  里 include 即可。

## 已知边界

- 只识别 `-` / `*` / `+` 项目符号的任务行（可缩进），不识别有序列表
  `1. [ ]`；任务文本为空的行忽略。
- 同一篇笔记里文本完全相同的任务靠出现序号区分；若在看板打开期间
  有人在笔记里增删同名任务，写回可能落到另一条同名任务上——这是
  「文本 + 序号」定位的固有权衡，换来的是不依赖易变的行号。
- 每次刷新会读全 Vault 笔记内容（分批并发）。超大 Vault 下刷新会
  变慢，真实插件可考虑只在 `noteChanged` 时增量更新被改的那篇。

## 安装

无需构建。最快路径：ObNote「设置 → 第三方插件 → 浏览市场」安装
「任务看板（TSX 示例）」（内置目录，离线可用）。或手动把本目录复制到
Vault 的插件目录（文件夹名必须与 manifest 的 `id` 一致，即 `task-board`）：

```sh
cp -r examples/plugins/task-board <你的Vault>/.obnote/plugins/
```

然后在 ObNote「设置 → 第三方插件」中打开「信任此 Vault」，启用
「任务看板」并逐项批准 `vault:read`、`vault:write`。安装不自动启用。
改代码：设置 → 第三方插件打开「开发者热重载」（默认关）后，编辑
`<Vault>/.obnote/plugins/task-board/main.tsx` 保存即自动重载（改坏保留
旧版并报错）；不开热重载则改完重新启用插件。
