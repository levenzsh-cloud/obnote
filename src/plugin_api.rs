//! Plugin host API 的纯逻辑层（network.fetch / clipboard / schedule / 事件节流）。
//!
//! 本文件 **只依赖 std**，不引用 serde / ureq，可独立验证：
//! `rustc --edition=2021 --test src/plugin_api.rs -o /tmp/plugin_api_test && /tmp/plugin_api_test`
//! 真正的 HTTP 执行由父代理在 `plugin_host.rs` 里注入（见下），本文件负责
//! 「能不能发、发什么、重定向去哪、超没超限」这类必须可测的安全判定。
//!
//! # 父代理需要接的线（plugin_host.rs / main.rs）
//!
//! 1. `main.rs` 加 `mod plugin_api;`（本文件未改任何其他文件）。
//! 2. manifest 的 `networkDomains: Vec<String>` 先过
//!    [`validate_network_domains`]（展示给用户审批的也是规范化后的结果），
//!    再组 [`NetPolicy`]。`allow_local` 只能来自宿主/用户设置（如开发者模式），
//!    **绝不能由插件 manifest 自行声明**，否则插件可自开 localhost。
//! 3. `network.fetch` 流程：
//!    [`validate_fetch_request`] → [`execute_fetch`]（注入 ureq transport）
//!    → 结果记 [`UsageLog`]。限流用每插件一个 [`RateLimiter`]（如 60/min），
//!    在 `execute_fetch` 之前 `allow(Instant::now())`，拒绝时回 `rate_limited`。
//! 4. ureq transport 适配（约 30 行，要点缺一不可）：
//!    - Agent 配置：`http_status_as_error(false)`（状态码原样回插件）、
//!      `max_redirects(0)`（重定向由 [`execute_fetch`] 逐跳重验围栏，
//!      绝不能让 ureq 自己跟随）、`timeout_global(Some(req.timeout))`
//!      （即 [`FETCH_TIMEOUT`] 10s，含连接+读取）。
//!    - 按 `req.method` 选 `agent.get/post/put/patch/delete/head(&req.url)`，
//!      逐个 `.header(k, v)`（已校验的头），有 body 时 `.send(body)`、
//!      无 body 时 `.send_empty()`；DELETE 带 body 需先 `.force_send_body()`
//!      （GET/HEAD 带 body 已被本文件拒绝）。
//!    - 响应：`status = resp.status().as_u16()`，headers 收进
//!      `Vec<(String, String)>`（名字小写化），body 必须限长读：
//!      `resp.body_mut().with_config().limit(req.max_response_bytes as u64 + 1).read_to_vec()`
//!      —— 多读 1 字节是为了让 [`execute_fetch`] 能区分「正好 1MB」与「超限」，
//!      且绝不把无上限 body 读进内存。
//!    - 已知残余风险：本文件只围栏 URL 字面量与域名，域名解析到内网 IP
//!      （DNS rebinding / 公网域名指向 192.168.x.x）不在纯逻辑层可见范围。
//!      若要堵死，transport 需自备 resolver 并对解析结果复用本文件的
//!      IP 判定思路（或在文档中明示此限制）；v1 至少不要宣称已防 rebinding。
//! 5. `clipboard.read/write`：真实剪贴板 IO 在宿主层，读写两侧都先过
//!    [`validate_clipboard_read`] / [`validate_clipboard_write`]（256KB 上限）。
//! 6. 定时任务：manifest/设置里的 schedule 字符串过 [`parse_schedule`]，
//!    宿主 tick 时用 [`next_due`]（传本地时区偏移秒数）算下一次；
//!    `every:` 小于 60s 会被钳制到 60s 且 `clamped=true`，UI 应提示用户。
//! 7. 事件推送（vault 变更等）过 [`EventThrottle`]（默认同 plugin+event
//!    500ms 合并），key 用 [`event_key`] 拼；投递时 `take_coalesced`
//!    取合并计数一并告知插件「期间还有 N 次被合并」。
//!
//! 安全语义速览：仅 https（`allow_local` 时额外允许 http/https 的
//! localhost / 127.0.0.0/8 / ::1，任意端口）；公网只许 443 端口；
//! 拒绝 userinfo、内网/保留 IP 字面量（含 `::ffff:127.0.0.1` 这类
//! v4-mapped 绕过与 `2130706433` / `0x7f000001` 这类非规范 IP 写法）；
//! 域名白名单精确或 `*.example.com` 子域匹配，空名单 = 任意公网域名
//! （仍禁内网）；重定向 ≤3 跳、逐跳重验、禁 https→http 降级、
//! 禁公网↔本地跨界、跨源自动摘 `authorization`。

#![allow(dead_code)]

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// 常量（宿主与插件契约的一部分，改动需同步 docs/plugin-sdk.md）
// ---------------------------------------------------------------------------

/// 请求 body 上限 256KB。
pub const MAX_REQUEST_BODY_BYTES: usize = 256 * 1024;
/// 响应 body 上限 1MB。
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// 单次 fetch（含每一跳重定向）超时 10s。
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// 最多跟随的重定向跳数（每一跳都重验围栏）。
pub const MAX_REDIRECTS: usize = 3;
/// 插件可设置的请求头数量上限。
pub const MAX_HEADERS: usize = 16;
/// 单个请求头值的字节上限。
pub const MAX_HEADER_VALUE_LEN: usize = 2048;
/// URL 总长度上限。
pub const MAX_URL_LEN: usize = 8192;
/// 剪贴板读写文本上限 256KB（按字节计）。
pub const MAX_CLIPBOARD_BYTES: usize = 256 * 1024;
/// 定时任务最小间隔 60s（`every:` 更小会被钳制并标注）。
pub const MIN_SCHEDULE_INTERVAL_SECS: u64 = 60;
/// 事件节流默认最小投递间隔：同 plugin+event 500ms 内合并。
pub const EVENT_THROTTLE_DEFAULT: Duration = Duration::from_millis(500);
/// UsageLog 默认保留条数。
pub const USAGE_LOG_CAPACITY: usize = 200;
/// manifest `networkDomains` 条数上限。
pub const MAX_NETWORK_DOMAINS: usize = 32;

// ---------------------------------------------------------------------------
// 1. 网络围栏
// ---------------------------------------------------------------------------

/// 插件的网络策略：域名白名单 + 是否允许本地开发服务器。
///
/// `allowed_domains` 存 manifest 声明的模式（精确域名或 `*.example.com`），
/// 构造前应先过 [`validate_network_domains`]；校验时仍会逐个复验模式，
/// 模式非法即整体拒绝（fail closed），不会静默放行。
/// 白名单为空 = 任意公网域名（仍禁内网/保留地址）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetPolicy {
    pub allowed_domains: Vec<String>,
    /// 允许 http/https 访问 localhost / 127.0.0.0/8 / ::1（任意端口）。
    /// 只能由宿主设置开启，插件不可自声明。
    pub allow_local: bool,
}

impl NetPolicy {
    pub fn new(allowed_domains: Vec<String>) -> Self {
        Self {
            allowed_domains,
            allow_local: false,
        }
    }

    pub fn with_local(mut self, allow_local: bool) -> Self {
        self.allow_local = allow_local;
        self
    }
}

/// 围栏校验通过后的规范化 URL。`url` 是可直接交给 transport 的字符串
/// （scheme/host 小写、去尾点、默认端口省略、空路径补 `/`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUrl {
    pub scheme: String,
    /// 域名（小写、去尾点）或 IP 字面量（IPv6 不带方括号）。
    pub host: String,
    pub port: u16,
    /// 原 URL 是否显式写了端口。
    pub explicit_port: bool,
    /// 路径 + 查询串，恒以 `/` 开头。
    pub path_and_query: String,
    /// 规范化完整 URL。
    pub url: String,
    pub is_ip_literal: bool,
    /// localhost / *.localhost / 127.0.0.0/8 / ::1。
    pub is_local: bool,
}

impl ParsedUrl {
    /// `scheme://host[:port]`，跨源判定与相对重定向解析用。
    pub fn origin(&self) -> String {
        format!("{}://{}", self.scheme, self.authority())
    }

    fn authority(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.explicit_port {
            format!("{host}:{}", self.port)
        } else {
            host
        }
    }

    fn same_origin(&self, other: &ParsedUrl) -> bool {
        self.scheme == other.scheme && self.host == other.host && self.port == other.port
    }
}

