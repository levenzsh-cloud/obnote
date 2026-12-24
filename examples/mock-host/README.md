# mock-host：插件单测的宿主模拟

`obnote-mock.ts` 是可复制的最小宿主模拟：形状与真实 `obnote` 全局
对象一致，覆盖 contract（`docs/contract.json`）全部 28 个 host
方法，状态全内存。把 `obnote-mock.ts` 复制到你的插件目录，
被测逻辑写成接收 `obnote` 的普通函数，测试里注入 mock：

```ts
import { createMockHost } from "./obnote-mock";

const host = createMockHost({
  notes: [{ path: "甲.md", content: "# 甲\n你好" }],
  permissions: ["vault:read"],        // 可选：缺权限调用 reject permission_denied
  fetchHandler: (url) => ({ status: 200, headers: {}, body: "{}", json: {}, finalUrl: url }),
});
await myLogic(host.obnote);
assertEqual(host.state.notices.length, 1);
```

## 运行（无 Node 依赖）

宿主自带 QuickJS + TSX 转译器，测试直接用 obnote 二进制跑：

```bash
obnote plugin test <测试文件.ts>
# 仓库内示例：
cargo run -- plugin test examples/mock-host/example.test.ts
```

测试文件可用全局 `test(name, fn)`（fn 可 async）、
`assert(cond, msg)`、`assertEqual(actual, expected, msg)`；
同目录 `.ts`/`.tsx` 相对 import 可用。退出码非零 = 有用例失败
或模块加载失败。

## 注入与断言

- 注入：`createMockHost(seed)` 的 seed 给 notes / activePath /
  selection / storage / clipboard / locale+localizations /
  permissions / fetchHandler / aiHandler / handlers（按 host
  方法名覆盖任意实现）。
- 断言：`host.state`（notes Map、notices、openedNotes/Views、
  statusBar、storage、clipboard、logs…）、`host.calls`
  （全部 host 调用记录，含方法名与参数）、`host.registry`
  （commands/views/events/codeBlocks 注册表）。
- 触发：`host.runCommand(id, args)`、`host.emit(event, payload)`。

## 边界（与真实宿主的差异）

- 不渲染视图组件（hooks 运行时不在 mock 内）：组件逻辑抽纯函数测，
  界面在真实应用里看。`import ... from "obnote"` 在测试里只有
  组件/hooks 桩，hooks 调用会抛错提示。
- 不落盘、不走安全写通道与冲突横幅、renameNote 不重写链接、
  不校验路径围栏/网络围栏/限速细节（权限复检除外，同宿主语义）。
- `data.query` 只实现 folder/tag/sort(title|path)/limit/offset，
  filter 表达式抛错——用 `seed.handlers["data.query"]` 覆盖。
- `net.fetch` 默认抛错（不发真实请求），`ai.complete` 默认罐头
  回复；都用 seed handler 注入。
- `vault.search` 子串匹配近似、`wordCount` 非空白字符近似，
  与宿主索引语义不完全一致，断言别钉死数值细节。

mock 的方法覆盖与权限表由 `scripts/gen-contract.py` 对照
`docs/contract.json` 校验，contract 加方法时 mock 未跟上会让
gate 变红。
