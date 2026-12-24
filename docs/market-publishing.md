# 插件市场发布指南（草稿）

> 状态：**已实现（P5）**。`obnote plugin keygen|pack|sign|verify`
> CLI、市场安装/验签/信任等级均已落地；示例注册表见
> `market/registry.json`（默认 URL 为占位，正式市场仓库发布后替换），
> 插件格式见 `docs/plugin-sdk.md`。

## 插件形态回顾

**TSX 是唯一公开插件轨道**，市场只收录 TSX 源码包：`manifest.json`
+ `main.tsx`（可带同目录 `.ts`/`.tsx` 模块），React 式组件 +
hooks，宿主 QuickJS 沙箱运行，转译与注册对齐在包校验期完成。
源码包可审计：安装前可读、版本间可 diff。

WASM 轨道已移除（`kind: "wasm"` 拒载并提示迁移 TSX）；声明式
（`kind: "declarative"`）为内部兼容轨道，已装保留运行、市场不再
新装收录。Obsidian JS 插件兼容层不在市场范围内（评估见
`docs/js-compat-evaluation.md`）；TSX 是原生替代。分发走 GitHub：
作者在自己仓库发布源码包（Release 资产或注册表 `packageUrl`
钉 commit），用户在应用内市场浏览安装。

## 打包：`.obnote-plugin`

插件包是一个 tar 归档，扩展名 `.obnote-plugin`，根目录直接放文件
（不要多套一层文件夹）：

```
<id>.obnote-plugin            # tar
├── manifest.json             # 必需（kind: "tsx"）
├── main.tsx                  # 必需，可带同目录 *.ts/*.tsx 模块
├── README.md                 # 强烈建议：市场详情页展示
├── LICENSE                   # 建议
└── signature.json            # 签名后由 CLI 写入（见下）
```

规则：

- `manifest.id` 必须与包文件名 `<id>.obnote-plugin`、安装后的文件夹名
  三者一致；id 只允许小写字母/数字/`-_.`。
- 不打包 `data.json`（插件私有 KV，宿主在用户机器上维护）、
  构建中间产物、源码目录。源码放你的仓库，`homepage` 指向它。
- TSX 源码单文件 ≤512KB、≤32 个文件、总计 ≤2MB。
- `version` 用语义化版本；`minAppVersion` 如实填写，宿主版本不足时
  插件灰显并说明原因，不会崩溃。

## CLI（规划命令）

```sh
# 1. 生成签名密钥对（一次性；私钥妥善保管，丢失无法续签同一身份）
obnote plugin keygen --out ~/.config/obnote/plugin-signing.key
#    输出公钥指纹；公钥随注册表条目提交（见下）

# 2. 打包：校验 manifest/权限最小化后打 tar
obnote plugin pack ./my-plugin --out my-plugin.obnote-plugin

# 3. 签名：对包内容哈希做 Ed25519 签名，写入 signature.json 并重打包
obnote plugin sign my-plugin.obnote-plugin --key ~/.config/obnote/plugin-signing.key

# 4. 验证：任何人可验——签名有效性、manifest 合法性、权限最小化
obnote plugin verify my-plugin.obnote-plugin
```

`pack` 与 `verify` 应复用宿主同一套校验（与应用内发现插件时一致）：
坏 manifest、id 不一致、未知权限、`minAppVersion` 过高、`kind:
"wasm"`（迁移提示）、TSX 转译/注册对齐/权限静态校验不过都在打包期
报错，而不是等用户安装时灰显。

签名内容（设计）：`signature.json` 含算法（Ed25519）、公钥、
对「包内除 signature.json 外全部文件按路径排序的哈希清单」的签名、
签名时间。验证时重算哈希清单比对，任一文件被改即验签失败。

## 签名信任等级

签名只证明「包出自持有私钥的人、且未被篡改」，不证明插件安全。
市场与应用内按三级展示，安装流程的摩擦随等级递减，但**权限审批
在任何等级都不跳过**：

| 等级 | 条件 | 应用内表现 |
|---|---|---|
| 未签名 | 无 `signature.json` 或验签失败 | 可手动安装；明确警告来源不可验证；市场不收录 |
| 已签名（自签） | 验签通过，公钥未登记 | 显示作者公钥指纹；同一插件后续版本公钥变更时强警告 |
| 已登记作者 | 公钥与注册表条目登记一致，且版本包哈希与注册表一致 | 显示「已验证作者」；更新可走市场一键升级 |

受限模式不变：每 Vault 默认不运行第三方插件代码，信任开关与权限
审批记录存在 Vault 之外，插件包与 Vault 内容都不能自行开启。

## 注册表 catalog

市场目录是一个 JSON 文件，示例见仓库 `market/registry.json`：

```json
{
  "version": 1,
  "plugins": [
    {
      "id": "daily-review",
      "name": "每日回顾",
      "version": "1.0.0",
      "author": "ObNote 示例",
      "description": "TSX 示例插件：显示今日日期与笔记总数，每天轮换抽一篇旧笔记回顾。",
      "permissions": ["vault:read"],
      "kind": "tsx",
      "downloads": 0,
      "packageUrl": "https://raw.githubusercontent.com/levenzsh-cloud/obnote/main/market/packages/daily-review.obnote-plugin",
      "homepage": "https://github.com/levenzsh-cloud/obnote/tree/main/examples/plugins/daily-review"
    }
  ]
}
```

字段说明：

- `version`（顶层）：catalog 格式版本，现为 `1`。
- `id` / `name` / `version` / `author` / `description` /
  `permissions` / `kind`：必须与包内 `manifest.json` 逐项一致，
  不一致以包内为准并视为条目过期（客户端应拒绝安装并提示）。