/// 校验插件要 fetch 的 URL 是否落在围栏内，返回规范化结果。
///
/// 规则见文件头「安全语义速览」。错误信息可直接回给插件/展示给用户。
pub fn validate_fetch_url(url: &str, policy: &NetPolicy) -> Result<ParsedUrl, String> {
    if url.is_empty() {
        return Err("URL 为空".into());
    }
    if url.len() > MAX_URL_LEN {
        return Err(format!("URL 超过 {MAX_URL_LEN} 字节上限"));
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("URL 含空白或控制字符".into());
    }
    if url.contains('\\') {
        return Err("URL 含反斜杠，请用正斜杠".into());
    }
    if !url.is_ascii() {
        return Err("URL 含非 ASCII 字符：域名请用 punycode（xn--…），路径请百分号编码".into());
    }
    if url.contains('#') {
        return Err("URL 不应含 #fragment（不会发送给服务器）".into());
    }
    check_percent_encoding(url)?;

    let (scheme_raw, rest) = url
        .split_once("://")
        .ok_or("URL 必须形如 https://host/path")?;
    let scheme = scheme_raw.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err(format!(
            "只允许 https（本地开发可 http），不允许 {scheme}://"
        ));
    }

    let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    if authority.is_empty() {
        return Err("URL 缺少 host".into());
    }
    if authority.contains('@') {
        return Err("URL 不允许 userinfo（user:pass@host），请用 authorization 头".into());
    }
    let (host_raw, explicit_port) = split_host_port(authority)?;
    let host = classify_host(host_raw)?;
    let is_local = host.is_local;

    // scheme / 本地性 / 端口 联合判定。
    let default_port: u16 = if scheme == "https" { 443 } else { 80 };
    let port = explicit_port.unwrap_or(default_port);
    if is_local {
        if !policy.allow_local {
            return Err(format!(
                "不允许访问本地地址 {}（需宿主开启 allow_local 开发者模式）",
                host.display
            ));
        }
        // allow_local：http/https 均可，任意端口。
    } else {
        if scheme != "https" {
            return Err("公网地址只允许 https（http 仅限 allow_local 下的 localhost）".into());
        }
        if port != 443 {
            return Err(format!("公网地址只允许 443 端口，不允许 {port}"));
        }
    }

    // 白名单（本地地址在 allow_local 下豁免：它本就是宿主显式开启的通道）。
    if !is_local && !policy.allowed_domains.is_empty() {
        let mut matched = false;
        for pattern in &policy.allowed_domains {
            let normalized = validate_domain_pattern(pattern)
                .map_err(|e| format!("networkDomains 模式 {pattern:?} 非法：{e}"))?;
            if pattern_matches_host(&normalized, &host.display, host.is_ip_literal) {
                matched = true;
                break;
            }
        }
        if !matched {
            return Err(format!(
                "域名 {} 不在插件声明的 networkDomains 白名单内",
                host.display
            ));
        }
    }

    let path_and_query = if tail.is_empty() {
        "/".to_string()
    } else if let Some(q) = tail.strip_prefix('?') {
        format!("/?{q}")
    } else {
        tail.to_string()
    };

    let mut parsed = ParsedUrl {
        scheme,
        host: host.display,
        port,
        explicit_port: explicit_port.is_some(),
        path_and_query,
        url: String::new(),
        is_ip_literal: host.is_ip_literal,
        is_local,
    };
    parsed.url = format!("{}{}", parsed.origin(), parsed.path_and_query);
    Ok(parsed)
}

/// 拆 authority 为 (host, Option<port>)，处理 `[ipv6]:port`。
fn split_host_port(authority: &str) -> Result<(&str, Option<u16>), String> {
    let (host, port_raw) = if let Some(rest) = authority.strip_prefix('[') {
        let close = rest.find(']').ok_or("IPv6 地址缺少 ]")?;
        let host = &rest[..close];
        let after = &rest[close + 1..];
        if after.is_empty() {
            (host, None)
        } else if let Some(p) = after.strip_prefix(':') {
            (host, Some(p))
        } else {
            return Err("IPv6 地址 ] 后只能跟 :port".into());
        }
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => {
                if h.contains(':') {
                    return Err("IPv6 地址必须用 [ ] 包裹".into());
                }
                (h, Some(p))
            }
            None => (authority, None),
        }
    };
    if host.is_empty() {
        return Err("URL 缺少 host".into());
    }
    let port = match port_raw {
        None => None,
        Some(p) => {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!("端口 {p:?} 非法"));
            }
            let n: u32 = p.parse().map_err(|_| format!("端口 {p:?} 非法"))?;
            if n == 0 || n > 65535 {
                return Err(format!("端口 {n} 超出 1-65535"));
            }
            Some(n as u16)
        }
    };
    Ok((host, port))
}

struct ClassifiedHost {
    /// 规范化展示形式（域名小写去尾点；IP 为标准文本）。
    display: String,
    is_ip_literal: bool,
    is_local: bool,
}

/// 规范化并分类 host：域名 / IPv4 / IPv6；内网与保留 IP 在此拒绝
/// （loopback 例外：标 `is_local` 交给上层按 allow_local 判定）。
fn classify_host(raw: &str) -> Result<ClassifiedHost, String> {
    if raw.contains('%') {
        return Err("host 不允许 % 编码或 IPv6 zone id".into());
    }
    // IPv6 字面量（split_host_port 已剥掉方括号；含冒号即按 IPv6 解析）。
    if raw.contains(':') {
        let ip: Ipv6Addr = raw.parse().map_err(|_| format!("IPv6 地址 {raw:?} 非法"))?;
        return classify_ipv6(ip);
    }
    // 数字形 host：必须是规范点分四段，否则视为 IP 混淆写法拒绝
    // （2130706433、0x7f000001、0177.0.0.1、127.1 等在部分解析器里
    // 会被当成 127.0.0.1，绝不能按域名放行）。
    if looks_like_numeric_host(raw) {
        let ip = parse_canonical_ipv4(raw)?;
        return classify_ipv4(ip);
    }
    let domain = normalize_domain(raw)?;
    let is_local = domain == "localhost" || domain.ends_with(".localhost");
    Ok(ClassifiedHost {
        display: domain,
        is_ip_literal: false,
        is_local,
    })
}

fn classify_ipv4(ip: Ipv4Addr) -> Result<ClassifiedHost, String> {
    if ip.is_loopback() {
        return Ok(ClassifiedHost {
            display: ip.to_string(),
            is_ip_literal: true,
            is_local: true,
        });
    }
    if let Some(reason) = ipv4_block_reason(ip) {
        return Err(format!("不允许访问{reason}地址 {ip}"));
    }
    Ok(ClassifiedHost {
        display: ip.to_string(),
        is_ip_literal: true,
        is_local: false,
    })
}

fn classify_ipv6(ip: Ipv6Addr) -> Result<ClassifiedHost, String> {
    if ip.is_loopback() {
        return Ok(ClassifiedHost {
            display: ip.to_string(),
            is_ip_literal: true,
            is_local: true,
        });
    }
    // ::ffff:a.b.c.d（v4-mapped）按内嵌 v4 判定，堵绕过。
    if let Some(v4) = ip.to_ipv4_mapped() {
        let inner = classify_ipv4(v4)?;
        return Ok(ClassifiedHost {
            display: ip.to_string(),
            is_ip_literal: true,
            is_local: inner.is_local,
        });
    }
    let seg = ip.segments();
    let reason = if ip.is_unspecified() {
        Some("未指定")
    } else if seg[0] & 0xfe00 == 0xfc00 {
        Some("内网（fc00::/7）")
    } else if seg[0] & 0xffc0 == 0xfe80 {
        Some("链路本地（fe80::/10）")
    } else if seg[0] & 0xff00 == 0xff00 {
        Some("组播（ff00::/8）")
    } else if seg[0] == 0x2001 && seg[1] == 0x0db8 {
        Some("文档保留（2001:db8::/32）")
    } else if seg[0] == 0x0064 && seg[1] == 0xff9b {
        // 64:ff9b::/96 NAT64 内嵌 v4，无法在此确认目标，一律拒绝。
        Some("NAT64 内嵌（64:ff9b::/96）")
    } else if seg[..6] == [0, 0, 0, 0, 0, 0] {
        // ::a.b.c.d 已弃用的 v4-compatible（::1 已在上面放行）。
        Some("v4-compatible 保留")
    } else {
        None
    };
    if let Some(reason) = reason {
        return Err(format!("不允许访问{reason}地址 {ip}"));
    }
    Ok(ClassifiedHost {
        display: ip.to_string(),
        is_ip_literal: true,
        is_local: false,
    })
}

/// IPv4 内网/保留段判定（loopback 不在此列，由调用方单独处理）。
fn ipv4_block_reason(ip: Ipv4Addr) -> Option<&'static str> {
    let [a, b, c, _] = ip.octets();
    let reason = match (a, b, c) {
        (0, _, _) => "保留（0.0.0.0/8）",
        (10, _, _) => "内网（10.0.0.0/8）",
        (100, 64..=127, _) => "运营商级 NAT（100.64.0.0/10）",
        (169, 254, _) => "链路本地（169.254.0.0/16）",
        (172, 16..=31, _) => "内网（172.16.0.0/12）",
        (192, 0, 0) => "保留（192.0.0.0/24）",
        (192, 0, 2) => "文档保留（192.0.2.0/24）",
        (192, 88, 99) => "保留（192.88.99.0/24）",
        (192, 168, _) => "内网（192.168.0.0/16）",
        (198, 18..=19, _) => "基准测试保留（198.18.0.0/15）",
        (198, 51, 100) => "文档保留（198.51.100.0/24）",
        (203, 0, 113) => "文档保留（203.0.113.0/24）",
        (224..=239, _, _) => "组播（224.0.0.0/4）",
        (240..=255, _, _) => "保留（240.0.0.0/4，含广播）",
        _ => return None,
    };
    Some(reason)
}

/// host 是否为「数字形」：每段都是十进制数字或 0x 十六进制。
fn looks_like_numeric_host(raw: &str) -> bool {
    let host = raw.strip_suffix('.').unwrap_or(raw);
    !host.is_empty()
        && host.split('.').all(|label| {
            !label.is_empty()
                && (label.bytes().all(|b| b.is_ascii_digit())
                    || (label.len() > 2
                        && label.as_bytes()[0] == b'0'
                        && matches!(label.as_bytes()[1], b'x' | b'X')
                        && label[2..].bytes().all(|b| b.is_ascii_hexdigit())))
        })
}

/// 只接受规范点分四段：四段十进制、无前导零（"0" 本身除外）、每段 ≤255。
fn parse_canonical_ipv4(raw: &str) -> Result<Ipv4Addr, String> {
    let host = raw.strip_suffix('.').unwrap_or(raw);
    let parts: Vec<&str> = host.split('.').collect();
    let canonical = parts.len() == 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 3
                && p.bytes().all(|b| b.is_ascii_digit())
                && (p.len() == 1 || !p.starts_with('0'))
                && p.parse::<u32>().map(|n| n <= 255).unwrap_or(false)
        });
    if !canonical {
        return Err(format!(
            "IP 地址 {raw:?} 不是规范点分四段写法（拒绝整数/十六进制/前导零等混淆形式）"
        ));
    }
    host.parse::<Ipv4Addr>()
        .map_err(|_| format!("IP 地址 {raw:?} 非法"))
}

