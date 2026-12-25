#!/usr/bin/env python3
"""ObNote contract 单一事实源生成器。

事实源：docs/contract.json（host 方法表 / 权限 / 事件 / 组件表 / apiVersion 范围）。
生成物（进仓，勿手改生成段）：
  - src/contract_gen.rs            宿主方法→权限表、声明式白名单、apiVersion 常量
  - docs/obnote.d.ts               Host 接口的 contract 段（标记之间）
  - docs/plugin-sdk.md             权限表 + Host API 表 + 事件表（标记之间）
  - docs/schemas/manifest.schema.json  permissions/events 枚举 + apiVersion 字段
另外校验 examples/mock-host/obnote-mock.ts 覆盖全部 host 方法（mock 不漂移）。

用法：
  python3 scripts/gen-contract.py           # 重新生成
  python3 scripts/gen-contract.py --check   # 只校验未漂移（gate 用），漂移退出码 1

选 Python 标准库的理由：仓内无 Node 工具链承诺；JSON 原生；生成物是 Rust 表，
运行时与打包对 Python 零依赖，作者/CI 只在改 contract 时需要它。cargo test
另有断言把 contract.json 与生成表对齐，CI 即使不跑本脚本也能发现漂移。
"""
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONTRACT = ROOT / "docs" / "contract.json"

PERM_VARIANT = {
    "vault:read": "VaultRead",
    "vault:write": "VaultWrite",
    "editor:read": "EditorRead",
    "editor:write": "EditorWrite",
    "network": "Network",
    "clipboard": "Clipboard",
    "ai:invoke": "AiInvoke",
    "secrets": "Secrets",
}

HEADER = "由 scripts/gen-contract.py 从 docs/contract.json 生成，勿手改；改 contract 后重跑生成器。"


def load():
    data = json.loads(CONTRACT.read_text(encoding="utf-8"))
    names = [m["name"] for m in data["methods"]]
    assert len(names) == len(set(names)), "contract 方法名重复"
    perm_ids = {p["id"] for p in data["permissions"]}
    for m in data["methods"]:
        assert m["permission"] is None or m["permission"] in perm_ids, m["name"]
        assert m["zh"].strip(), f"{m['name']} 缺中文说明"
        assert m["ts"], f"{m['name']} 缺 TS 签名"
    return data


def perm_expr(perm):
    return "None" if perm is None else f"Some(Permission::{PERM_VARIANT[perm]})"


