# ObNote 发布手册（P6）

本文档是三端打包/签名/发布的完整流程，以及**待 zhao 决策**的事项
（license、首发平台、密钥保管）。代码与脚本已备好；凡是需要账号、
证书或决策的步骤都明确标出，不假装已完成。

## 待决策（zhao）

### 1. License（未定，仓库暂无 LICENSE 文件）

| 选项 | 含义 | 影响 |
|---|---|---|
| **MIT**（此前规划推荐） | 最宽松，商用/闭源衍生均可 | 生态最易生长；与 GPUI（Apache 2.0）、wasmtime（Apache 2.0）兼容无摩擦 |
| Apache-2.0 | MIT + 专利授权与商标条款 | 企业用户更安心；文件头/ NOTICE 要求略多 |
| GPL-3.0 | 强 copyleft，衍生必须开源 | 可借鉴 Opensidian 代码（同为 GPL-3.0）；但插件/商用生态受限，与「插件市场」定位冲突 |

选定后把对应 LICENSE 全文放仓库根目录，并在 Cargo.toml 加
`license = "…"`、README 标注。注意：选 MIT/Apache 则**不能**复制
Opensidian（GPL-3.0）的代码，只能借鉴行为/设计（现状如此）。

### 2. 首发平台（未定）

三端打包脚本都已备好（见下）。建议顺序：**macOS 先行**（zhao 本人
在 Mac 上验证、红绿灯/IME 都是 Mac 优先打磨的），Linux 次之
（tar.gz/deb 无签名门槛），Windows 最后（SmartScreen 信誉积累最慢）。
若想三端同发，CI 的 release workflow 已按 tag 三端并行构建。

### 3. 密钥保管

- **插件官方签名私钥**：P5 生成，位于 Muse 机器的
  `~/.config/obnote/official-signing-key.json`（0600，未入库），
  公钥已嵌入应用（指纹 `BD6F-2211-DE1B-9482`）。正式发布前 zhao
  需决定保管方式并备份（丢失 = 无法再签「官方」包，只能换钥并
  发新版应用内置新公钥）。**不要**把私钥提交进仓库或发在聊天里。
- Apple Developer ID 证书、Windows 代码签名证书同理，只存本机
  钥匙串/CI secrets，不入库。

## 版本与发布流程

1. 更新 `Cargo.toml` 的 `version`（应用内「关于」页、打包脚本、
   更新检查都读它；当前 `0.1.0`）。
2. 更新 `CHANGELOG.md`。
3. 三端分别打包（或推 tag `vX.Y.Z` 让 CI 构建 artifacts）。
4. 签名/公证（见各平台）。
5. 在 GitHub 建 Release，上传产物，写发布说明。应用内「检查更新」
   查的是 `repos/levenzsh-cloud/obnote/releases/latest`，只提示、
   不自动下载安装。

### CI 文件状态（重要）

`.github/workflows/ci.yml` 与 `release.yml` 已写好并随本地提交
保存，但**快照推送通道推不了 workflow 文件**（GitHub 返回 403，
连接器缺 `workflow` 权限）。它们要生效，需要 zhao 用有 workflow
权限的方式推一次，例如本机：

```sh
git clone https://github.com/levenzsh-cloud/obnote.git
# 把 .github/workflows/ 两个文件拷进去后
git add .github/workflows && git commit -m "ci: add workflows" && git push
```

在此之前 CI **没有在跑**，不要对外宣称有 CI 门禁。

## macOS

```sh
scripts/package-macos.sh --dmg              # ad-hoc 签名，本机可用
OBNOTE_UNIVERSAL=1 scripts/package-macos.sh --dmg   # Intel+Apple Silicon
```

- 产物：`build/ObNote.app`、`build/ObNote-<version>.dmg`。
- Bundle ID `cloud.levenzsh.obnote`，最低系统 macOS 11.0，
  图标由 `assets/icon.svg` 生成 `.icns`（iconutil，仅 Mac 可跑）。
- **ad-hoc 签名**只能本机/自用；发给别人会被 Gatekeeper 拦。
- 正式分发需付费 Apple Developer 账号（zhao 的账号），步骤：