/// 域名规范化：小写、去单个尾点；拒绝空/空格/非 ASCII（IDN 裸写）/
/// 下划线/空 label/首尾连字符/超长。
fn normalize_domain(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("域名为空".into());
    }
    if !raw.is_ascii() {
        return Err(format!(
            "域名 {raw:?} 含非 ASCII 字符，请用 punycode（xn--…）形式声明"
        ));
    }
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("域名 {raw:?} 含空白或控制字符"));
    }
    let lower = raw.to_ascii_lowercase();
    let domain = lower.strip_suffix('.').unwrap_or(&lower);
    if domain.is_empty() || domain.len() > 253 {
        return Err(format!("域名 {raw:?} 长度非法"));
    }
    for label in domain.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(format!("域名 {raw:?} 含空段或单段超 63 字符"));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(format!("域名 {raw:?} 的段不能以连字符开头/结尾"));
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(format!(
                "域名 {raw:?} 含非法字符（只允许字母/数字/连字符/点）"
            ));
        }
    }
    Ok(domain.to_string())
}

fn check_percent_encoding(url: &str) -> Result<(), String> {
    let bytes = url.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let ok = i + 2 < bytes.len()
                && bytes[i + 1].is_ascii_hexdigit()
                && bytes[i + 2].is_ascii_hexdigit();
            if !ok {
                return Err("URL 含非法百分号编码（% 后须跟两位十六进制）".into());
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 8. manifest networkDomains 模式校验（域名展示与审批共用）
// ---------------------------------------------------------------------------

/// 校验并规范化一个 `networkDomains` 模式，返回规范化形式
/// （小写、去尾点），审批 UI 展示的应是这个返回值。
///
/// 允许：精确域名 `api.example.com`、子域通配 `*.example.com`
/// （匹配任意深度子域，不匹配 apex 本身）、`localhost`、公网 IP 字面量
/// （IPv6 可带或不带方括号）。拒绝：`*` / `*.com` 这类过宽通配、
/// 单段域名、带 scheme/端口/路径/userinfo、非 ASCII（请用 punycode）、
/// 内网/保留 IP（声明了也永远 fetch 不到，提前报错比运行时拒绝好）。
/// loopback（localhost / 127.0.0.1 / ::1）可声明，但实际访问仍需
/// 宿主开启 `allow_local`。
pub fn validate_domain_pattern(pattern: &str) -> Result<String, String> {
    let raw = pattern.trim();
    if raw != pattern {
        return Err(format!("域名模式 {pattern:?} 首尾不应有空白"));
    }
    if raw.is_empty() {
        return Err("域名模式为空".into());
    }
    if raw.contains("://") || raw.contains('/') || raw.contains('@') {
        return Err(format!(
            "域名模式 {pattern:?} 只写域名本身，不要带 scheme/路径/userinfo"
        ));
    }
    if let Some(rest) = raw.strip_prefix("*.") {
        if rest.contains('*') {
            return Err(format!("域名模式 {pattern:?} 只允许最前面一个 *. 通配"));
        }
        let domain = normalize_domain(rest)?;
        if domain == "localhost" || domain.ends_with(".localhost") {
            return Err("localhost 不需要通配模式，直接写 localhost".into());
        }
        if looks_like_numeric_host(&domain) {
            return Err(format!("域名模式 {pattern:?} 不能对 IP 用通配"));
        }
        if domain.split('.').count() < 2 {
            return Err(format!(
                "通配模式 {pattern:?} 过宽：*. 后至少两段（如 *.example.com）"
            ));
        }
        return Ok(format!("*.{domain}"));
    }
    if raw.contains('*') {
        return Err(format!("域名模式 {pattern:?} 的 * 只能以 *. 开头"));
    }
    // IPv6 字面量（可带方括号）。
    let unbracketed = raw
        .strip_prefix('[')
        .and_then(|r| r.strip_suffix(']'))
        .unwrap_or(raw);
    if unbracketed.contains(':') {
        let ip: Ipv6Addr = unbracketed
            .parse()
            .map_err(|_| format!("IPv6 模式 {pattern:?} 非法"))?;
        classify_ipv6(ip)?;
        return Ok(ip.to_string());
    }
    if raw.contains(':') {
        return Err(format!("域名模式 {pattern:?} 不要带端口"));
    }
    if looks_like_numeric_host(raw) {
        let ip = parse_canonical_ipv4(raw)?;
        classify_ipv4(ip)?;
        return Ok(ip.to_string());
    }
    let domain = normalize_domain(raw)?;
    if domain != "localhost" && !domain.contains('.') {
        return Err(format!(
            "域名模式 {pattern:?} 至少两段（如 example.com），单段只允许 localhost"
        ));
    }
    Ok(domain)
}

/// 校验整个 `networkDomains` 列表：逐个规范化、去重、限条数。
/// 任一非法即整体拒绝并指出是哪一条。
pub fn validate_network_domains(patterns: &[String]) -> Result<Vec<String>, String> {
    if patterns.len() > MAX_NETWORK_DOMAINS {
        return Err(format!("networkDomains 超过 {MAX_NETWORK_DOMAINS} 条上限"));
    }
    let mut out: Vec<String> = Vec::new();
    for p in patterns {
        let normalized = validate_domain_pattern(p)?;
        if !out.contains(&normalized) {
            out.push(normalized);
        }
    }
    Ok(out)
}

/// 规范化模式是否匹配 host。`*.example.com` 匹配任意深度子域
/// （`a.example.com`、`a.b.example.com`），不匹配 `example.com` 本身；
/// IP 字面量只做精确匹配。
fn pattern_matches_host(pattern: &str, host: &str, host_is_ip: bool) -> bool {
    if let Some(suffix) = pattern.strip_prefix("*.") {
        if host_is_ip {
            return false;
        }
        match host.strip_suffix(suffix) {
            Some(prefix) => prefix.len() > 1 && prefix.ends_with('.'),
            None => false,
        }
    } else {
        pattern == host
    }
}

// ---------------------------------------------------------------------------
// 2. 重定向校验 / 请求校验 / 注入式执行器
// ---------------------------------------------------------------------------

/// 校验一跳重定向：解析 `next`（可为绝对 URL、`//host/path`、
/// `/path`、`relative`、`?query`），并对结果重验完整围栏。
///
/// 额外规则：禁 https→http 降级；禁公网↔本地跨界（即使 allow_local，
/// 公网服务器也不能把插件重定向进 localhost）。`#fragment` 部分丢弃。
pub fn validate_redirect(
    prev: &ParsedUrl,
    next: &str,
    policy: &NetPolicy,
) -> Result<ParsedUrl, String> {
    let next = next.trim_matches(|c| c == ' ' || c == '\t');
    if next.is_empty() {
        return Err("重定向 Location 为空".into());
    }
    if next.chars().any(|c| c.is_whitespace() || c.is_control()) || next.contains('\\') {
        return Err("重定向 Location 含空白/控制字符/反斜杠".into());
    }
    let next = next.split('#').next().unwrap_or("");
    if next.is_empty() {
        // 纯 fragment 跳转 = 同文档，视为原 URL（执行器靠跳数上限兜底）。
        return Ok(prev.clone());
    }
    let absolute = if has_scheme_prefix(next) {
        next.to_string()
    } else if let Some(rest) = next.strip_prefix("//") {
        format!("{}://{}", prev.scheme, rest)
    } else if next.starts_with('/') {
        format!("{}{}", prev.origin(), next)
    } else if let Some(query) = next.strip_prefix('?') {
        let path = prev
            .path_and_query
            .split('?')
            .next()
            .unwrap_or("/")
            .to_string();
        format!("{}{}?{}", prev.origin(), path, query)
    } else {
        // 相对路径：相对 prev 路径所在目录，再消解 . / ..
        let (rel_path, query) = match next.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (next, None),
        };
        let prev_path = prev.path_and_query.split('?').next().unwrap_or("/");
        let dir = match prev_path.rfind('/') {
            Some(i) => &prev_path[..=i],
            None => "/",
        };
        let merged = remove_dot_segments(&format!("{dir}{rel_path}"));
        match query {
            Some(q) => format!("{}{}?{}", prev.origin(), merged, q),
            None => format!("{}{}", prev.origin(), merged),
        }
    };
    let parsed = validate_fetch_url(&absolute, policy)?;
    if prev.scheme == "https" && parsed.scheme == "http" {
        return Err("拒绝 https→http 降级重定向".into());
    }
    if prev.is_local != parsed.is_local {
        return Err("拒绝公网↔本地跨界重定向".into());
    }
    Ok(parsed)
}

/// `xxx:` 形式的 scheme 前缀（冒号出现在任何 / ? 之前）。
fn has_scheme_prefix(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    for c in chars {
        if c == ':' {
            return true;
        }
        if !(c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.') {
            return false;
        }
    }
    false
}

/// RFC 3986 remove_dot_segments 的简化版（路径恒以 / 开头）。
fn remove_dot_segments(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    let mut result = format!("/{}", out.join("/"));
    if (path.ends_with('/') || path.ends_with("/.") || path.ends_with("/.."))
        && !result.ends_with('/')
    {
        result.push('/');
    }
    result
}

/// 校验 HTTP method，返回大写规范化形式。
pub fn validate_method(method: &str) -> Result<String, String> {
    let upper = method.trim().to_ascii_uppercase();
    match upper.as_str() {
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" => Ok(upper),
        _ => Err(format!(
            "method {method:?} 不允许（仅 GET/POST/PUT/PATCH/DELETE/HEAD）"
        )),
    }
}

/// 插件可设置的请求头白名单：accept / content-type / authorization /
/// x-* 自定义。host、cookie、content-length、connection、
/// transfer-encoding 等一律拒绝（由 transport 自己管理，插件伪造
/// 会造成请求走私或凭据串扰）。
fn header_allowed(name_lower: &str) -> bool {
    matches!(name_lower, "accept" | "content-type" | "authorization")
        || (name_lower.starts_with("x-") && name_lower.len() > 2)
}

const FORBIDDEN_HEADERS: &[&str] = &[
    "host",
    "cookie",
    "content-length",
    "connection",
    "transfer-encoding",
    "proxy-authorization",
    "te",
    "trailer",
    "upgrade",
    "keep-alive",
];

/// 校验并规范化请求头：名字小写化、值去首尾空白；数量 ≤16，
/// 值 ≤2048 字节且无 CRLF/控制字符，重复头（大小写不敏感）拒绝。
pub fn validate_headers(headers: &[(String, String)]) -> Result<Vec<(String, String)>, String> {
    if headers.len() > MAX_HEADERS {
        return Err(format!("请求头超过 {MAX_HEADERS} 个上限"));
    }
    let mut out: Vec<(String, String)> = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        let name_lower = name.trim().to_ascii_lowercase();
        if name_lower.is_empty()
            || !name_lower
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(format!("请求头名 {name:?} 非法"));
        }
        if FORBIDDEN_HEADERS.contains(&name_lower.as_str()) {
            return Err(format!("请求头 {name_lower} 不允许插件设置"));
        }
        if !header_allowed(&name_lower) {
            return Err(format!(
                "请求头 {name_lower} 不在白名单内（accept/content-type/authorization/x-*）"
            ));
        }
        if out.iter().any(|(n, _)| *n == name_lower) {
            return Err(format!("请求头 {name_lower} 重复"));
        }
        let value = value.trim_matches(|c| c == ' ' || c == '\t');
        if value.is_empty() {
            return Err(format!("请求头 {name_lower} 的值为空"));
        }
        if value.len() > MAX_HEADER_VALUE_LEN {
            return Err(format!(
                "请求头 {name_lower} 的值超过 {MAX_HEADER_VALUE_LEN} 字节上限"
            ));
        }
        if value
            .chars()
            .any(|c| (c.is_control() && c != '\t') || c == '\r' || c == '\n')
        {
            return Err(format!("请求头 {name_lower} 的值含控制字符/CRLF"));
        }
        out.push((name_lower, value.to_string()));
    }
    Ok(out)
}