def gen_rust(data):
    api = data["apiVersion"]
    cur = api["current"].split(".")
    low = api["minSupported"].split(".")
    lines = [
        "//! @generated " + HEADER,
        "//!",
        "//! 宿主方法表（方法名 → 所需权限，含兼容别名）、声明式内部兼容轨",
        "//! 白名单、事件→权限、apiVersion 支持范围。权限复检、静态权限扫描、",
        "//! 声明式校验都读这张表，不再各自维护副本。",
        "",
        "#![allow(dead_code)] // 完整 contract 表面：部分表供校验/文档/未来入口使用",
        "",
        "use crate::plugin::Permission;",
        "",
        "/// 宿主当前实现的插件 API 版本（主, 次）。1.x 只加不改。",
        f"pub const API_VERSION_CURRENT: (u32, u32) = ({cur[0]}, {cur[1]});",
        "/// 宿主仍可运行的最低插件 API 版本；manifest 缺省 apiVersion",
        "/// （旧插件）按此版本处理。低于此版本或主版本不同则拒载。",
        f"pub const API_VERSION_MIN_SUPPORTED: (u32, u32) = ({low[0]}, {low[1]});",
        "",
        "/// 全部 host 方法（含别名）→ 所需权限；None = 无需权限。",
        "pub const HOST_METHOD_PERMISSIONS: &[(&str, Option<Permission>)] = &[",
    ]
    for m in data["methods"]:
        for name in [m["name"], *m.get("aliases", [])]:
            lines.append(f'    ("{name}", {perm_expr(m["permission"])}),')
    lines += [
        "];",
        "",
        "/// 规范方法名（不含别名），顺序同 contract。",
        "pub const HOST_METHODS: &[&str] = &[",
    ]
    lines += [f'    "{m["name"]}",' for m in data["methods"]]
    lines += [
        "];",
        "",
        "/// 声明式内部兼容轨可调用的 host 方法白名单（contract 中",
        "/// declarative=true 的规范方法；别名不在白名单内）。",
        "pub const DECLARATIVE_HOST_METHODS: &[&str] = &[",
    ]
    lines += [f'    "{m["name"]}",' for m in data["methods"] if m.get("declarative")]
    lines += [
        "];",
        "",
        "/// 已弃用方法（名, 弃用起始版本, 计划移除版本）；当前为空表时",
        "/// 表示无弃用方法。弃用节奏见 docs/plugin-sdk.md「apiVersion 与弃用策略」。",
    ]
    deprecated = [m for m in data["methods"] if m.get("deprecated")]
    if deprecated:
        lines.append("pub const DEPRECATED_HOST_METHODS: &[(&str, &str, &str)] = &[")
        for m in deprecated:
            dep = m["deprecated"]
            lines.append(
                f'    ("{m["name"]}", "{dep["since"]}", "{dep["removeIn"]}"),'
            )
        lines.append("];")
    else:
        lines.append("pub const DEPRECATED_HOST_METHODS: &[(&str, &str, &str)] = &[];")
    lines += [
        "",
        "/// 宿主事件 → 订阅所需权限。",
        "pub const EVENT_PERMISSIONS: &[(&str, Permission)] = &[",
    ]
    for e in data["events"]:
        lines.append(f'    ("{e["name"]}", Permission::{PERM_VARIANT[e["permission"]]}),')
    lines += [
        "];",
        "",
        "/// 宿主组件表（TSX 组件名 → Schema 节点 type）。schema_ui 分发、",
        "/// TSX prelude 导出、d.ts 声明与 SDK 组件表都以此为准，",
        "/// gen-contract --check 校验四处不漂移。",
        "pub const COMPONENTS: &[(&str, &str)] = &[",
    ]
    lines += [f'    ("{c["name"]}", "{c["type"]}"),' for c in data.get("components", [])]
    lines += ["];", ""]
    return "\n".join(lines)


def splice(text, begin, end, body, path):
    pat = re.compile(re.escape(begin) + r"\n(?:.*?\n)?" + re.escape(end), re.S)
    if not pat.search(text):
        raise SystemExit(f"{path} 缺少生成标记 {begin} … {end}")
    return pat.sub(lambda _: f"{begin}\n{body}\n{end}", text, count=1)


def gen_dts(data, text):
    # 按 namespace 分组，保持 contract 顺序；顶层（namespace=""）放最后
    groups = []
    for m in data["methods"]:
        for ts in m["ts"]:
            ns = ts["namespace"]
            if ns and ns not in [g for g, _ in groups]:
                groups.append((ns, []))
            if ns:
                dict(groups)[ns].append((m, ts))
    out = []
    for ns, items in groups:
        out.append(f"    {ns}: {{")
        for m, ts in items:
            dep = m.get("deprecated")
            note = f"（已弃用：{dep['since']} 起，{dep['removeIn']} 移除）" if dep else ""
            out.append(f"      /** {m['zh']}{note} */")
            out.append(f"      {ts['signature']}")
        out.append("    };")
        out.append("")
    for m in data["methods"]:
        for ts in m["ts"]:
            if not ts["namespace"]:
                dep = m.get("deprecated")
                note = f"（已弃用：{dep['since']} 起，{dep['removeIn']} 移除）" if dep else ""
                out.append(f"    /** {m['zh']}{note} */")
                out.append(f"    {ts['signature']}")
    body = "\n".join(out).rstrip()
    return splice(
        text,
        "    // <contract:host> " + HEADER,
        "    // </contract:host>",
        body,
        "docs/obnote.d.ts",
    )