```sh
# 1. 用 Developer ID 签名（hardened runtime 已在脚本中开启）
scripts/package-macos.sh --dmg --sign "Developer ID Application: NAME (TEAMID)"
# 2. 公证（需要 App Store Connect API key 或 app 专用密码）
xcrun notarytool submit build/ObNote-<version>.dmg \
  --apple-id <apple-id> --team-id <TEAMID> --password <app-specific-password> --wait
# 3. 装订票据
xcrun stapler staple build/ObNote-<version>.dmg
```

## Windows

```powershell
scripts\package-windows.ps1            # 便携 zip + Inno Setup 安装包
scripts\package-windows.ps1 -PortableOnly
```

- 产物：`build\ObNote-<version>-windows-x64.zip`、
  `build\ObNote-<version>-setup.exe`（Inno Setup 6，
  `packaging/windows/obnote.iss`，每用户安装、开始菜单/桌面快捷方式、
  卸载项齐全）。
- exe 内嵌图标与版本资源（`build.rs` + winresource，图标缺失时
  构建不失败、只是无图标）。
- **未签名**时 SmartScreen 会弹「Windows 已保护你的电脑」，
  用户点「更多信息 → 仍要运行」。消除警告需要代码签名证书
  （OV 证书靠下载量积累信誉，EV 证书/ Azure Trusted Signing
  立即有信誉）；签名命令：

```powershell
signtool sign /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 `
  /a build\ObNote-<version>-setup.exe
```

## Linux

```sh
scripts/package-linux.sh            # tar.gz（内含 install.sh）
scripts/package-linux.sh --deb      # + .deb（需 dpkg-deb）
scripts/package-linux.sh --appimage # + AppImage（需 appimagetool）
```

- 运行时依赖：`libxkbcommon0 libxkbcommon-x11-0 libwayland-client0
  libfontconfig1` + Vulkan/OpenGL 驱动（deb 的 Depends 已声明）。
- tar.gz 解压即跑，或 `./install.sh` 装到 `~/.local`
  （二进制、.desktop、hicolor 图标集）。
- AppImage 需自行下载
  [appimagetool](https://github.com/AppImage/appimagetool/releases)；
  AppImage 本身不捆绑上述系统库（GPUI 平台层依赖宿主图形栈）。

## 图标

唯一源文件 `assets/icon.svg`（深紫渐变 squircle + 笔记页 + 双链
节点）。`scripts/generate-icons.sh` 生成 PNG 尺寸集 / `.ico` /
`.icns` 到 `build/icons/`；二进制图标不入库。栅格化工具任选：
`rsvg-convert`（librsvg）、`resvg`、或 `pip install cairosvg`
（.ico 另需 Pillow 或 ImageMagick）。

## Release 构建与体积

`Cargo.toml` 的 `[profile.release]`：`opt-level=3`、thin LTO、
`codegen-units=4`、`strip="symbols"`、`panic="unwind"`
（插件宿主/GPUI 依赖 unwind，abort 会把插件 trap 变成整应用崩溃；
fat LTO + codegen-units=1 在 wasmtime/cranelift 在树时链接极慢且
吃数 GB 内存，thin LTO 取大部分收益）。

体积大头是 wasmtime+cranelift（WASM 插件 JIT）。若将来要瘦身，
选项：wasmtime pulley 解释器（无 JIT、体积小、插件慢）、或把
插件宿主拆成可选 feature。当前先量化、后决策（数据见 CHANGELOG
P6 条目与交付汇报）。

## 首次运行与更新体验

- 无参数启动：打开最近 Vault；没有最近记录则进**启动器**
  （新建 Vault 含示例笔记 / 打开已有文件夹 / 示例 Vault /
  最近列表）。`obnote --welcome` 强制启动器，`obnote <path>`
  直开指定 Vault。选 Vault 后以新进程打开（与 Obsidian 的
  Vault 切换模型一致）。
- 「设置 → 关于」：版本号、检查更新（只查 GitHub Releases、
  不自动安装）、复制诊断信息（版本/OS/笔记数/崩溃日志尾部，
  已脱敏）。
- 崩溃日志：panic 追加到用户配置目录 `crash.log`
  （macOS `~/Library/Application Support/obnote/`，Windows
  `%APPDATA%\obnote\`，Linux `~/.config/obnote/`）。