/// 校验通过、可直接交给 [`execute_fetch`] 的请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedFetchRequest {
    pub method: String,
    pub url: ParsedUrl,
    /// 名字已小写化。
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

/// 一次性校验 method + URL 围栏 + headers + body 上限（256KB；
/// GET/HEAD 不允许带 body）。
pub fn validate_fetch_request(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    policy: &NetPolicy,
) -> Result<ValidatedFetchRequest, String> {
    let method = validate_method(method)?;
    let url = validate_fetch_url(url, policy)?;
    let headers = validate_headers(headers)?;
    let body = match body {
        Some(b) if !b.is_empty() => {
            if method == "GET" || method == "HEAD" {
                return Err(format!("{method} 不允许带 body"));
            }
            if b.len() > MAX_REQUEST_BODY_BYTES {
                return Err(format!(
                    "请求 body 超过 {}KB 上限",
                    MAX_REQUEST_BODY_BYTES / 1024
                ));
            }
            Some(b.to_vec())
        }
        _ => None,
    };
    Ok(ValidatedFetchRequest {
        method,
        url,
        headers,
        body,
    })
}

/// 响应大小校验（transport 限长读的第二道闸）。
pub fn validate_response_size(len: usize) -> Result<(), String> {
    if len > MAX_RESPONSE_BYTES {
        Err(format!(
            "响应超过 {}MB 上限",
            MAX_RESPONSE_BYTES / 1024 / 1024
        ))
    } else {
        Ok(())
    }
}

/// 交给 transport 的一跳请求。transport 必须：不自动跟随重定向、
/// 用 `timeout` 做全局超时、body 限长读 `max_response_bytes + 1`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub timeout: Duration,
    pub max_response_bytes: usize,
}

/// transport 返回的一跳原始响应（状态码原样，含 3xx）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportResponse {
    pub status: u16,
    /// 名字小写化后传入（执行器按小写查 location）。
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// HTTP 执行注入点：父代理用 ureq 实现，测试用闭包/mock 实现。
pub trait FetchTransport {
    fn send(&mut self, req: &TransportRequest) -> Result<TransportResponse, String>;
}

impl<F> FetchTransport for F
where
    F: FnMut(&TransportRequest) -> Result<TransportResponse, String>,
{
    fn send(&mut self, req: &TransportRequest) -> Result<TransportResponse, String> {
        self(req)
    }
}

/// [`execute_fetch`] 的最终结果（已跟随完重定向）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub final_url: ParsedUrl,
    /// 实际跟随的重定向跳数。
    pub redirects: usize,
}

/// 执行 fetch：逐跳发送、逐跳用 [`validate_redirect`] 重验围栏，
/// 最多跟随 [`MAX_REDIRECTS`] 跳。
///
/// 重定向语义：303（及 301/302 的 POST）改 GET 并丢 body/content-type；
/// 307/308 保持 method 与 body；跨源时摘掉 `authorization`
/// （凭据不跟随到新源）。无 Location 的 3xx 原样返回给插件。
pub fn execute_fetch<T: FetchTransport>(
    transport: &mut T,
    request: &ValidatedFetchRequest,
    policy: &NetPolicy,
) -> Result<FetchResponse, String> {
    let mut method = request.method.clone();
    let mut url = request.url.clone();
    let mut headers = request.headers.clone();
    let mut body = request.body.clone();
    let mut redirects = 0usize;

    loop {
        let resp = transport.send(&TransportRequest {
            method: method.clone(),
            url: url.url.clone(),
            headers: headers.clone(),
            body: body.clone(),
            timeout: FETCH_TIMEOUT,
            max_response_bytes: MAX_RESPONSE_BYTES,
        })?;
        if !(100..=599).contains(&resp.status) {
            return Err(format!("transport 返回非法状态码 {}", resp.status));
        }
        validate_response_size(resp.body.len())?;

        let location = resp
            .headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("location"))
            .map(|(_, v)| v.clone());
        let is_redirect = matches!(resp.status, 301 | 302 | 303 | 307 | 308);
        let Some(location) = location.filter(|_| is_redirect) else {
            return Ok(FetchResponse {
                status: resp.status,
                headers: resp.headers,
                body: resp.body,
                final_url: url,
                redirects,
            });
        };
        if redirects >= MAX_REDIRECTS {
            return Err(format!("重定向超过 {MAX_REDIRECTS} 跳上限"));
        }
        let next = validate_redirect(&url, &location, policy)?;
        if !url.same_origin(&next) {
            headers.retain(|(n, _)| n != "authorization");
        }
        let rewrite_to_get = resp.status == 303 && method != "HEAD"
            || matches!(resp.status, 301 | 302) && method == "POST";
        if rewrite_to_get {
            method = "GET".to_string();
            body = None;
            headers.retain(|(n, _)| n != "content-type");
        }
        url = next;
        redirects += 1;
    }
}

// ---------------------------------------------------------------------------
// 3. 限流（滑动窗口）
// ---------------------------------------------------------------------------

/// 每插件一个的滑动窗口限流器：任意 60s 窗口内最多 `max_per_min` 次。
/// `now` 由调用方注入（生产传 `Instant::now()`），便于单测。
/// 被拒绝的调用不占额度。`max_per_min = 0` 表示完全禁用。
#[derive(Debug, Clone)]
pub struct RateLimiter {
    max_per_min: usize,
    hits: VecDeque<Instant>,
}

impl RateLimiter {
    pub fn new(max_per_min: usize) -> Self {
        Self {
            max_per_min,
            hits: VecDeque::new(),
        }
    }

    pub fn max_per_min(&self) -> usize {
        self.max_per_min
    }

    fn prune(&mut self, now: Instant) {
        while let Some(&front) = self.hits.front() {
            match now.checked_duration_since(front) {
                // 恰好 60s 前的记录已滑出窗口。
                Some(age) if age >= Duration::from_secs(60) => {
                    self.hits.pop_front();
                }
                _ => break,
            }
        }
    }

    /// 是否允许本次调用；允许时记账，拒绝时不记账。
    pub fn allow(&mut self, now: Instant) -> bool {
        self.prune(now);
        if self.hits.len() >= self.max_per_min {
            return false;
        }
        self.hits.push_back(now);
        true
    }

    /// 当前窗口内剩余次数（不记账）。
    pub fn remaining(&mut self, now: Instant) -> usize {
        self.prune(now);
        self.max_per_min.saturating_sub(self.hits.len())
    }
}

// ---------------------------------------------------------------------------
// 4. 事件节流（防风暴合并）
// ---------------------------------------------------------------------------

/// 事件投递 key：`plugin + event`。用 \u{1f} 分隔避免拼接歧义
/// （插件 id / 事件名本身不应含控制字符）。
pub fn event_key(plugin: &str, event: &str) -> String {
    format!("{plugin}\u{1f}{event}")
}

/// 事件节流器：同 key 在 `min_interval`（默认 500ms）内的后续事件
/// 不逐个投递，而是合并计数；下一次允许投递时用
/// [`EventThrottle::take_coalesced`] 取走合并数一并告知插件。
/// 首个事件立即投递。宿主若想让合并事件在间隔到期后主动补投，
/// 需自己 tick 检查 `pending_count > 0` 的 key——本结构不持有定时器。
#[derive(Debug, Clone)]
pub struct EventThrottle {
    min_interval: Duration,
    last: HashMap<String, Instant>,
    pending: HashMap<String, u32>,
}