def gen_sdk(data, text):
    # 权限表
    rows = ["| 权限 | 含义 | 对应 host 方法 |", "|---|---|---|"]
    for p in data["permissions"]:
        methods = []
        for m in data["methods"]:
            if m["permission"] == p["id"]:
                alias = "".join(f"（别名 `{a}`）" for a in m.get("aliases", []))
                methods.append(f"`{m['name']}`{alias}")
        cell = "、".join(methods)
        if p.get("notes"):
            cell = f"{cell}；{p['notes']}" if cell else p["notes"]
        rows.append(f"| `{p['id']}` | {p['zh']} | {cell} |")
    text = splice(
        text,
        "<!-- <contract:permissions> " + HEADER + " -->",
        "<!-- </contract:permissions> -->",
        "\n".join(rows),
        "docs/plugin-sdk.md",
    )
    # Host API 表
    rows = ["| 方法 | 权限 | 参数 | 结果 |", "|---|---|---|---|"]
    for m in data["methods"]:
        perm = f"`{m['permission']}`" if m["permission"] else "无"
        alias = "".join(f"（别名 `{a}`）" for a in m.get("aliases", []))
        dep = m.get("deprecated")
        dep_note = f" **已弃用**（{dep['since']} 起，{dep['removeIn']} 移除）" if dep else ""
        params = m["params"].replace("|", "\\|")
        result = m["result"].replace("|", "\\|")
        rows.append(
            f"| `{m['name']}`{alias}{dep_note} | {perm} | {params} | {result} |"
        )
    text = splice(
        text,
        "<!-- <contract:host-api> " + HEADER + " -->",
        "<!-- </contract:host-api> -->",
        "\n".join(rows),
        "docs/plugin-sdk.md",
    )
    # 事件表
    rows = ["| 事件 | 权限 | payload | 触发 |", "|---|---|---|---|"]
    for e in data["events"]:
        rows.append(
            f"| `{e['name']}` | `{e['permission']}` | `{e['payload']}` | {e['zh']} |"
        )
    text = splice(
        text,
        "<!-- <contract:events> " + HEADER + " -->",
        "<!-- </contract:events> -->",
        "\n".join(rows),
        "docs/plugin-sdk.md",
    )
    # 组件表
    rows = ["| 组件 | Schema type | 说明 |", "|---|---|---|"]
    for comp in data.get("components", []):
        rows.append(f"| `{comp['name']}` | `{comp['type']}` | {comp['zh']} |")
    text = splice(
        text,
        "<!-- <contract:components> " + HEADER + " -->",
        "<!-- </contract:components> -->",
        "\n".join(rows),
        "docs/plugin-sdk.md",
    )
    return text


def gen_schema(data, text):
    schema = json.loads(text)
    props = schema["properties"]
    api = data["apiVersion"]
    props["apiVersion"] = {
        "type": "string",
        "pattern": "^[0-9]+\\.[0-9]+$",
        "default": api["minSupported"],
        "description": (
            f"插件针对的 Host API 版本（\"主.次\"，当前宿主 {api['current']}，"
            f"最低支持 {api['minSupported']}）。1.x 只加不改：声明更低 1.y 可在"
            "更新宿主运行；次版本高于宿主或主版本不同则拒载。缺省按最低版"
            "处理（兼容旧插件）。策略见 docs/plugin-sdk.md「apiVersion 与弃用策略」。"
        ),
    }
    props["permissions"]["items"]["enum"] = [p["id"] for p in data["permissions"]]
    events = props["contributes"]["properties"]["events"]
    events["items"]["enum"] = [e["name"] for e in data["events"]]
    events["description"] = "；".join(
        f"{e['name']} 需 {e['permission']}" for e in data["events"]
    ) + "。"
    return json.dumps(schema, ensure_ascii=False, indent=2, sort_keys=True) + "\n"