- `downloads`：下载计数，由市场服务维护，提交时填 `0`。
- `packageUrl`：`.obnote-plugin` 包的 HTTPS 直链。示例注册表中的
  URL 是占位（`market/packages/` 下暂无真实包）。
- `homepage`：源码/主页链接。
- `commit`（可选，钉住）：源码 commit（7–64 位 hex）。填写后
  `packageUrl` 必须引用该 commit（如
  `raw.githubusercontent.com/<o>/<r>/<commit>/…`），浮动分支
  地址会被客户端拒绝安装。
- `packageSha256`（可选，钉住）：整个 `.obnote-plugin` 包字节的
  SHA-256 hex；下载后摘要不符拒绝安装。
- `filesSha256`（可选，钉住）：逐文件 SHA-256 map
  （`文件名 -> hash`，与 `signature.json` 的 files 同形）；
  任一不符拒绝安装。digest 是签名之外的补充校验（防下载被
  替换/损坏），不替代 Ed25519 签名与信任分级。

顶层 `revoked` 数组（吊销列表）：

```json
"revoked": [
  {"id": "acme.evil", "version": "2.3.1", "reason": "该版本把笔记发送到未声明服务器"},
  {"id": "acme.gone", "reason": "全版本吊销（省略 version）"}
]
```

- 被吊销的插件/版本：市场卡片标红不可安装、更新检查跳过该
  版本；已安装副本在设置 → 第三方插件红色警告 + 一键禁用
  （不自动禁用，用户决定）。
- 客户端把最近一次成功拉取的吊销列表缓存在 Vault 外
  （`market-revocations.json`）。注册表不可达时：已装插件只
  警告不误杀；新装按缓存列表拦截，并在确认框提示「本次未能
  核对吊销状态」。离线内置目录本身不受影响。
- 规划中的扩展字段：作者公钥、最低应用版本、截图与分类标签。

## 提交方式（规划）

1. 在你的仓库发布签名后的 `.obnote-plugin`（如 GitHub Release 资产），
   `packageUrl` 指向该直链；包内容不可变，发新版换新 URL。
2. 向 ObNote 仓库提 PR，在 `market/registry.json` 的 `plugins`
   数组追加/更新你的条目，并登记作者公钥（首次提交）。
3. 审核检查：`obnote plugin verify` 通过、manifest 与条目一致、
   权限最小化（见下）、README 说明功能与权限用途、包可复现下载。
4. 合并后客户端拉取 catalog 即可见。更新版本重复 1–3；
   公钥变更需在 PR 中说明并经人工确认，否则按新作者处理。

自建 catalog：客户端应允许添加第三方 registry URL，格式同上；
信任等级按上表判定，第三方 catalog 的「已登记」只在其自身范围内有效。

## 权限最小化要求

这是市场审核的硬性项，也是 ObNote 插件模型的核心：

- **只申请实际调用的权限。** TSX 静态可见的 Host 调用若用了未
  声明权限，包校验直接拒绝；`plugin check` 警告已声明未静态使用
  的权限。申请了用不到的权限（如只读统计却申请 `editor:write`）
  会被要求删减。
- 无权限方法不要误报：`ui.notice`、`ui.setStatusBar`、
  `storage.get/set`、`log` 不需要任何权限。
- 权限与 host 方法的映射见 `docs/plugin-sdk.md`「权限」表；
  `network` / `clipboard` 在 v1 未开放，申请了也调不通，不要申请。
- 版本更新若扩大权限，用户必须重新审批；请在 README/更新说明中
  写明新增权限的用途，否则审核不通过。
- 数据最小化：能用 `data.query` 的 `limit`/过滤就不要全量
  `vault.listNotes` 后本地筛；能只读就不要申请写权限。

## 发布前自检清单

- [ ] `manifest.json`：id 与文件夹/包名一致、版本与 `minAppVersion` 如实
- [ ] TSX：`main.tsx` 转译通过、注册与 manifest contributes 对齐、只用相对 import、权限最小集
- [ ] 空 Vault、大 Vault、未批准权限时均不崩溃（灰显/报错有原因）
- [ ] README：功能、权限及用途、安装/构建说明
- [ ] 打包不含 `data.json`、密钥、构建中间产物
- [ ] `obnote plugin verify` 通过（CLI 落地后）；注册表条目与 manifest 一致

## GitHub Release 直接发布（不经市场）

用户可在 设置 → 第三方插件 →「从 GitHub 安装」输入
`owner/repo` 或仓库 URL，直接从你的 GitHub Release 安装，
无需先上架市场。作者侧约定：

- **tag**：`v<version>`（如 `v1.2.0`），与 `manifest.json` 的
  `version` 一致；用户留空 tag 时装 latest release，更新检查
  按 tag 与已装版本比较。
- **资产二选一**（同时放两种会被客户端拒绝，避免多义）：
  1. 散文件：`manifest.json` + `main.tsx`（可带同目录
     `*.ts`/`*.tsx` 模块、`README.md`、`signature.json`）；
  2. 整包：单个 `<id>-<version>.obnote-plugin`
     （`obnote plugin pack` 产物，签名在包内）。
- **签名可选但强烈建议**：散文件形态把 `signature.json`
  作为资产一并上传（`plugin pack --key` 后从包内取出，或对
  文件集签名）；无签名安装时确认页红警告。签名验不过直接
  拒装。
- 客户端管线与市场一致：验签、吊销名单核对、apiVersion
  检查、manifest/权限静态校验、确认页展示仓库/tag/资产
  sha256/权限并可展开 `main.tsx` 审计，安装默认不启用，
  启用逐权限审批。更新时权限扩张需重新审批，旧版自动
  备份可回滚。
- 私有仓库暂不支持（公共 API 无 token，每小时 60 次限速）。