impl Default for EventThrottle {
    fn default() -> Self {
        Self::new()
    }
}

impl EventThrottle {
    /// 默认 500ms 合并窗口。
    pub fn new() -> Self {
        Self::with_interval(EVENT_THROTTLE_DEFAULT)
    }

    pub fn with_interval(min_interval: Duration) -> Self {
        Self {
            min_interval,
            last: HashMap::new(),
            pending: HashMap::new(),
        }
    }

    pub fn min_interval(&self) -> Duration {
        self.min_interval
    }

    /// 本次事件是否立即投递。返回 true 时更新该 key 的投递时刻
    /// （合并计数保留，投递方随后 `take_coalesced` 取走）；
    /// 返回 false 时合并计数 +1。
    pub fn should_deliver(&mut self, key: &str, now: Instant) -> bool {
        match self.last.get(key) {
            Some(&last) => match now.checked_duration_since(last) {
                Some(age) if age >= self.min_interval => {
                    self.last.insert(key.to_string(), now);
                    true
                }
                _ => {
                    *self.pending.entry(key.to_string()).or_insert(0) += 1;
                    false
                }
            },
            None => {
                self.last.insert(key.to_string(), now);
                true
            }
        }
    }

    /// 取走并清零该 key 的合并计数（被合并掉的事件数，不含本次投递）。
    pub fn take_coalesced(&mut self, key: &str) -> u32 {
        self.pending.remove(key).unwrap_or(0)
    }

    /// 该 key 当前待合并计数（不清除）。
    pub fn pending_count(&self, key: &str) -> u32 {
        self.pending.get(key).copied().unwrap_or(0)
    }

    /// 清理早已过节流窗口且无待合并事件的 key，防 HashMap 无界增长。
    /// 宿主可低频调用（如每分钟一次）。
    pub fn prune(&mut self, now: Instant) {
        let interval = self.min_interval;
        let pending = &self.pending;
        self.last.retain(|key, last| {
            pending.contains_key(key)
                || now
                    .checked_duration_since(*last)
                    .map(|age| age < interval)
                    .unwrap_or(true)
        });
    }
}

// ---------------------------------------------------------------------------
// 5. 定时解析（every: / cron 五段子集）
// ---------------------------------------------------------------------------

/// 解析后的定时规格。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleSpec {
    Every {
        /// 实际生效间隔（秒），已钳制到 ≥60。
        interval_secs: u64,
        /// 用户原始声明的间隔（秒）。
        requested_secs: u64,
        /// 是否因小于 60s 被钳制（UI 应提示）。
        clamped: bool,
    },
    Cron(CronSpec),
}

/// cron 五段：分 时 日 月 周。周 0-7（0 与 7 都是周日，内部归一到 0）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronSpec {
    pub minutes: BTreeSet<u32>,
    pub hours: BTreeSet<u32>,
    pub days_of_month: BTreeSet<u32>,
    pub months: BTreeSet<u32>,
    /// 0=周日 … 6=周六。
    pub days_of_week: BTreeSet<u32>,
}

impl ScheduleSpec {
    pub fn parse(raw: &str) -> Result<Self, String> {
        parse_schedule(raw)
    }

    /// 严格晚于 `from_unix_secs` 的下一次触发时刻（Unix 秒）。
    pub fn next_due(&self, from_unix_secs: i64, tz_offset_secs: i64) -> Option<i64> {
        next_due(self, from_unix_secs, tz_offset_secs)
    }
}

/// 解析 schedule 字符串：
/// - `every:30s` / `every:15m` / `every:1h` / `every:2d`
///   （小于 60s 钳制到 60s 并置 `clamped`；上限 366 天）；
/// - cron 五段 `分 时 日 月 周`，每段支持 `*`、`*/n`、逗号列表、
///   `a-b` 范围、`a-b/n` 步长；周 0-7。不支持月/周英文名与 @daily。
pub fn parse_schedule(raw: &str) -> Result<ScheduleSpec, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("schedule 为空".into());
    }
    if let Some(rest) = raw.strip_prefix("every:") {
        return parse_every(rest);
    }
    if raw.starts_with('@') {
        return Err("不支持 @daily 等别名，请用 every: 或 cron 五段".into());
    }
    let fields: Vec<&str> = raw.split_whitespace().collect();
    if fields.len() != 5 {
        return Err(format!(
            "cron 需五段（分 时 日 月 周），收到 {} 段；或用 every:15m 形式",
            fields.len()
        ));
    }
    Ok(ScheduleSpec::Cron(CronSpec {
        minutes: parse_cron_field(fields[0], 0, 59, "分")?,
        hours: parse_cron_field(fields[1], 0, 23, "时")?,
        days_of_month: parse_cron_field(fields[2], 1, 31, "日")?,
        months: parse_cron_field(fields[3], 1, 12, "月")?,
        days_of_week: parse_cron_field(fields[4], 0, 7, "周")?
            .into_iter()
            .map(|d| if d == 7 { 0 } else { d })
            .collect(),
    }))
}

fn parse_every(rest: &str) -> Result<ScheduleSpec, String> {
    let rest = rest.trim();
    let (num, unit_secs) = match rest.chars().last() {
        Some('s') => (&rest[..rest.len() - 1], 1u64),
        Some('m') => (&rest[..rest.len() - 1], 60),
        Some('h') => (&rest[..rest.len() - 1], 3600),
        Some('d') => (&rest[..rest.len() - 1], 86400),
        _ => {
            return Err(format!(
                "every: 需带单位 s/m/h/d，如 every:15m（收到 {rest:?}）"
            ))
        }
    };
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("every: 数值 {num:?} 非法（只允许正整数）"));
    }
    let n: u64 = num.parse().map_err(|_| "every: 数值过大".to_string())?;
    if n == 0 {
        return Err("every: 间隔不能为 0".into());
    }
    let requested = n.checked_mul(unit_secs).ok_or("every: 间隔过大")?;
    if requested > 366 * 86400 {
        return Err("every: 间隔上限 366 天".into());
    }
    let clamped = requested < MIN_SCHEDULE_INTERVAL_SECS;
    Ok(ScheduleSpec::Every {
        interval_secs: requested.max(MIN_SCHEDULE_INTERVAL_SECS),
        requested_secs: requested,
        clamped,
    })
}

fn parse_cron_field(field: &str, min: u32, max: u32, label: &str) -> Result<BTreeSet<u32>, String> {
    let mut set = BTreeSet::new();
    for item in field.split(',') {
        if item.is_empty() {
            return Err(format!("cron {label}段 {field:?} 含空项"));
        }
        let (range, step) = match item.split_once('/') {
            Some((r, s)) => {
                if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(format!("cron {label}段步长 {s:?} 非法"));
                }
                let step: u32 = s.parse().map_err(|_| "cron 步长过大".to_string())?;
                if step == 0 {
                    return Err(format!("cron {label}段步长不能为 0"));
                }
                (r, step)
            }
            None => (item, 1),
        };
        let (lo, hi) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            (
                parse_cron_num(a, min, max, label)?,
                parse_cron_num(b, min, max, label)?,
            )
        } else {
            if item.contains('/') {
                return Err(format!("cron {label}段 {item:?} 步长只能跟在 * 或 a-b 后"));
            }
            let v = parse_cron_num(range, min, max, label)?;
            (v, v)
        };
        if lo > hi {
            return Err(format!("cron {label}段范围 {range:?} 起始大于结束"));
        }
        let mut v = lo;
        while v <= hi {
            set.insert(v);
            v += step;
        }
    }
    if set.is_empty() {
        return Err(format!("cron {label}段 {field:?} 为空"));
    }
    Ok(set)
}

fn parse_cron_num(s: &str, min: u32, max: u32, label: &str) -> Result<u32, String> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "cron {label}段 {s:?} 非法（只允许数字，不支持 JAN/MON 等英文名）"
        ));
    }
    let v: u32 = s.parse().map_err(|_| "cron 数值过大".to_string())?;
    if v < min || v > max {
        return Err(format!("cron {label}段 {v} 超出 {min}-{max}"));
    }
    Ok(v)
}

/// 严格晚于 `from_unix_secs` 的下一次触发时刻（Unix 秒），无则 None。
///
/// - `Every`：`from + interval_secs`（与时区无关）。
/// - `Cron`：按 `tz_offset_secs`（本地时区相对 UTC 的偏移秒数，
///   如东八区 28800）把字段解释为本地墙钟时间。固定偏移、不处理
///   夏令时跳变——宿主应在每次计算时传当前偏移。
///   日/周语义遵循标准 cron：两段都受限时取「或」，一段为全集
///   （`*`、`*/1`、`1-31` 等）时由另一段决定。搜索上限约 10 年，
///   如 `0 0 31 2 *` 这种永不触发的规格返回 None。
/// - `tz_offset_secs` 超出 ±14h 视为非法，返回 None。
pub fn next_due(spec: &ScheduleSpec, from_unix_secs: i64, tz_offset_secs: i64) -> Option<i64> {
    if !(-14 * 3600..=14 * 3600).contains(&tz_offset_secs) {
        return None;
    }
    match spec {
        ScheduleSpec::Every { interval_secs, .. } => {
            from_unix_secs.checked_add(*interval_secs as i64)
        }
        ScheduleSpec::Cron(cron) => cron_next_due(cron, from_unix_secs, tz_offset_secs),
    }
}