def gen_mock(data, text):
    rows = ["const MOCK_METHOD_PERMISSIONS = {"]
    for m in data["methods"]:
        perm = f'"{m["permission"]}"' if m["permission"] else "null"
        rows.append(f'  "{m["name"]}": {perm},')
    rows.append("};")
    return splice(
        text,
        "// <contract:mock-permissions> " + HEADER,
        "// </contract:mock-permissions>",
        "\n".join(rows),
        "examples/mock-host/obnote-mock.ts",
    )


def check_mock(data):
    mock = ROOT / "examples" / "mock-host" / "obnote-mock.ts"
    if not mock.exists():
        return [f"mock-host 缺失：{mock.relative_to(ROOT)}"]
    text = mock.read_text(encoding="utf-8")
    return [
        f"mock-host 未覆盖 host 方法 {m['name']}（examples/mock-host/obnote-mock.ts）"
        for m in data["methods"]
        if f'"{m["name"]}"' not in text
    ]


def check_components(data):
    """组件表四处对齐：d.ts 声明、TSX prelude 导出、schema 分发。"""
    problems = []
    dts = (ROOT / "docs" / "obnote.d.ts").read_text(encoding="utf-8")
    tsx = (ROOT / "src" / "tsx.rs").read_text(encoding="utf-8")
    schema = (ROOT / "src" / "schema_ui.rs").read_text(encoding="utf-8")
    calendar = (ROOT / "src" / "schema_calendar.rs").read_text(encoding="utf-8")
    for comp in data.get("components", []):
        name, typ = comp["name"], comp["type"]
        if name not in dts:
            problems.append(f"组件 {name} 未在 docs/obnote.d.ts 声明")
        if f'"{name}"' not in tsx and f"{name}:" not in tsx:
            problems.append(f"组件 {name} 未在 src/tsx.rs prelude 导出")
        if f'"{typ}"' not in schema and f'"{typ}"' not in calendar:
            problems.append(f"组件 {name} 的 Schema type {typ} 无宿主分发")
    return problems


def outputs(data):
    dts_path = ROOT / "docs" / "obnote.d.ts"
    sdk_path = ROOT / "docs" / "plugin-sdk.md"
    schema_path = ROOT / "docs" / "schemas" / "manifest.schema.json"
    mock_path = ROOT / "examples" / "mock-host" / "obnote-mock.ts"
    return {
        ROOT / "src" / "contract_gen.rs": gen_rust(data),
        mock_path: gen_mock(data, mock_path.read_text(encoding="utf-8")),
        dts_path: gen_dts(data, dts_path.read_text(encoding="utf-8")),
        sdk_path: gen_sdk(data, sdk_path.read_text(encoding="utf-8")),
        schema_path: gen_schema(data, schema_path.read_text(encoding="utf-8")),
    }


def main():
    check = "--check" in sys.argv[1:]
    data = load()
    problems = check_mock(data) + check_components(data)
    for path, content in outputs(data).items():
        current = path.read_text(encoding="utf-8") if path.exists() else None
        if current == content:
            continue
        if check:
            problems.append(
                f"生成物漂移：{path.relative_to(ROOT)} 与 docs/contract.json 不一致，"
                "运行 python3 scripts/gen-contract.py 重新生成"
            )
        else:
            path.write_text(content, encoding="utf-8")
            print(f"已生成 {path.relative_to(ROOT)}")
    if problems:
        for p in problems:
            print(f"contract 检查失败：{p}", file=sys.stderr)
        return 1
    print(
        f"contract {'检查通过' if check else '生成完成'}："
        f"{len(data['methods'])} 个 host 方法、{len(data['permissions'])} 个权限、"
        f"{len(data['events'])} 个事件、{len(data.get('components', []))} 个组件、apiVersion {data['apiVersion']['current']}"
        f"（最低支持 {data['apiVersion']['minSupported']}）"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