fn cron_next_due(cron: &CronSpec, from_unix_secs: i64, tz_offset_secs: i64) -> Option<i64> {
    let local_from = from_unix_secs.checked_add(tz_offset_secs)?;
    let start_day = local_from.div_euclid(86400);
    let dom_restricted = cron.days_of_month.len() < 31;
    let dow_restricted = cron.days_of_week.len() < 7;
    // 约 10 年：覆盖闰年 2/29 的最长间隔（含非闰世纪年）。
    for day_offset in 0..=3662i64 {
        let day = start_day + day_offset;
        let (_, month, dom) = civil_from_days(day);
        if !cron.months.contains(&month) {
            continue;
        }
        let dom_match = cron.days_of_month.contains(&dom);
        // 1970-01-01 是周四（dow=4）。
        let dow = (day.rem_euclid(7) + 4).rem_euclid(7) as u32;
        let dow_match = cron.days_of_week.contains(&dow);
        let day_match = match (dom_restricted, dow_restricted) {
            (true, true) => dom_match || dow_match,
            (true, false) => dom_match,
            (false, true) => dow_match,
            (false, false) => true,
        };
        if !day_match {
            continue;
        }
        for &hour in &cron.hours {
            for &minute in &cron.minutes {
                let candidate_local = day * 86400 + hour as i64 * 3600 + minute as i64 * 60;
                let candidate_utc = candidate_local - tz_offset_secs;
                if candidate_utc > from_unix_secs {
                    return Some(candidate_utc);
                }
            }
        }
    }
    None
}

/// days since 1970-01-01 → (year, month, day)。Howard Hinnant 算法，
/// 对负数（1970 前）同样成立。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097); // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

// ---------------------------------------------------------------------------
// 6. 用量日志（环形保留最近 N 条）
// ---------------------------------------------------------------------------

/// 一条 host API 调用记录（network.fetch / clipboard / ai.complete 等）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageEntry {
    pub plugin: String,
    pub method: String,
    pub ok: bool,
    /// 人类可读细节（如 `GET api.example.com 200` 或错误原因），
    /// 记录时截断到 512 字符防无界增长；切勿写入凭据/正文。
    pub detail: String,
    pub unix_secs: i64,
}

/// 内存用量日志：`VecDeque` 环形保留最近 [`USAGE_LOG_CAPACITY`] 条
/// （默认 200），供设置页「插件用量」展示。不落盘，重启即清。
#[derive(Debug, Clone)]
pub struct UsageLog {
    entries: VecDeque<UsageEntry>,
    capacity: usize,
}

impl Default for UsageLog {
    fn default() -> Self {
        Self::new()
    }
}

impl UsageLog {
    pub fn new() -> Self {
        Self::with_capacity(USAGE_LOG_CAPACITY)
    }

    /// `capacity = 0` 表示不保留任何记录。
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            capacity,
        }
    }

    pub fn record(&mut self, plugin: &str, method: &str, ok: bool, detail: &str, unix_secs: i64) {
        if self.capacity == 0 {
            return;
        }
        while self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back(UsageEntry {
            plugin: truncate_chars(plugin, 128),
            method: truncate_chars(method, 128),
            ok,
            detail: truncate_chars(detail, 512),
            unix_secs,
        });
    }

    /// 某插件最近 `n` 条，新→旧。`plugin` 为空串表示全部插件。
    pub fn recent(&self, plugin: &str, n: usize) -> Vec<UsageEntry> {
        self.entries
            .iter()
            .rev()
            .filter(|e| plugin.is_empty() || e.plugin == plugin)
            .take(n)
            .cloned()
            .collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars).collect();
    out.push('…');
    out
}

// ---------------------------------------------------------------------------
// 7. 剪贴板策略（纯逻辑，真实 IO 在宿主层）
// ---------------------------------------------------------------------------

/// 剪贴板文本校验：≤256KB（字节）、不含 NUL（部分平台 API 会截断）。
/// 空串允许（写入空串 = 清空剪贴板）。
pub fn validate_clipboard_text(text: &str) -> Result<(), String> {
    validate_clipboard_len(text.len())?;
    if text.contains('\0') {
        return Err("剪贴板文本不允许含 NUL 字符".into());
    }
    Ok(())
}

/// 插件写入剪贴板前的校验。
pub fn validate_clipboard_write(text: &str) -> Result<(), String> {
    validate_clipboard_text(text).map_err(|e| format!("clipboard.write 拒绝：{e}"))
}

/// 宿主读出剪贴板、交给插件前的校验（防超大剪贴板灌爆插件/日志）。
pub fn validate_clipboard_read(text: &str) -> Result<(), String> {
    validate_clipboard_text(text).map_err(|e| format!("clipboard.read 拒绝：{e}"))
}

/// 只有长度信息时的校验（如先看剪贴板字节数再决定读不读）。
pub fn validate_clipboard_len(len: usize) -> Result<(), String> {
    if len > MAX_CLIPBOARD_BYTES {
        Err(format!(
            "剪贴板文本超过 {}KB 上限",
            MAX_CLIPBOARD_BYTES / 1024
        ))
    } else {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 单测（rustc --edition=2021 --test src/plugin_api.rs 独立可跑）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(domains: &[&str]) -> NetPolicy {
        NetPolicy::new(domains.iter().map(|s| s.to_string()).collect())
    }

    fn local_policy() -> NetPolicy {
        NetPolicy::default().with_local(true)
    }

    // ---- 网络围栏 ----

    #[test]
    fn https_ok_and_normalized() {
        let p = policy(&[]);
        let u = validate_fetch_url("https://API.Example.COM./v1/x?q=1", &p).unwrap();
        assert_eq!(u.host, "api.example.com");
        assert_eq!(u.port, 443);
        assert_eq!(u.url, "https://api.example.com/v1/x?q=1");
        let u = validate_fetch_url("https://example.com:443", &p).unwrap();
        assert_eq!(u.path_and_query, "/");
        assert!(u.explicit_port);
        // 公网 IP 字面量在空名单下允许。
        assert!(validate_fetch_url("https://8.8.8.8/dns", &p).is_ok());
        assert!(validate_fetch_url("https://[2606:4700:4700::1111]/dns", &p).is_ok());
    }

    #[test]
    fn scheme_userinfo_and_shape_rejected() {
        let p = policy(&[]);
        for bad in [
            "http://example.com/", // 公网 http
            "ftp://example.com/",
            "javascript:alert(1)",
            "//example.com/path",             // 缺 scheme
            "https://user:pass@example.com/", // userinfo
            "https://user@example.com/",
            "https://example.com/#frag",
            "https://example.com/a b",
            "https://example.com\\@evil.com/",
            "https://example.com/%zz",
            "https://例子.com/", // IDN 裸非 ASCII
            "https:///path",
            "https://example.com:0/",
            "https://example.com:99999/",
            "https://example.com:8443/", // 公网非 443
            "https://exa_mple.com/",
            "https://-bad.com/",
            "https://bad..com/",
        ] {
            assert!(validate_fetch_url(bad, &p).is_err(), "应拒绝 {bad}");
        }
    }

    #[test]
    fn private_and_reserved_ips_rejected() {
        let p = policy(&[]);
        for bad in [
            "https://10.0.0.1/",
            "https://172.16.0.1/",
            "https://172.31.255.255/",
            "https://192.168.1.1/",
            "https://127.0.0.1/",
            "https://169.254.169.254/latest/meta-data/", // 云元数据
            "https://0.0.0.0/",
            "https://100.64.0.1/",
            "https://224.0.0.1/",
            "https://255.255.255.255/",
            "https://[::1]/",
            "https://[::]/",
            "https://[fd00::1]/",
            "https://[fe80::1]/",
            "https://[ff02::1]/",
            "https://[::ffff:127.0.0.1]/", // v4-mapped 绕过
            "https://[::ffff:192.168.0.1]/",
            "https://localhost/",
            "https://foo.localhost/",
        ] {
            assert!(validate_fetch_url(bad, &p).is_err(), "应拒绝 {bad}");
        }
        // 172.32 不在 172.16/12 内，是公网。
        assert!(validate_fetch_url("https://172.32.0.1/", &p).is_ok());
    }

    #[test]
    fn numeric_ip_obfuscation_rejected() {
        let p = policy(&[]);
        for bad in [
            "https://2130706433/", // 127.0.0.1 整数形
            "https://0x7f000001/", // 十六进制
            "https://0177.0.0.1/", // 八进制式前导零
            "https://127.1/",      // 缩写形
            "https://127.0.1/",
            "https://3232235521/", // 192.168.0.1 整数形
        ] {
            assert!(validate_fetch_url(bad, &p).is_err(), "应拒绝 {bad}");
        }
    }

    #[test]
    fn allow_local_only_localhost_any_port() {
        let p = local_policy();
        for ok in [
            "http://localhost:8080/dev",
            "http://127.0.0.1:3000/",
            "http://127.0.0.5:3000/",
            "http://[::1]:5173/",
            "https://localhost:8443/",
            "http://app.localhost:9000/",
        ] {
            let u = validate_fetch_url(ok, &p).unwrap_or_else(|e| panic!("{ok}: {e}"));
            assert!(u.is_local, "{ok}");
        }
        for bad in [
            "http://192.168.1.10:8080/", // allow_local 不放行内网
            "http://10.0.0.5/",
            "http://example.com/",       // 公网仍须 https
            "https://example.com:8443/", // 公网仍只许 443
            "https://[::ffff:192.168.0.1]/",
        ] {
            assert!(validate_fetch_url(bad, &p).is_err(), "应拒绝 {bad}");
        }
    }

    #[test]
    fn allowlist_exact_and_wildcard() {
        let p = policy(&["api.example.com", "*.cdn.example.org", "8.8.8.8"]);
        assert!(validate_fetch_url("https://api.example.com/v1", &p).is_ok());
        assert!(validate_fetch_url("https://a.cdn.example.org/x", &p).is_ok());
        assert!(validate_fetch_url("https://a.b.cdn.example.org/x", &p).is_ok());
        assert!(validate_fetch_url("https://8.8.8.8/", &p).is_ok());
        for bad in [
            "https://example.com/",         // 精确模式不含父域
            "https://sub.api.example.com/", // 精确模式不含子域
            "https://cdn.example.org/",     // 通配不含 apex
            "https://badcdn.example.org/",
            "https://evil-example.com/",
            "https://8.8.4.4/", // IP 只精确匹配
        ] {
            assert!(validate_fetch_url(bad, &p).is_err(), "应拒绝 {bad}");
        }
        // 白名单含非法模式 -> fail closed。
        let broken = policy(&["https://api.example.com"]);
        assert!(validate_fetch_url("https://api.example.com/", &broken).is_err());
        // allow_local 下 localhost 豁免白名单（宿主显式通道）。
        let p2 = policy(&["api.example.com"]).with_local(true);
        assert!(validate_fetch_url("http://localhost:8080/", &p2).is_ok());
    }

    // ---- 域名模式 ----

    #[test]
    fn domain_pattern_validation() {
        assert_eq!(
            validate_domain_pattern("API.Example.com.").unwrap(),
            "api.example.com"
        );
        assert_eq!(
            validate_domain_pattern("*.Example.com").unwrap(),
            "*.example.com"
        );
        assert_eq!(validate_domain_pattern("localhost").unwrap(), "localhost");
        assert_eq!(validate_domain_pattern("8.8.8.8").unwrap(), "8.8.8.8");
        assert_eq!(validate_domain_pattern("[::1]").unwrap(), "::1");
        for bad in [
            "",
            "*",
            "*.com",
            "*.*.example.com",
            "exam ple.com",
            "https://example.com",
            "example.com:443",
            "example.com/path",
            "user@example.com",
            "intranet",
            "例子.com",
            "192.168.1.1", // 内网 IP 声明了也用不了
            "10.0.0.1",
            "*.localhost",
            " example.com",
        ] {
            assert!(validate_domain_pattern(bad).is_err(), "应拒绝 {bad:?}");
        }
        let list = validate_network_domains(&[
            "Example.com".into(),
            "example.com".into(),
            "*.example.com".into(),
        ])
        .unwrap();
        assert_eq!(list, vec!["example.com", "*.example.com"]);
        let too_many: Vec<String> = (0..=MAX_NETWORK_DOMAINS)
            .map(|i| format!("h{i}.example.com"))
            .collect();
        assert!(validate_network_domains(&too_many).is_err());
    }

    // ---- 请求校验 ----

    #[test]
    fn request_validation() {
        let p = policy(&[]);
        let ok = validate_fetch_request(
            "post",
            "https://api.example.com/v1",
            &[
                ("Content-Type".into(), "application/json".into()),
                ("Authorization".into(), "Bearer x".into()),
                ("X-Trace-Id".into(), "abc".into()),
                ("Accept".into(), "application/json".into()),
            ],
            Some(b"{}"),
            &p,
        )
        .unwrap();
        assert_eq!(ok.method, "POST");
        assert_eq!(ok.headers[0].0, "content-type");

        for (method, headers, body) in [
            ("OPTIONS", vec![], None),
            ("GET", vec![("Host".into(), "evil.com".into())], None),
            ("GET", vec![("Cookie".into(), "a=b".into())], None),
            ("GET", vec![("Content-Length".into(), "5".into())], None),
            ("GET", vec![("User-Agent".into(), "x".into())], None), // 不在白名单
            ("GET", vec![("X-A".into(), "1\r\nInjected: y".into())], None),
            (
                "GET",
                vec![("Accept".into(), "a".into()), ("accept".into(), "b".into())],
                None,
            ),
            ("GET", vec![], Some(&b"x"[..])), // GET 带 body
        ] {
            assert!(
                validate_fetch_request(method, "https://api.example.com/", &headers, body, &p)
                    .is_err(),
                "应拒绝 {method} {headers:?}"
            );
        }
        let many: Vec<(String, String)> = (0..=MAX_HEADERS)
            .map(|i| (format!("x-h{i}"), "v".into()))
            .collect();
        assert!(
            validate_fetch_request("GET", "https://api.example.com/", &many, None, &p).is_err()
        );
        let big = vec![0u8; MAX_REQUEST_BODY_BYTES + 1];
        assert!(
            validate_fetch_request("POST", "https://api.example.com/", &[], Some(&big), &p)
                .is_err()
        );
        let long_value = vec![("x-a".into(), "v".repeat(MAX_HEADER_VALUE_LEN + 1))];
        assert!(
            validate_fetch_request("GET", "https://api.example.com/", &long_value, None, &p)
                .is_err()
        );
    }

    // ---- 重定向 ----

    #[test]
    fn redirect_resolution_and_fence() {
        let p = policy(&[]);
        let prev = validate_fetch_url("https://example.com/a/b/c?x=1", &p).unwrap();
        assert_eq!(
            validate_redirect(&prev, "/d/e", &p).unwrap().url,
            "https://example.com/d/e"
        );
        assert_eq!(
            validate_redirect(&prev, "d", &p).unwrap().url,
            "https://example.com/a/b/d"
        );
        assert_eq!(
            validate_redirect(&prev, "../d", &p).unwrap().url,
            "https://example.com/a/d"
        );
        assert_eq!(
            validate_redirect(&prev, "?y=2", &p).unwrap().url,
            "https://example.com/a/b/c?y=2"
        );
        assert_eq!(
            validate_redirect(&prev, "//other.example.org/p", &p)
                .unwrap()
                .host,
            "other.example.org"
        );
        for bad in [
            "http://example.com/downgrade", // https->http 降级
            "https://192.168.1.1/admin",    // 跳内网
            "https://169.254.169.254/",
            "javascript:alert(1)",
            "data:text/html,hi",
            "https://example.com:8443/",
        ] {
            assert!(validate_redirect(&prev, bad, &p).is_err(), "应拒绝 {bad}");
        }
        // allow_local 下公网也不能跳进 localhost。
        let lp = local_policy();
        assert!(validate_redirect(&prev, "http://localhost:8080/admin", &lp).is_err());
        // 白名单对重定向同样生效。
        let wp = policy(&["example.com"]);
        assert!(validate_redirect(&prev, "https://other.example.org/", &wp).is_err());
        assert!(validate_redirect(&prev, "/ok", &wp).is_ok());
    }

    struct MockTransport {
        responses: VecDeque<TransportResponse>,
        seen: Vec<TransportRequest>,
    }

    impl FetchTransport for MockTransport {
        fn send(&mut self, req: &TransportRequest) -> Result<TransportResponse, String> {
            self.seen.push(req.clone());
            self.responses
                .pop_front()
                .ok_or_else(|| "mock 无更多响应".to_string())
        }
    }

    fn resp(status: u16, location: Option<&str>, body: &[u8]) -> TransportResponse {
        TransportResponse {
            status,
            headers: location
                .map(|l| vec![("location".to_string(), l.to_string())])
                .unwrap_or_default(),
            body: body.to_vec(),
        }
    }

    #[test]
    fn execute_fetch_redirect_rules() {
        let p = policy(&[]);
        // 跨源 302：摘 authorization；POST->GET 丢 body/content-type。
        let req = validate_fetch_request(
            "POST",
            "https://api.example.com/submit",
            &[
                ("authorization".into(), "Bearer secret".into()),
                ("content-type".into(), "application/json".into()),
            ],
            Some(b"{}"),
            &p,
        )
        .unwrap();
        let mut mock = MockTransport {
            responses: VecDeque::from([
                resp(302, Some("https://other.example.org/done"), b""),
                resp(200, None, b"ok"),
            ]),
            seen: Vec::new(),
        };
        let out = execute_fetch(&mut mock, &req, &p).unwrap();
        assert_eq!(out.status, 200);
        assert_eq!(out.redirects, 1);
        assert_eq!(out.final_url.host, "other.example.org");
        let second = &mock.seen[1];
        assert_eq!(second.method, "GET");
        assert!(second.body.is_none());
        assert!(second.headers.iter().all(|(n, _)| n != "authorization"));
        assert!(second.headers.iter().all(|(n, _)| n != "content-type"));
        assert_eq!(second.timeout, FETCH_TIMEOUT);
        assert_eq!(second.max_response_bytes, MAX_RESPONSE_BYTES);

        // 同源 307：保持 method/body/authorization。
        let mut mock = MockTransport {
            responses: VecDeque::from([resp(307, Some("/v2/submit"), b""), resp(201, None, b"")]),
            seen: Vec::new(),
        };
        let out = execute_fetch(&mut mock, &req, &p).unwrap();
        assert_eq!(out.status, 201);
        assert_eq!(mock.seen[1].method, "POST");
        assert_eq!(mock.seen[1].body.as_deref(), Some(&b"{}"[..]));
        assert!(mock.seen[1]
            .headers
            .iter()
            .any(|(n, _)| n == "authorization"));

        // 跳向内网被围栏拦截，transport 只被调用一次。
        let mut mock = MockTransport {
            responses: VecDeque::from([resp(302, Some("https://192.168.1.1/"), b"")]),
            seen: Vec::new(),
        };
        assert!(execute_fetch(&mut mock, &req, &p).is_err());
        assert_eq!(mock.seen.len(), 1);

        // 无 Location 的 3xx 原样返回。
        let mut mock = MockTransport {
            responses: VecDeque::from([resp(304, None, b"")]),
            seen: Vec::new(),
        };
        assert_eq!(execute_fetch(&mut mock, &req, &p).unwrap().status, 304);
    }

    #[test]
    fn execute_fetch_limits() {
        let p = policy(&[]);
        let req = validate_fetch_request("GET", "https://example.com/", &[], None, &p).unwrap();
        // 重定向环：最多 3 跳后报错。
        let mut mock = MockTransport {
            responses: VecDeque::from([
                resp(302, Some("/loop"), b""),
                resp(302, Some("/loop"), b""),
                resp(302, Some("/loop"), b""),
                resp(302, Some("/loop"), b""),
                resp(200, None, b"never"),
            ]),
            seen: Vec::new(),
        };
        assert!(execute_fetch(&mut mock, &req, &p).is_err());
        assert_eq!(mock.seen.len(), MAX_REDIRECTS + 1);
        // 响应超 1MB。
        let big = vec![0u8; MAX_RESPONSE_BYTES + 1];
        let mut mock = MockTransport {
            responses: VecDeque::from([resp(200, None, &big)]),
            seen: Vec::new(),
        };
        assert!(execute_fetch(&mut mock, &req, &p).is_err());
        // 闭包 transport 也能用。
        let mut closure = |_req: &TransportRequest| Ok(resp(200, None, b"hi"));
        assert_eq!(execute_fetch(&mut closure, &req, &p).unwrap().body, b"hi");
    }

    // ---- 限流 ----

    #[test]
    fn rate_limiter_sliding_window() {
        let t0 = Instant::now();
        let mut rl = RateLimiter::new(3);
        assert!(rl.allow(t0));
        assert!(rl.allow(t0 + Duration::from_secs(10)));
        assert!(rl.allow(t0 + Duration::from_secs(20)));
        assert!(!rl.allow(t0 + Duration::from_secs(30)));
        assert_eq!(rl.remaining(t0 + Duration::from_secs(30)), 0);
        // 被拒绝不占额度；t0 的记录在 t0+60 滑出窗口。
        assert!(rl.allow(t0 + Duration::from_secs(60)));
        assert!(!rl.allow(t0 + Duration::from_secs(61)));
        assert!(rl.allow(t0 + Duration::from_secs(70)));
        let mut zero = RateLimiter::new(0);
        assert!(!zero.allow(t0));
    }

    // ---- 事件节流 ----

    #[test]
    fn event_throttle_coalesces() {
        let t0 = Instant::now();
        let mut th = EventThrottle::new();
        let key = event_key("plugin.a", "vault.changed");
        assert!(th.should_deliver(&key, t0));
        assert!(!th.should_deliver(&key, t0 + Duration::from_millis(100)));
        assert!(!th.should_deliver(&key, t0 + Duration::from_millis(499)));
        assert_eq!(th.pending_count(&key), 2);
        // 不同 key 互不影响。
        assert!(th.should_deliver(&event_key("plugin.b", "vault.changed"), t0));
        // 500ms 后可再投递，合并计数可取走且清零。
        assert!(th.should_deliver(&key, t0 + Duration::from_millis(500)));
        assert_eq!(th.take_coalesced(&key), 2);
        assert_eq!(th.take_coalesced(&key), 0);
        th.prune(t0 + Duration::from_secs(10));
        assert!(th.should_deliver(&key, t0 + Duration::from_secs(10)));
    }

    // ---- 定时 ----

    #[test]
    fn schedule_every_parse_and_clamp() {
        assert_eq!(
            parse_schedule("every:15m").unwrap(),
            ScheduleSpec::Every {
                interval_secs: 900,
                requested_secs: 900,
                clamped: false
            }
        );
        assert_eq!(
            parse_schedule("every:1h").unwrap(),
            ScheduleSpec::Every {
                interval_secs: 3600,
                requested_secs: 3600,
                clamped: false
            }
        );
        // 小于 60s 钳制并标注。
        assert_eq!(
            parse_schedule("every:30s").unwrap(),
            ScheduleSpec::Every {
                interval_secs: 60,
                requested_secs: 30,
                clamped: true
            }
        );
        for bad in [
            "every:0m",
            "every:15",
            "every:-5m",
            "every:1.5h",
            "every:10000d",
            "@daily",
            "",
        ] {
            assert!(parse_schedule(bad).is_err(), "应拒绝 {bad:?}");
        }
        let spec = parse_schedule("every:15m").unwrap();
        assert_eq!(next_due(&spec, 1_000_000, 0), Some(1_000_900));
        assert_eq!(next_due(&spec, 1_000_000, 28800), Some(1_000_900)); // 与时区无关
    }

    #[test]
    fn schedule_cron_parse_errors() {
        for bad in [
            "* * * *",     // 四段
            "0 0 * * * *", // 六段（不支持秒）
            "60 * * * *",  // 分越界
            "* 24 * * *",  // 时越界
            "* * 0 * *",   // 日从 1 起
            "* * * 13 *",  // 月越界
            "* * * * 8",   // 周越界
            "*/0 * * * *", // 步长 0
            "5-1 * * * *", // 范围反转
            "0 9 * * MON", // 不支持英文名
            "0,,1 * * * *",
        ] {
            assert!(parse_schedule(bad).is_err(), "应拒绝 {bad:?}");
        }
        let spec = parse_schedule("0,30 9-17/2 * * 1-5").unwrap();
        match spec {
            ScheduleSpec::Cron(c) => {
                assert_eq!(c.minutes, BTreeSet::from([0, 30]));
                assert_eq!(c.hours, BTreeSet::from([9, 11, 13, 15, 17]));
                assert_eq!(c.days_of_week, BTreeSet::from([1, 2, 3, 4, 5]));
            }
            _ => panic!("应为 cron"),
        }
    }

    #[test]
    fn schedule_cron_next_due_known_timestamps() {
        // 2026-12-23 00:00:00 UTC（周三）。
        let wed = 1_797_984_000i64;
        let daily9 = parse_schedule("0 9 * * *").unwrap();
        assert_eq!(next_due(&daily9, wed, 0), Some(wed + 9 * 3600));
        // 严格晚于：正好在触发点则取下一天。
        assert_eq!(next_due(&daily9, wed + 9 * 3600, 0), Some(wed + 33 * 3600));
        // 东八区 9 点：wed 是上海 08:00，当天 09:00 = wed+1h。
        assert_eq!(next_due(&daily9, wed, 28800), Some(wed + 3600));
        // 每周一 9 点：下周一 2026-12-28。
        let mon9 = parse_schedule("0 9 * * 1").unwrap();
        assert_eq!(next_due(&mon9, wed, 0), Some(wed + 5 * 86400 + 9 * 3600));
        // 周 7 与 0 同为周日：2026-12-27。
        for spec in ["0 0 * * 7", "0 0 * * 0"] {
            let s = parse_schedule(spec).unwrap();
            assert_eq!(next_due(&s, wed, 0), Some(wed + 4 * 86400), "{spec}");
        }
        // */15 分钟步长。
        let quarter = parse_schedule("*/15 * * * *").unwrap();
        assert_eq!(next_due(&quarter, wed, 0), Some(wed + 900));
        // 日/周都受限取或：12 月 25 日（周五）或 12 月的周一，先到 25 日。
        let or_spec = parse_schedule("0 0 25 12 1").unwrap();
        assert_eq!(next_due(&or_spec, wed, 0), Some(1_798_156_800)); // 2026-12-25 UTC
                                                                     // 元旦。
        let new_year = parse_schedule("0 0 1 1 *").unwrap();
        assert_eq!(next_due(&new_year, 1_798_156_800, 0), Some(1_798_761_600)); // 2027-01-01
                                                                                // 闰年 2/29：从 2024-01-01 起。
        let leap = parse_schedule("0 0 29 2 *").unwrap();
        assert_eq!(next_due(&leap, 1_704_067_200, 0), Some(1_709_164_800)); // 2024-02-29
                                                                            // 永不触发。
        let never = parse_schedule("0 0 31 2 *").unwrap();
        assert_eq!(next_due(&never, wed, 0), None);
        // 非法时区偏移。
        assert_eq!(next_due(&daily9, wed, 100_000), None);
    }

    // ---- 用量日志 ----

    #[test]
    fn usage_log_cap_and_recent() {
        let mut log = UsageLog::new();
        for i in 0..250 {
            log.record(
                if i % 2 == 0 { "plugin.a" } else { "plugin.b" },
                "network.fetch",
                i % 3 != 0,
                &format!("call {i}"),
                1_000 + i,
            );
        }
        assert_eq!(log.len(), USAGE_LOG_CAPACITY);
        let recent = log.recent("plugin.a", 3);
        assert_eq!(recent.len(), 3);
        assert_eq!(recent[0].detail, "call 248"); // 新→旧
        assert_eq!(recent[1].detail, "call 246");
        assert_eq!(log.recent("", 1)[0].detail, "call 249"); // 空插件名=全部
        assert!(log.recent("plugin.zzz", 5).is_empty());
        // detail 截断。
        let mut small = UsageLog::with_capacity(2);
        small.record("p", "m", true, &"x".repeat(1000), 0);
        assert_eq!(small.recent("p", 1)[0].detail.chars().count(), 513);
        small.record("p", "m", true, "a", 1);
        small.record("p", "m", true, "b", 2);
        assert_eq!(small.len(), 2);
        assert_eq!(small.recent("p", 2)[1].detail, "a");
    }

    // ---- 剪贴板 ----

    #[test]
    fn clipboard_limits() {
        assert!(validate_clipboard_write("hello\nworld").is_ok());
        assert!(validate_clipboard_write("").is_ok());
        assert!(validate_clipboard_read(&"x".repeat(MAX_CLIPBOARD_BYTES)).is_ok());
        assert!(validate_clipboard_write(&"x".repeat(MAX_CLIPBOARD_BYTES + 1)).is_err());
        assert!(validate_clipboard_read("a\0b").is_err());
        assert!(validate_clipboard_len(MAX_CLIPBOARD_BYTES).is_ok());
        assert!(validate_clipboard_len(MAX_CLIPBOARD_BYTES + 1).is_err());
    }
}
