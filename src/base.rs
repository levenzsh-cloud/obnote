//! Bases 式数据库视图（`.base` 文件）纯逻辑：YAML 子集解析、过滤/公式表达式
//! 安全求值、排序与分组。兼容 Obsidian Bases 语法子集，无任意代码执行。
//!
//! YAML 子集：缩进 map、`- ` list、裸/引号标量、行内列表 `[a, b]`、行内 map
//! `{k: v}`、`#` 注释。锚点/别名/块标量不支持，遇到报错并带行号。
//! 未知顶层键忽略（兼容 Obsidian 其他字段）；未知 view type 跳过该视图，
//! 若一个视图都不剩则给默认 table 视图。`columnWidths` 是 ObNote 扩展字段
//! （Obsidian Bases 无此字段，写回时保留、读入时识别）。
//!
//! 表达式语言（过滤与公式共用同一求值器）：
//! - 字面量：字符串 `"..."` / `'...'`、数字、`true`/`false`/`null`
//! - 属性引用：裸标识符（可含中文/下划线，先查属性再查公式）、
//!   `note.<名>`、`formula.<名>`、`tags`（列表）、
//!   `file.name/folder/path/ext/size/mtime/ctime/tags`
//! - 比较 `== != < <= > >=`、逻辑 `&& || !`、算术 `+ - * / %` 与括号；
//!   `+` 对字符串拼接，日期-日期=天数，日期±数字=日期
//! - 方法：`file.inFolder("x")`（含子文件夹）、`file.hasTag("x")`（含嵌套标签）、
//!   `file.hasLink("目标")`、`tags.contains("x")`、字符串
//!   `contains/startsWith/endsWith/lower/upper/trim/replace/length`、
//!   列表 `contains/length/join/first/last`、日期 `year/month/day`、
//!   数字 `.days`（恒等，配合 `(date(due)-today()).days`）
//! - 函数：`today()`、`now()`、`date(x)`、`if(cond,a,b)`、`round(x[,n])`、
//!   `abs/floor/ceil/min/max`、`isEmpty(x)`、`length(x)`、`number(x)`、`string(x)`
//! - 属性缺失 = Null 不报错；Null 参与算术/方法调用传播为 Null；
//!   除零/类型错误在公式返回 Err、过滤中视为不匹配。表达式长度、
//!   嵌套深度、公式互相引用深度均有上限。
//! - `today()`/`now()` 与 `file.mtime/ctime` 按 UTC 计算（纯 std 无本地时区）。
//!
//! Relation + rollup（借鉴 quiet-md 的 lookup/rollup 设计，自研实现；
//! quiet 为 MIT）：relation 存在 Properties 的链接列表里
//! （`任务: ["[[任务A]]", "[[任务B]]"]`，行即笔记、文件即真相不变），
//! `.base` 的 `properties.<名>.relation` 声明目标集（folder 和/或
//! filter 表达式）供编辑器选候选；公式里 `rollup("任务","done","checked")`
//! 经 relation 聚合目标笔记属性，`rollupIncoming("项目","hours","sum")`
//! 反向聚合「哪些笔记的 relation 指向我」——反向关系派生计算、不写文件，
//! 双向一致由构造保证。聚合：count/sum/avg/min/max/earliest/latest/
//! checked/list/unique/join。视图 `summaries: {列: 聚合}` 给列页脚统计。

use crate::properties::PropValue;
use std::cmp::Ordering;
use std::collections::BTreeMap;

/// 一篇笔记供查询用的数据快照（由常驻索引填充）。
#[derive(Debug, Clone, PartialEq)]
pub struct NoteData {
    /// 相对路径，如 `项目/GPUI 复刻计划.md`
    pub rel_path: String,
    /// 文件名无扩展名
    pub title: String,
    /// 父目录相对路径，根目录为 `""`
    pub folder: String,
    /// 标签，无 `#` 前缀
    pub tags: Vec<String>,
    pub props: BTreeMap<String, PropValue>,
    /// 出链目标（已解析 rel_path 或原始目标均可，关系查询按包含/标题判断）
    pub links: Vec<String>,
    /// unix 秒
    pub mtime: Option<i64>,
    pub ctime: Option<i64>,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewKind {
    Table,
    Board,
    Cards,
    Calendar,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SortSpec {
    pub property: String,
    pub descending: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BaseView {
    pub kind: ViewKind,
    pub name: String,
    /// 列：属性名，或 file.name / file.folder / file.mtime / file.ctime /
    /// file.size / formula.<名>
    pub columns: Vec<String>,
    pub sort: Vec<SortSpec>,
    pub group_by: Option<String>,
    /// 列宽（px），key=列名（ObNote 扩展字段 columnWidths）
    pub column_widths: BTreeMap<String, f64>,
    /// 列页脚统计：列名 -> 聚合名（count/sum/avg/min/max/checked…，
    /// ObNote 扩展字段 summaries）
    pub summaries: BTreeMap<String, String>,
    /// 日历视图字段（ObNote 扩展：dateField/endField/titleField/
    /// colorField）。date_field 缺省自动探测 due/date/start；
    /// 可为 formula.<名>（只读，不可拖拽改期）。
    pub date_field: Option<String>,
    pub end_field: Option<String>,
    pub title_field: Option<String>,
    pub color_field: Option<String>,
    /// 日历显示模式 month/week/day（`mode:`，UI 切换后保守写回）。
    pub calendar_mode: Option<String>,
    /// 未知视图键的原始 YAML 行（相对缩进，写回时原样保留，
    /// 不破坏 Obsidian/未来版本的扩展字段）。
    pub extra: Vec<String>,
}

impl Default for BaseView {
    fn default() -> Self {
        BaseView {
            kind: ViewKind::Table,
            name: String::new(),
            columns: Vec::new(),
            sort: Vec::new(),
            group_by: None,
            column_widths: BTreeMap::new(),
            summaries: BTreeMap::new(),
            date_field: None,
            end_field: None,
            title_field: None,
            color_field: None,
            calendar_mode: None,
            extra: Vec::new(),
        }
    }
}

/// Relation 列声明（properties.<名>.relation）：目标候选集。
/// 数据本身存在笔记 Properties 的链接列表里，这里只声明编辑器
/// 选候选的范围；未声明的链接属性也能 rollup，只是无候选约束。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RelationDef {
    pub folder: Option<String>,
    pub filter: Option<Filter>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Filter {
    Expr(String),
    And(Vec<Filter>),
    Or(Vec<Filter>),
    /// 列表中任一成立即不匹配（Obsidian `not:` 语义）
    Not(Vec<Filter>),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BaseDef {
    pub filters: Option<Filter>,
    /// 公式名 -> 表达式，保序
    pub formulas: Vec<(String, String)>,
    /// properties.<k>.displayName
    pub display_names: BTreeMap<String, String>,
    /// properties.<k>.relation
    pub relations: BTreeMap<String, RelationDef>,
    pub views: Vec<BaseView>,
    /// 未知顶层键的原始 YAML 行（写回时原样保留）。
    pub extra: Vec<String>,
}

// ---------------------------------------------------------------------------
// 日期工具（纯 std，Howard Hinnant civil 算法）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
struct DateVal {
    /// 距 1970-01-01 的天数
    days: i64,
    /// 当天秒数；None 表示纯日期
    secs: Option<i64>,
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 解析 `YYYY-MM-DD` / `YYYY/MM/DD`，可带 `T` 或空格分隔的 `HH:MM[:SS]`。
fn parse_date_str(s: &str) -> Option<DateVal> {
    let s = s.trim();
    let (date_part, time_part) = match s.find(['T', ' ']) {
        Some(i) => (&s[..i], Some(s[i + 1..].trim())),
        None => (s, None),
    };
    let parts: Vec<&str> = date_part.split(['-', '/']).collect();
    if parts.len() != 3 {
        return None;
    }
    let y: i64 = parts[0].parse().ok()?;
    let m: i64 = parts[1].parse().ok()?;
    let d: i64 = parts[2].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || parts[0].len() != 4 {
        return None;
    }
    let days = days_from_civil(y, m, d);
    if civil_from_days(days) != (y, m, d) {
        return None; // 如 2026-02-30
    }
    let secs = match time_part {
        None | Some("") => None,
        Some(t) => {
            let t = t.trim_end_matches('Z');
            let tp: Vec<&str> = t.split(':').collect();
            if tp.len() < 2 || tp.len() > 3 {
                return None;
            }
            let hh: i64 = tp[0].parse().ok()?;
            let mm: i64 = tp[1].parse().ok()?;
            let ss: i64 = if tp.len() == 3 {
                tp[2].parse::<f64>().ok()? as i64
            } else {
                0
            };
            if !(0..24).contains(&hh) || !(0..60).contains(&mm) || !(0..60).contains(&ss) {
                return None;
            }
            Some(hh * 3600 + mm * 60 + ss)
        }
    };
    Some(DateVal { days, secs })
}

fn format_date(v: DateVal) -> String {
    let (y, m, d) = civil_from_days(v.days);
    match v.secs {
        None => format!("{y:04}-{m:02}-{d:02}"),
        Some(s) => format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
            s / 3600,
            (s % 3600) / 60,
            s % 60
        ),
    }
}

fn date_from_unix(secs: i64) -> DateVal {
    DateVal {
        days: secs.div_euclid(86400),
        secs: Some(secs.rem_euclid(86400)),
    }
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// 内部值
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Val {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Date(DateVal),
    List(Vec<String>),
}

impl Val {
    fn from_prop(p: &PropValue) -> Val {
        match p {
            PropValue::Null => Val::Null,
            PropValue::Text(s) | PropValue::Link(s) => Val::Str(s.clone()),
            PropValue::Number(n) => Val::Num(*n),
            PropValue::Bool(b) => Val::Bool(*b),
            PropValue::Date(s) | PropValue::DateTime(s) => match parse_date_str(s) {
                Some(d) => Val::Date(d),
                None => Val::Str(s.clone()),
            },
            PropValue::List(items) => Val::List(items.clone()),
        }
    }

    fn to_prop(&self) -> PropValue {
        match self {
            Val::Null => PropValue::Null,
            Val::Bool(b) => PropValue::Bool(*b),
            Val::Num(n) => PropValue::Number(*n),
            Val::Str(s) => PropValue::Text(s.clone()),
            Val::Date(d) => {
                if d.secs.is_some() {
                    PropValue::DateTime(format_date(*d))
                } else {
                    PropValue::Date(format_date(*d))
                }
            }
            Val::List(items) => PropValue::List(items.clone()),
        }
    }

    fn display(&self) -> String {
        match self {
            Val::Null => String::new(),
            Val::Bool(b) => b.to_string(),
            Val::Num(n) => fmt_num(*n),
            Val::Str(s) => s.clone(),
            Val::Date(d) => format_date(*d),
            Val::List(items) => items.join(", "),
        }
    }

    fn truthy(&self) -> bool {
        match self {
            Val::Null => false,
            Val::Bool(b) => *b,
            Val::Num(n) => *n != 0.0,
            Val::Str(s) => !s.is_empty(),
            Val::Date(_) => true,
            Val::List(items) => !items.is_empty(),
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            Val::Null => true,
            Val::Str(s) => s.trim().is_empty(),
            Val::List(items) => items.is_empty(),
            _ => false,
        }
    }

    fn as_num(&self) -> Option<f64> {
        match self {
            Val::Num(n) => Some(*n),
            Val::Str(s) => s.trim().parse().ok(),
            _ => None,
        }
    }

    fn as_date(&self) -> Option<DateVal> {
        match self {
            Val::Date(d) => Some(*d),
            Val::Str(s) => parse_date_str(s),
            _ => None,
        }
    }

    fn type_name(&self) -> &'static str {
        match self {
            Val::Null => "空值",
            Val::Bool(_) => "布尔",
            Val::Num(_) => "数字",
            Val::Str(_) => "字符串",
            Val::Date(_) => "日期",
            Val::List(_) => "列表",
        }
    }
}

fn fmt_num(n: f64) -> String {
    if n.is_finite() && n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        let s = format!("{n:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// 排序/比较：类型不同时数字字符串尝试转数字、日期字符串尝试转日期，
/// 否则按字符串。Null 与列表对标量返回 None（不可序）。
fn cmp_vals(a: &Val, b: &Val) -> Option<Ordering> {
    match (a, b) {
        (Val::Null, _) | (_, Val::Null) => None,
        (Val::List(x), Val::List(y)) => Some(x.cmp(y)),
        (Val::List(_), _) | (_, Val::List(_)) => None,
        (Val::Date(x), Val::Date(y)) => {
            Some((x.days, x.secs.unwrap_or(0)).cmp(&(y.days, y.secs.unwrap_or(0))))
        }
        (Val::Date(_), _) | (_, Val::Date(_)) => match (a.as_date(), b.as_date()) {
            (Some(x), Some(y)) => {
                Some((x.days, x.secs.unwrap_or(0)).cmp(&(y.days, y.secs.unwrap_or(0))))
            }
            _ => Some(a.display().cmp(&b.display())),
        },
        (Val::Bool(x), Val::Bool(y)) => Some(x.cmp(y)),
        _ => {
            if let (Some(x), Some(y)) = (a.as_num(), b.as_num()) {
                if matches!(a, Val::Num(_)) || matches!(b, Val::Num(_)) {
                    return x.partial_cmp(&y);
                }
            }
            Some(a.display().cmp(&b.display()))
        }
    }
}

fn eq_vals(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Null, Val::Null) => true,
        (Val::Null, _) | (_, Val::Null) => false,
        // 列表与标量相等 = 包含（如 tags == "项目"）
        (Val::List(items), other) | (other, Val::List(items)) => {
            if let Val::List(other_items) = other {
                items == other_items
            } else {
                items.iter().any(|i| i == &other.display())
            }
        }
        _ => cmp_vals(a, b) == Some(Ordering::Equal),
    }
}

// ---------------------------------------------------------------------------
// 表达式：词法 / 语法 / 求值
// ---------------------------------------------------------------------------

const MAX_EXPR_LEN: usize = 4000;
const MAX_EXPR_DEPTH: usize = 64;
const MAX_FORMULA_DEPTH: usize = 16;

#[derive(Debug, Clone, PartialEq)]
enum Expr {
    Lit(Val),
    Ident(String),
    Call(String, Vec<Expr>),
    /// 后缀成员访问/方法调用：base.member 或 base.member(args)
    Postfix(Box<Expr>, String, Option<Vec<Expr>>),
    Unary(char, Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    Sym(&'static str),
}

fn lex(src: &str) -> Result<Vec<Tok>, String> {
    if src.chars().count() > MAX_EXPR_LEN {
        return Err(format!("表达式过长（上限 {MAX_EXPR_LEN} 字符）"));
    }
    let chars: Vec<char> = src.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        // 数字（含 .5 形式；1.days 的点不吞）
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit()))
        {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i < chars.len()
                && chars[i] == '.'
                && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit())
            {
                i += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let mut j = i + 1;
                if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
                    j += 1;
                }
                if j < chars.len() && chars[j].is_ascii_digit() {
                    i = j;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let text: String = chars[start..i].iter().collect();
            let n: f64 = text
                .parse()
                .map_err(|_| format!("数字字面量无效：{text}"))?;
            toks.push(Tok::Num(n));
            continue;
        }
        // 字符串
        if c == '"' || c == '\'' {
            let quote = c;
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < chars.len() {
                let ch = chars[i];
                if ch == '\\' && quote == '"' && i + 1 < chars.len() {
                    let esc = chars[i + 1];
                    s.push(match esc {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        other => other,
                    });
                    i += 2;
                } else if ch == quote {
                    if quote == '\'' && chars.get(i + 1) == Some(&'\'') {
                        s.push('\'');
                        i += 2;
                    } else {
                        closed = true;
                        i += 1;
                        break;
                    }
                } else {
                    s.push(ch);
                    i += 1;
                }
            }
            if !closed {
                return Err("字符串未闭合".to_string());
            }
            toks.push(Tok::Str(s));
            continue;
        }
        // 标识符（中文/字母/下划线开头）
        if c == '_' || c.is_alphabetic() {
            let start = i;
            while i < chars.len() && (chars[i] == '_' || chars[i].is_alphanumeric()) {
                i += 1;
            }
            toks.push(Tok::Ident(chars[start..i].iter().collect()));
            continue;
        }
        // 符号
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        let sym = match two.as_str() {
            "==" => Some("=="),
            "!=" => Some("!="),
            "<=" => Some("<="),
            ">=" => Some(">="),
            "&&" => Some("&&"),
            "||" => Some("||"),
            _ => None,
        };
        if let Some(s) = sym {
            toks.push(Tok::Sym(s));
            i += 2;
            continue;
        }
        let one = match c {
            '<' => "<",
            '>' => ">",
            '!' => "!",
            '+' => "+",
            '-' => "-",
            '*' => "*",
            '/' => "/",
            '%' => "%",
            '(' => "(",
            ')' => ")",
            ',' => ",",
            '.' => ".",
            _ => return Err(format!("表达式中有无法识别的字符「{c}」")),
        };
        toks.push(Tok::Sym(one));
        i += 1;
    }
    Ok(toks)
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn eat_sym(&mut self, s: &'static str) -> bool {
        if self.peek() == Some(&Tok::Sym(s)) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expect_sym(&mut self, s: &'static str) -> Result<(), String> {
        if self.eat_sym(s) {
            Ok(())
        } else {
            Err(format!("表达式语法错误：期望「{s}」"))
        }
    }
    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_EXPR_DEPTH {
            return Err("表达式嵌套过深".to_string());
        }
        Ok(())
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_and()?;
        while self.eat_sym("||") {
            let rhs = self.parse_and()?;
            lhs = Expr::Binary("||", Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }
    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_cmp()?;
        while self.eat_sym("&&") {
            let rhs = self.parse_cmp()?;
            lhs = Expr::Binary("&&", Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }
    fn parse_cmp(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Sym(s @ ("==" | "!=" | "<" | "<=" | ">" | ">="))) => *s,
                _ => break,
            };
            self.pos += 1;
            let rhs = self.parse_add()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }
    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = if self.eat_sym("+") {
                "+"
            } else if self.eat_sym("-") {
                "-"
            } else {
                break;
            };
            let rhs = self.parse_mul()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }
    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = if self.eat_sym("*") {
                "*"
            } else if self.eat_sym("/") {
                "/"
            } else if self.eat_sym("%") {
                "%"
            } else {
                break;
            };
            let rhs = self.parse_unary()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }
    fn parse_unary(&mut self) -> Result<Expr, String> {
        if self.eat_sym("!") {
            self.enter()?;
            let e = self.parse_unary()?;
            self.depth -= 1;
            return Ok(Expr::Unary('!', Box::new(e)));
        }
        if self.eat_sym("-") {
            self.enter()?;
            let e = self.parse_unary()?;
            self.depth -= 1;
            return Ok(Expr::Unary('-', Box::new(e)));
        }
        self.parse_postfix()
    }
    fn parse_args(&mut self) -> Result<Vec<Expr>, String> {
        // 调用前已吃掉 '('
        self.enter()?;
        let mut args = Vec::new();
        if !self.eat_sym(")") {
            loop {
                args.push(self.parse_or()?);
                if self.eat_sym(",") {
                    continue;
                }
                self.expect_sym(")")?;
                break;
            }
        }
        self.depth -= 1;
        Ok(args)
    }
    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut e = self.parse_primary()?;
        while self.eat_sym(".") {
            let member = match self.peek().cloned() {
                Some(Tok::Ident(name)) => {
                    self.pos += 1;
                    name
                }
                _ => return Err("表达式语法错误：「.」后应为成员名".to_string()),
            };
            let args = if self.eat_sym("(") {
                Some(self.parse_args()?)
            } else {
                None
            };
            e = Expr::Postfix(Box::new(e), member, args);
        }
        Ok(e)
    }
    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.peek().cloned() {
            Some(Tok::Num(n)) => {
                self.pos += 1;
                Ok(Expr::Lit(Val::Num(n)))
            }
            Some(Tok::Str(s)) => {
                self.pos += 1;
                Ok(Expr::Lit(Val::Str(s)))
            }
            Some(Tok::Ident(name)) => {
                self.pos += 1;
                match name.as_str() {
                    "true" | "True" => return Ok(Expr::Lit(Val::Bool(true))),
                    "false" | "False" => return Ok(Expr::Lit(Val::Bool(false))),
                    "null" | "Null" => return Ok(Expr::Lit(Val::Null)),
                    _ => {}
                }
                if self.eat_sym("(") {
                    let args = self.parse_args()?;
                    Ok(Expr::Call(name, args))
                } else {
                    Ok(Expr::Ident(name))
                }
            }
            Some(Tok::Sym("(")) => {
                self.pos += 1;
                self.enter()?;
                let e = self.parse_or()?;
                self.depth -= 1;
                self.expect_sym(")")?;
                Ok(e)
            }
            other => Err(format!(
                "表达式语法错误：意外的 {}",
                match other {
                    Some(Tok::Sym(s)) => format!("「{s}」"),
                    Some(_) => "标记".to_string(),
                    None => "结尾".to_string(),
                }
            )),
        }
    }
}

fn parse_expr(src: &str) -> Result<Expr, String> {
    let toks = lex(src)?;
    if toks.is_empty() {
        return Err("表达式为空".to_string());
    }
    let mut p = Parser {
        toks,
        pos: 0,
        depth: 0,
    };
    let e = p.parse_or()?;
    if p.pos != p.toks.len() {
        return Err("表达式语法错误：有多余内容".to_string());
    }
    Ok(e)
}

// 解析结果缓存：query 对每篇笔记求值时不重复解析同一表达式。
thread_local! {
    static EXPR_CACHE: std::cell::RefCell<std::collections::HashMap<String, std::rc::Rc<Expr>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

fn parse_expr_cached(src: &str) -> Result<std::rc::Rc<Expr>, String> {
    EXPR_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(e) = cache.get(src) {
            return Ok(e.clone());
        }
        let e = std::rc::Rc::new(parse_expr(src)?);
        if cache.len() > 256 {
            cache.clear();
        }
        cache.insert(src.to_string(), e.clone());
        Ok(e)
    })
}

#[derive(Clone, Copy)]
struct Ctx<'a> {
    def: &'a BaseDef,
    note: &'a NoteData,
    formula_depth: usize,
    /// 全库笔记快照（relation 解析/rollup 需要）；None 时 rollup 为 Null
    all: Option<&'a [NoteData]>,
    /// relation 嵌套深度（循环 relation 防护）
    relation_depth: usize,
    /// 链接解析索引（批量求值时构建一次，避免逐行线性扫全库）
    resolver: Option<&'a Resolver>,
}

/// 链接目标 -> 笔记下标索引：rel_path / 去扩展名路径 / 路径后缀 /
/// 标题四类键，冲突取 rel_path 字典序首个（与线性解析一致）。
pub struct Resolver {
    map: std::collections::HashMap<String, usize>,
}

impl Resolver {
    pub fn build(all: &[NoteData]) -> Resolver {
        let mut order: Vec<usize> = (0..all.len()).collect();
        order.sort_by(|&a, &b| all[a].rel_path.cmp(&all[b].rel_path));
        let mut map = std::collections::HashMap::new();
        // 精确路径优先于后缀/标题：分两轮插入
        for &i in &order {
            map.entry(all[i].rel_path.clone()).or_insert(i);
            let no_ext = all[i]
                .rel_path
                .strip_suffix(".md")
                .unwrap_or(&all[i].rel_path);
            map.entry(no_ext.to_string()).or_insert(i);
            map.entry(format!("{no_ext}.md")).or_insert(i);
        }
        for &i in &order {
            let no_ext = all[i]
                .rel_path
                .strip_suffix(".md")
                .unwrap_or(&all[i].rel_path);
            // 路径后缀：a/b/c -> b/c、c
            let mut rest = no_ext;
            while let Some(pos) = rest.find('/') {
                rest = &rest[pos + 1..];
                map.entry(rest.to_string()).or_insert(i);
            }
            map.entry(all[i].title.clone()).or_insert(i);
        }
        Resolver { map }
    }
    fn resolve<'a>(&self, all: &'a [NoteData], target: &str) -> Option<&'a NoteData> {
        let target = target.trim().trim_start_matches('/');
        self.map.get(target).map(|&i| &all[i])
    }
}

const MAX_RELATION_DEPTH: usize = 4;

fn eval_formula_named(ctx: Ctx, name: &str) -> Result<Val, String> {
    if ctx.formula_depth >= MAX_FORMULA_DEPTH {
        return Err(format!("公式引用过深或循环引用（{name}）"));
    }
    let Some((_, src)) = ctx.def.formulas.iter().find(|(n, _)| n == name) else {
        return Ok(Val::Null); // 未定义公式 = Null，不报错
    };
    let expr = parse_expr_cached(src)?;
    eval(
        &expr,
        Ctx {
            formula_depth: ctx.formula_depth + 1,
            ..ctx
        },
    )
}

fn note_tags(note: &NoteData) -> Vec<String> {
    let mut tags = note.tags.clone();
    if let Some(PropValue::List(items)) = note.props.get("tags") {
        for t in items {
            let t = t.trim_start_matches('#').to_string();
            if !tags.contains(&t) {
                tags.push(t);
            }
        }
    }
    tags
}

fn eval_ident(ctx: Ctx, name: &str) -> Result<Val, String> {
    match name {
        "file" | "formula" | "note" => {
            return Err(format!("「{name}」需带成员，如 {name}.name"));
        }
        "tags" => return Ok(Val::List(note_tags(ctx.note))),
        _ => {}
    }
    // 裸名先查属性再查公式
    if let Some(p) = ctx.note.props.get(name) {
        return Ok(Val::from_prop(p));
    }
    if ctx.def.formulas.iter().any(|(n, _)| n == name) {
        return eval_formula_named(ctx, name);
    }
    Ok(Val::Null)
}

fn file_field(note: &NoteData, member: &str) -> Result<Val, String> {
    Ok(match member {
        "name" | "title" | "basename" => Val::Str(note.title.clone()),
        "folder" => Val::Str(note.folder.clone()),
        "path" => Val::Str(note.rel_path.clone()),
        "ext" => Val::Str(
            note.rel_path
                .rsplit('/')
                .next()
                .and_then(|f| f.rsplit_once('.'))
                .map(|(_, e)| e.to_string())
                .unwrap_or_default(),
        ),
        "size" => Val::Num(note.size as f64),
        "mtime" => note
            .mtime
            .map(|t| Val::Date(date_from_unix(t)))
            .unwrap_or(Val::Null),
        "ctime" => note
            .ctime
            .map(|t| Val::Date(date_from_unix(t)))
            .unwrap_or(Val::Null),
        "tags" => Val::List(note_tags(note)),
        other => return Err(format!("未知 file 成员「{other}」")),
    })
}

fn basename_no_ext(path: &str) -> &str {
    let base = path.rsplit('/').next().unwrap_or(path);
    base.rsplit_once('.').map(|(n, _)| n).unwrap_or(base)
}

fn eval_file_method(ctx: Ctx, member: &str, args: &[Expr]) -> Result<Val, String> {
    let note = ctx.note;
    let arg = |i: usize| -> Result<String, String> {
        args.get(i)
            .map(|e| eval(e, ctx).map(|v| v.display()))
            .transpose()?
            .ok_or_else(|| format!("file.{member} 缺少参数"))
    };
    Ok(match member {
        "inFolder" => {
            let folder = arg(0)?;
            let folder = folder.trim_matches('/');
            Val::Bool(
                folder.is_empty()
                    || note.folder == folder
                    || note.folder.starts_with(&format!("{folder}/")),
            )
        }
        "hasTag" => {
            let tag = arg(0)?;
            let tag = tag.trim_start_matches('#');
            Val::Bool(
                note_tags(note)
                    .iter()
                    .any(|t| t == tag || t.starts_with(&format!("{tag}/"))),
            )
        }
        "hasLink" => {
            let target = arg(0)?;
            Val::Bool(
                note.links
                    .iter()
                    .any(|l| l == &target || basename_no_ext(l) == basename_no_ext(&target)),
            )
        }
        "hasProperty" => Val::Bool(note.props.contains_key(&arg(0)?)),
        other => return Err(format!("未知 file 方法「{other}」")),
    })
}

fn eval_member(ctx: Ctx, base: Val, member: &str, args: Option<&[Expr]>) -> Result<Val, String> {
    if base == Val::Null {
        return Ok(Val::Null); // Null 传播，不报错
    }
    let eval_args = |ctx: Ctx| -> Result<Vec<Val>, String> {
        args.unwrap_or(&[]).iter().map(|e| eval(e, ctx)).collect()
    };
    let arg_str = |vals: &[Val], i: usize| -> Result<String, String> {
        vals.get(i)
            .map(|v| v.display())
            .ok_or_else(|| format!("方法 {member} 缺少参数"))
    };
    match &base {
        Val::Num(n) => match member {
            "days" => Ok(Val::Num(*n)),
            other => Err(format!("数字没有成员「{other}」")),
        },
        Val::Date(d) => {
            let (y, m, day) = civil_from_days(d.days);
            match member {
                "year" => Ok(Val::Num(y as f64)),
                "month" => Ok(Val::Num(m as f64)),
                "day" => Ok(Val::Num(day as f64)),
                other => Err(format!("日期没有成员「{other}」")),
            }
        }
        Val::Str(s) => {
            let vals = eval_args(ctx)?;
            Ok(match member {
                "length" => Val::Num(s.chars().count() as f64),
                "contains" => Val::Bool(s.contains(&arg_str(&vals, 0)?)),
                "startsWith" => Val::Bool(s.starts_with(&arg_str(&vals, 0)?)),
                "endsWith" => Val::Bool(s.ends_with(&arg_str(&vals, 0)?)),
                "lower" => Val::Str(s.to_lowercase()),
                "upper" => Val::Str(s.to_uppercase()),
                "trim" => Val::Str(s.trim().to_string()),
                "replace" => Val::Str(s.replace(&arg_str(&vals, 0)?, &arg_str(&vals, 1)?)),
                "isEmpty" => Val::Bool(s.trim().is_empty()),
                other => return Err(format!("字符串没有方法「{other}」")),
            })
        }
        Val::List(items) => {
            let vals = eval_args(ctx)?;
            Ok(match member {
                "length" => Val::Num(items.len() as f64),
                "contains" => {
                    let want = arg_str(&vals, 0)?;
                    Val::Bool(items.iter().any(|i| i == &want))
                }
                "join" => Val::Str(items.join(&arg_str(&vals, 0).unwrap_or_else(|_| ", ".into()))),
                "first" => items
                    .first()
                    .map(|s| Val::Str(s.clone()))
                    .unwrap_or(Val::Null),
                "last" => items
                    .last()
                    .map(|s| Val::Str(s.clone()))
                    .unwrap_or(Val::Null),
                "isEmpty" => Val::Bool(items.is_empty()),
                other => return Err(format!("列表没有方法「{other}」")),
            })
        }
        Val::Bool(_) => Err(format!("布尔没有成员「{member}」")),
        Val::Null => unreachable!(),
    }
}

fn arith(op: &str, a: Val, b: Val) -> Result<Val, String> {
    if a == Val::Null || b == Val::Null {
        return Ok(Val::Null);
    }
    match op {
        "+" => {
            if let (Some(d), Some(n)) = (a.as_date(), b.as_num()) {
                if matches!(a, Val::Date(_)) {
                    return Ok(Val::Date(DateVal {
                        days: d.days + n.round() as i64,
                        secs: d.secs,
                    }));
                }
            }
            if let (Some(n), Some(d)) = (a.as_num(), b.as_date()) {
                if matches!(b, Val::Date(_)) {
                    return Ok(Val::Date(DateVal {
                        days: d.days + n.round() as i64,
                        secs: d.secs,
                    }));
                }
            }
            match (&a, &b) {
                (Val::List(x), Val::List(y)) => {
                    let mut out = x.clone();
                    out.extend(y.iter().cloned());
                    Ok(Val::List(out))
                }
                (Val::List(x), other) => {
                    let mut out = x.clone();
                    out.push(other.display());
                    Ok(Val::List(out))
                }
                (Val::Str(_), _) | (_, Val::Str(_)) => {
                    Ok(Val::Str(format!("{}{}", a.display(), b.display())))
                }
                _ => match (a.as_num(), b.as_num()) {
                    (Some(x), Some(y)) => Ok(Val::Num(x + y)),
                    _ => Err(format!("{} 与 {} 不能相加", a.type_name(), b.type_name())),
                },
            }
        }
        "-" => {
            if let (Val::Date(x), Val::Date(y)) = (&a, &b) {
                let secs = (x.days - y.days) * 86400 + (x.secs.unwrap_or(0) - y.secs.unwrap_or(0));
                return Ok(Val::Num(secs as f64 / 86400.0));
            }
            if let (Val::Date(d), Some(n)) = (&a, b.as_num()) {
                return Ok(Val::Date(DateVal {
                    days: d.days - n.round() as i64,
                    secs: d.secs,
                }));
            }
            match (a.as_num(), b.as_num()) {
                (Some(x), Some(y)) => Ok(Val::Num(x - y)),
                _ => Err(format!("{} 与 {} 不能相减", a.type_name(), b.type_name())),
            }
        }
        "*" | "/" | "%" => match (a.as_num(), b.as_num()) {
            (Some(x), Some(y)) => {
                if (op == "/" || op == "%") && y == 0.0 {
                    return Err("除零错误".to_string());
                }
                Ok(Val::Num(match op {
                    "*" => x * y,
                    "/" => x / y,
                    _ => x % y,
                }))
            }
            _ => Err(format!(
                "{} 与 {} 不能做「{op}」运算",
                a.type_name(),
                b.type_name()
            )),
        },
        _ => Err(format!("未知运算符「{op}」")),
    }
}

// ---------------------------------------------------------------------------
// Relation + rollup（设计借鉴 quiet-md lookup/rollup，MIT；自研实现）
// ---------------------------------------------------------------------------

/// 从属性值抽链接目标：Link 单值、List 里的 `[[目标]]`/`[[目标|别名]]`/
/// `[[目标#标题]]`、裸文本目标。非链接文本也按目标名处理（宽容）。
pub fn link_targets(value: &PropValue) -> Vec<String> {
    let raw: Vec<String> = match value {
        PropValue::Link(s) => vec![s.clone()],
        PropValue::List(items) => items.clone(),
        PropValue::Text(s) if s.contains("[[") => vec![s.clone()],
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    for item in raw {
        let item = item.trim();
        let inner = if item.starts_with("[[") && item.ends_with("]]") && item.len() >= 4 {
            &item[2..item.len() - 2]
        } else {
            item
        };
        let target = inner
            .split('|')
            .next()
            .unwrap_or(inner)
            .split('#')
            .next()
            .unwrap_or(inner)
            .trim();
        if !target.is_empty() {
            out.push(target.to_string());
        }
    }
    out
}

/// 链接目标解析到笔记：精确路径 > 路径+.md > 路径后缀 > 标题；
/// 同级多候选取 rel_path 字典序首个，保证确定性。
fn resolve_target<'a>(all: &'a [NoteData], target: &str) -> Option<&'a NoteData> {
    let target = target.trim().trim_start_matches('/');
    let mut suffix: Vec<&NoteData> = Vec::new();
    let mut by_title: Vec<&NoteData> = Vec::new();
    for n in all {
        if n.rel_path == target || n.rel_path == format!("{target}.md") {
            return Some(n);
        }
        let no_ext = n.rel_path.strip_suffix(".md").unwrap_or(&n.rel_path);
        if no_ext == target || no_ext.ends_with(&format!("/{target}")) {
            suffix.push(n);
        } else if n.title == target {
            by_title.push(n);
        }
    }
    suffix.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    by_title.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    suffix
        .into_iter()
        .next()
        .or_else(|| by_title.into_iter().next())
}

/// 本笔记 relation 属性指向的目标笔记（去重、保序；未解析目标跳过）。
fn relation_notes<'a>(ctx: Ctx<'a>, prop: &str) -> Vec<&'a NoteData> {
    let Some(all) = ctx.all else {
        return Vec::new();
    };
    let Some(value) = ctx.note.props.get(prop) else {
        return Vec::new();
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for target in link_targets(value) {
        let resolved = match ctx.resolver {
            Some(r) => r.resolve(all, &target),
            None => resolve_target(all, &target),
        };
        if let Some(n) = resolved {
            if seen.insert(n.rel_path.clone()) {
                out.push(n);
            }
        }
    }
    out
}

/// 反向：哪些笔记的 relation 属性指向本笔记（派生，不写文件）。
fn incoming_notes<'a>(ctx: Ctx<'a>, prop: &str) -> Vec<&'a NoteData> {
    let Some(all) = ctx.all else {
        return Vec::new();
    };
    let mut out: Vec<&NoteData> = all
        .iter()
        .filter(|n| n.rel_path != ctx.note.rel_path)
        .filter(|n| {
            n.props.get(prop).is_some_and(|v| {
                link_targets(v).iter().any(|t| {
                    let resolved = match ctx.resolver {
                        Some(r) => r.resolve(all, t),
                        None => resolve_target(all, t),
                    };
                    resolved.is_some_and(|r| r.rel_path == ctx.note.rel_path)
                })
            })
        })
        .collect();
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    out
}

/// relation 列已解析目标的 rel_path 列表（UI chip / 编辑器用）。
pub fn relation_target_paths(note: &NoteData, prop: &str, all: &[NoteData]) -> Vec<String> {
    let Some(value) = note.props.get(prop) else {
        return Vec::new();
    };
    let mut seen = std::collections::BTreeSet::new();
    link_targets(value)
        .iter()
        .filter_map(|t| resolve_target(all, t))
        .filter(|n| seen.insert(n.rel_path.clone()))
        .map(|n| n.rel_path.clone())
        .collect()
}

/// 反向来源 rel_path 列表（双向反查，UI 展示「被引用」）。
#[allow(dead_code)] // pub API surface（双向反查，测试覆盖）
pub fn incoming_source_paths(note: &NoteData, prop: &str, all: &[NoteData]) -> Vec<String> {
    all.iter()
        .filter(|n| n.rel_path != note.rel_path)
        .filter(|n| {
            n.props.get(prop).is_some_and(|v| {
                link_targets(v)
                    .iter()
                    .any(|t| resolve_target(all, t).is_some_and(|r| r.rel_path == note.rel_path))
            })
        })
        .map(|n| n.rel_path.clone())
        .collect()
}

/// relation 编辑器候选：按声明的 folder/filter 约束过滤全库；
/// 未声明 relation 的属性候选为全库。返回 all 下标，按标题排序。
pub fn relation_candidates(def: &BaseDef, prop: &str, all: &[NoteData]) -> Vec<usize> {
    let rel = def.relations.get(prop);
    let mut idx: Vec<usize> = (0..all.len())
        .filter(|&i| {
            let n = &all[i];
            if let Some(rel) = rel {
                if let Some(folder) = &rel.folder {
                    let folder = folder.trim_matches('/');
                    if !(folder.is_empty()
                        || n.folder == folder
                        || n.folder.starts_with(&format!("{folder}/")))
                    {
                        return false;
                    }
                }
                if let Some(filter) = &rel.filter {
                    if !eval_filter_in(filter, def, n, 0, Some(all)) {
                        return false;
                    }
                }
            }
            true
        })
        .collect();
    idx.sort_by(|&a, &b| {
        all[a]
            .title
            .cmp(&all[b].title)
            .then_with(|| all[a].rel_path.cmp(&all[b].rel_path))
    });
    idx
}

/// 聚合语义（对齐 quiet 9 种 + checked/earliest/latest）：
/// - count：目标个数（含属性缺失的目标）
/// - sum/avg：只算可转数字的值，混杂类型跳过；无可算值 sum=0? 否，
///   与空集一致返回 Null（avg 同），避免把「没数据」误读为 0
/// - min/max：全日期按日期、全数字按数字，否则按文本
/// - earliest/latest：只算日期
/// - checked：布尔 true / 布尔总数 ×100；无布尔值 Null
/// - list：原样列表（缺失跳过）；unique：去重保序；
///   join：合并文本（分隔符参数，默认 ", "）
fn aggregate(vals: &[Val], agg: &str, target_count: usize, sep: &str) -> Result<Val, String> {
    let present: Vec<&Val> = vals.iter().filter(|v| **v != Val::Null).collect();
    Ok(match agg {
        "count" => Val::Num(target_count as f64),
        "sum" | "avg" => {
            let nums: Vec<f64> = present.iter().filter_map(|v| v.as_num()).collect();
            if nums.is_empty() {
                Val::Null
            } else if agg == "sum" {
                Val::Num(nums.iter().sum())
            } else {
                Val::Num(nums.iter().sum::<f64>() / nums.len() as f64)
            }
        }
        "min" | "max" => {
            let mut best: Option<&Val> = None;
            for v in &present {
                best = Some(match best {
                    None => v,
                    Some(b) => {
                        let ord = cmp_vals(v, b).unwrap_or(Ordering::Equal);
                        if (agg == "min" && ord == Ordering::Less)
                            || (agg == "max" && ord == Ordering::Greater)
                        {
                            v
                        } else {
                            b
                        }
                    }
                });
            }
            best.map(|v| (*v).clone()).unwrap_or(Val::Null)
        }
        "earliest" | "latest" => {
            let dates: Vec<DateVal> = present.iter().filter_map(|v| v.as_date()).collect();
            match dates.iter().min_by_key(|d| (d.days, d.secs.unwrap_or(0))) {
                None => Val::Null,
                Some(min) => {
                    if agg == "earliest" {
                        Val::Date(*min)
                    } else {
                        Val::Date(
                            *dates
                                .iter()
                                .max_by_key(|d| (d.days, d.secs.unwrap_or(0)))
                                .unwrap(),
                        )
                    }
                }
            }
        }
        "checked" => {
            let bools: Vec<bool> = present
                .iter()
                .filter_map(|v| match v {
                    Val::Bool(b) => Some(*b),
                    _ => None,
                })
                .collect();
            if bools.is_empty() {
                Val::Null
            } else {
                let done = bools.iter().filter(|b| **b).count();
                Val::Num(done as f64 * 100.0 / bools.len() as f64)
            }
        }
        "list" => Val::List(present.iter().map(|v| v.display()).collect()),
        "unique" => {
            let mut seen = std::collections::BTreeSet::new();
            Val::List(
                present
                    .iter()
                    .map(|v| v.display())
                    .filter(|s| seen.insert(s.clone()))
                    .collect(),
            )
        }
        "join" => Val::Str(
            present
                .iter()
                .map(|v| v.display())
                .collect::<Vec<_>>()
                .join(sep),
        ),
        other => {
            return Err(format!(
                "未知聚合「{other}」，支持 count/sum/avg/min/max/earliest/latest/checked/list/unique/join"
            ))
        }
    })
}

/// 目标笔记上取列值（属性 / formula.* / file.*），relation 深度+1 防循环。
fn target_value(ctx: Ctx, target: &NoteData, column: &str) -> Result<Val, String> {
    if ctx.relation_depth >= MAX_RELATION_DEPTH {
        return Err("relation 嵌套过深或循环引用".to_string());
    }
    let sub = Ctx {
        note: target,
        formula_depth: 0,
        relation_depth: ctx.relation_depth + 1,
        ..ctx
    };
    if let Some(member) = column.strip_prefix("file.") {
        return file_field(target, member);
    }
    if let Some(name) = column.strip_prefix("formula.") {
        return eval_formula_named(sub, name);
    }
    if column == "tags" {
        return Ok(Val::List(note_tags(target)));
    }
    if let Some(p) = target.props.get(column) {
        return Ok(Val::from_prop(p));
    }
    if ctx.def.formulas.iter().any(|(n, _)| n == column) {
        return eval_formula_named(sub, column);
    }
    Ok(Val::Null)
}

fn eval_relation_call(ctx: Ctx, name: &str, args: &[Expr]) -> Result<Val, String> {
    let arg_str = |i: usize| -> Result<String, String> {
        args.get(i)
            .map(|e| eval(e, ctx).map(|v| v.display()))
            .transpose()?
            .ok_or_else(|| format!("{name}() 缺少第 {} 个参数", i + 1))
    };
    let prop = arg_str(0)?;
    let notes = if name == "rollupIncoming" || name == "incoming" {
        incoming_notes(ctx, &prop)
    } else {
        relation_notes(ctx, &prop)
    };
    match name {
        "related" | "incoming" => Ok(Val::List(notes.iter().map(|n| n.title.clone()).collect())),
        "lookup" => {
            let column = arg_str(1)?;
            let vals: Vec<Val> = notes
                .iter()
                .map(|n| target_value(ctx, n, &column))
                .collect::<Result<_, _>>()?;
            aggregate(&vals, "list", notes.len(), ", ")
        }
        "rollup" | "rollupIncoming" => {
            let column = arg_str(1)?;
            let agg = arg_str(2)?;
            let sep = arg_str(3).unwrap_or_else(|_| ", ".to_string());
            let vals: Vec<Val> = notes
                .iter()
                .map(|n| target_value(ctx, n, &column))
                .collect::<Result<_, _>>()?;
            aggregate(&vals, &agg, notes.len(), &sep)
        }
        _ => unreachable!(),
    }
}

fn eval_call(ctx: Ctx, name: &str, args: &[Expr]) -> Result<Val, String> {
    if matches!(
        name,
        "rollup" | "rollupIncoming" | "lookup" | "related" | "incoming"
    ) {
        return eval_relation_call(ctx, name, args);
    }
    // if 惰性求值
    if name == "if" {
        if args.len() < 2 || args.len() > 3 {
            return Err("if 需要 2~3 个参数".to_string());
        }
        return if eval(&args[0], ctx)?.truthy() {
            eval(&args[1], ctx)
        } else if args.len() == 3 {
            eval(&args[2], ctx)
        } else {
            Ok(Val::Null)
        };
    }
    let vals: Vec<Val> = args
        .iter()
        .map(|e| eval(e, ctx))
        .collect::<Result<_, _>>()?;
    let num = |i: usize| -> Result<f64, String> {
        vals.get(i)
            .and_then(|v| v.as_num())
            .ok_or_else(|| format!("{name}() 第 {} 个参数应为数字", i + 1))
    };
    Ok(match name {
        "today" => Val::Date(DateVal {
            days: now_unix().div_euclid(86400),
            secs: None,
        }),
        "now" => Val::Date(date_from_unix(now_unix())),
        "date" => match vals.first() {
            None => return Err("date() 缺少参数".to_string()),
            Some(Val::Null) => Val::Null,
            Some(Val::Date(d)) => Val::Date(*d),
            Some(Val::Num(n)) => Val::Date(date_from_unix(*n as i64)),
            Some(v) => match parse_date_str(&v.display()) {
                Some(d) => Val::Date(d),
                None => return Err(format!("无法解析日期「{}」", v.display())),
            },
        },
        "round" => {
            let x = num(0)?;
            let digits = if vals.len() > 1 { num(1)? } else { 0.0 };
            let f = 10f64.powf(digits);
            Val::Num((x * f).round() / f)
        }
        "abs" => Val::Num(num(0)?.abs()),
        "floor" => Val::Num(num(0)?.floor()),
        "ceil" => Val::Num(num(0)?.ceil()),
        "min" | "max" => {
            if vals.is_empty() {
                return Err(format!("{name}() 至少需要 1 个参数"));
            }
            if vals.iter().all(|v| matches!(v, Val::Date(_))) {
                let mut best = vals[0].clone();
                for v in &vals[1..] {
                    let ord = cmp_vals(v, &best).unwrap_or(Ordering::Equal);
                    if (name == "min" && ord == Ordering::Less)
                        || (name == "max" && ord == Ordering::Greater)
                    {
                        best = v.clone();
                    }
                }
                best
            } else {
                let mut best = num(0)?;
                for i in 1..vals.len() {
                    let x = num(i)?;
                    best = if name == "min" {
                        best.min(x)
                    } else {
                        best.max(x)
                    };
                }
                Val::Num(best)
            }
        }
        "isEmpty" => Val::Bool(vals.first().map(|v| v.is_empty()).unwrap_or(true)),
        "length" => match vals.first() {
            Some(Val::Str(s)) => Val::Num(s.chars().count() as f64),
            Some(Val::List(items)) => Val::Num(items.len() as f64),
            Some(Val::Null) | None => Val::Num(0.0),
            Some(v) => return Err(format!("length() 不支持{}", v.type_name())),
        },
        "number" => vals
            .first()
            .and_then(|v| v.as_num())
            .map(Val::Num)
            .unwrap_or(Val::Null),
        "string" => Val::Str(vals.first().map(|v| v.display()).unwrap_or_default()),
        // 字符串（借鉴 quiet formula 函数集设计，自研）
        "lower" => Val::Str(
            vals.first()
                .map(|v| v.display().to_lowercase())
                .unwrap_or_default(),
        ),
        "upper" => Val::Str(
            vals.first()
                .map(|v| v.display().to_uppercase())
                .unwrap_or_default(),
        ),
        "trim" => Val::Str(
            vals.first()
                .map(|v| v.display().trim().to_string())
                .unwrap_or_default(),
        ),
        "contains" => match (vals.first(), vals.get(1)) {
            (Some(Val::List(items)), Some(want)) => {
                Val::Bool(items.iter().any(|i| i == &want.display()))
            }
            (Some(v), Some(want)) => Val::Bool(v.display().contains(&want.display())),
            _ => return Err("contains() 需要 2 个参数".to_string()),
        },
        "startsWith" => Val::Bool(
            vals.first()
                .map(|v| v.display())
                .unwrap_or_default()
                .starts_with(&vals.get(1).map(|v| v.display()).unwrap_or_default()),
        ),
        "endsWith" => Val::Bool(
            vals.first()
                .map(|v| v.display())
                .unwrap_or_default()
                .ends_with(&vals.get(1).map(|v| v.display()).unwrap_or_default()),
        ),
        "replace" => Val::Str(
            vals.first()
                .map(|v| v.display())
                .unwrap_or_default()
                .replace(
                    &vals.get(1).map(|v| v.display()).unwrap_or_default(),
                    &vals.get(2).map(|v| v.display()).unwrap_or_default(),
                ),
        ),
        "concat" => Val::Str(vals.iter().map(|v| v.display()).collect()),
        "coalesce" => vals
            .iter()
            .find(|v| !v.is_empty())
            .cloned()
            .unwrap_or(Val::Null),
        "split" => {
            let text = vals.first().map(|v| v.display()).unwrap_or_default();
            let sep = vals
                .get(1)
                .map(|v| v.display())
                .unwrap_or_else(|| ",".into());
            if sep.is_empty() {
                Val::List(vec![text])
            } else {
                Val::List(text.split(&sep).map(|x| x.trim().to_string()).collect())
            }
        }
        // 列表
        "join" => match vals.first() {
            Some(Val::List(items)) => Val::Str(
                items.join(
                    &vals
                        .get(1)
                        .map(|v| v.display())
                        .unwrap_or_else(|| ", ".into()),
                ),
            ),
            _ => Val::Str(vals.first().map(|v| v.display()).unwrap_or_default()),
        },
        "first" => match vals.first() {
            Some(Val::List(items)) => items
                .first()
                .map(|x| Val::Str(x.clone()))
                .unwrap_or(Val::Null),
            other => other.cloned().unwrap_or(Val::Null),
        },
        "last" => match vals.first() {
            Some(Val::List(items)) => items
                .last()
                .map(|x| Val::Str(x.clone()))
                .unwrap_or(Val::Null),
            other => other.cloned().unwrap_or(Val::Null),
        },
        "unique" => match vals.first() {
            Some(Val::List(items)) => {
                let mut seen = std::collections::BTreeSet::new();
                Val::List(
                    items
                        .iter()
                        .filter(|x| seen.insert((*x).clone()))
                        .cloned()
                        .collect(),
                )
            }
            other => other.cloned().unwrap_or(Val::Null),
        },
        // 日期
        "year" | "month" | "day" | "weekday" => {
            match vals.first().and_then(|v| v.as_date()) {
                None => Val::Null,
                Some(d) => {
                    let (y, m, day) = civil_from_days(d.days);
                    Val::Num(match name {
                        "year" => y as f64,
                        "month" => m as f64,
                        "day" => day as f64,
                        // 1970-01-01 是周四；返回 1=周一..7=周日
                        _ => (d.days + 3).rem_euclid(7) as f64 + 1.0,
                    })
                }
            }
        }
        "dateAdd" => match (
            vals.first().and_then(|v| v.as_date()),
            vals.get(1).and_then(|v| v.as_num()),
        ) {
            (Some(d), Some(n)) => {
                let unit = vals
                    .get(2)
                    .map(|v| v.display())
                    .unwrap_or_else(|| "day".into());
                let days = match unit.as_str() {
                    "week" => n.round() as i64 * 7,
                    "month" => {
                        let (y, m, day) = civil_from_days(d.days);
                        let total = y * 12 + (m - 1) + n.round() as i64;
                        let (ny, nm) = (total.div_euclid(12), total.rem_euclid(12) + 1);
                        // 月末钳制：1-31 +1月 -> 2-28
                        let mut nd = day;
                        while civil_from_days(days_from_civil(ny, nm, nd)) != (ny, nm, nd) {
                            nd -= 1;
                        }
                        return Ok(Val::Date(DateVal {
                            days: days_from_civil(ny, nm, nd),
                            secs: d.secs,
                        }));
                    }
                    "year" => {
                        let (y, m, day) = civil_from_days(d.days);
                        let ny = y + n.round() as i64;
                        let mut nd = day;
                        while civil_from_days(days_from_civil(ny, m, nd)) != (ny, m, nd) {
                            nd -= 1;
                        }
                        return Ok(Val::Date(DateVal {
                            days: days_from_civil(ny, m, nd),
                            secs: d.secs,
                        }));
                    }
                    _ => n.round() as i64,
                };
                Val::Date(DateVal {
                    days: d.days + days,
                    secs: d.secs,
                })
            }
            _ => Val::Null,
        },
        "dateDiff" => match (
            vals.first().and_then(|v| v.as_date()),
            vals.get(1).and_then(|v| v.as_date()),
        ) {
            (Some(a), Some(b)) => Val::Num((a.days - b.days) as f64),
            _ => Val::Null,
        },
        // 数学
        "sqrt" => {
            let x = num(0)?;
            if x < 0.0 {
                return Err("sqrt() 参数不能为负".to_string());
            }
            Val::Num(x.sqrt())
        }
        "pow" => Val::Num(num(0)?.powf(num(1)?)),
        other => return Err(format!("未知函数 {other}()")),
    })
}

fn eval(expr: &Expr, ctx: Ctx) -> Result<Val, String> {
    match expr {
        Expr::Lit(v) => Ok(v.clone()),
        Expr::Ident(name) => eval_ident(ctx, name),
        Expr::Call(name, args) => eval_call(ctx, name, args),
        Expr::Unary('!', e) => Ok(Val::Bool(!eval(e, ctx)?.truthy())),
        Expr::Unary('-', e) => match eval(e, ctx)? {
            Val::Null => Ok(Val::Null),
            v => v
                .as_num()
                .map(|n| Val::Num(-n))
                .ok_or_else(|| format!("{} 不能取负", v.type_name())),
        },
        Expr::Unary(op, _) => Err(format!("未知一元运算符「{op}」")),
        Expr::Binary("&&", a, b) => {
            if !eval(a, ctx)?.truthy() {
                Ok(Val::Bool(false))
            } else {
                Ok(Val::Bool(eval(b, ctx)?.truthy()))
            }
        }
        Expr::Binary("||", a, b) => {
            if eval(a, ctx)?.truthy() {
                Ok(Val::Bool(true))
            } else {
                Ok(Val::Bool(eval(b, ctx)?.truthy()))
            }
        }
        Expr::Binary(op @ ("==" | "!="), a, b) => {
            let eq = eq_vals(&eval(a, ctx)?, &eval(b, ctx)?);
            Ok(Val::Bool(if *op == "==" { eq } else { !eq }))
        }
        Expr::Binary(op @ ("<" | "<=" | ">" | ">="), a, b) => {
            let ord = cmp_vals(&eval(a, ctx)?, &eval(b, ctx)?);
            Ok(Val::Bool(match (*op, ord) {
                ("<", Some(Ordering::Less)) => true,
                ("<=", Some(Ordering::Less | Ordering::Equal)) => true,
                (">", Some(Ordering::Greater)) => true,
                (">=", Some(Ordering::Greater | Ordering::Equal)) => true,
                _ => false,
            }))
        }
        Expr::Binary(op, a, b) => arith(op, eval(a, ctx)?, eval(b, ctx)?),
        Expr::Postfix(base, member, args) => {
            if let Expr::Ident(ns) = &**base {
                match ns.as_str() {
                    "file" => {
                        return match args {
                            Some(args) => eval_file_method(ctx, member, args),
                            None => file_field(ctx.note, member),
                        };
                    }
                    "formula" => {
                        if args.is_some() {
                            return Err(format!("公式 {member} 不能当函数调用"));
                        }
                        return eval_formula_named(ctx, member);
                    }
                    "note" => {
                        if member == "tags" {
                            return Ok(Val::List(note_tags(ctx.note)));
                        }
                        return Ok(ctx
                            .note
                            .props
                            .get(member)
                            .map(Val::from_prop)
                            .unwrap_or(Val::Null));
                    }
                    _ => {}
                }
            }
            let base_val = eval(base, ctx)?;
            eval_member(ctx, base_val, member, args.as_deref())
        }
    }
}

// ---------------------------------------------------------------------------
// YAML 子集解析
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum YamlKind {
    Null,
    Scalar(String),
    List(Vec<Yaml>),
    Map(Vec<(String, Yaml)>),
}

#[derive(Debug, Clone, PartialEq)]
struct Yaml {
    line: usize,
    kind: YamlKind,
}

impl Yaml {
    fn null(line: usize) -> Yaml {
        Yaml {
            line,
            kind: YamlKind::Null,
        }
    }
    fn as_scalar(&self) -> Option<&str> {
        match &self.kind {
            YamlKind::Scalar(s) => Some(s),
            _ => None,
        }
    }
    fn get(&self, key: &str) -> Option<&Yaml> {
        match &self.kind {
            YamlKind::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
struct Line {
    indent: usize,
    text: String,
    no: usize,
}

/// 去掉行尾注释（引号内的 # 不算），返回处理后的行。
fn strip_comment(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match quote {
            Some('"') => {
                if c == '\\' {
                    i += 1;
                } else if c == '"' {
                    quote = None;
                }
            }
            Some('\'') => {
                if c == '\'' {
                    if chars.get(i + 1) == Some(&'\'') {
                        i += 1;
                    } else {
                        quote = None;
                    }
                }
            }
            _ => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                } else if c == '#' && (i == 0 || chars[i - 1] == ' ' || chars[i - 1] == '\t') {
                    return chars[..i].iter().collect::<String>().trim_end().to_string();
                }
            }
        }
        i += 1;
    }
    raw.trim_end().to_string()
}

fn yaml_lines(text: &str) -> Result<Vec<Line>, String> {
    let mut lines = Vec::new();
    for (idx, raw) in text.lines().enumerate() {
        let no = idx + 1;
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let leading: String = raw
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        if leading.contains('\t') {
            return Err(format!("第 {no} 行：缩进不能用 Tab，请用空格"));
        }
        let stripped = strip_comment(raw);
        let content = stripped.trim_start();
        if content.is_empty() || content == "---" || content == "..." {
            continue;
        }
        lines.push(Line {
            indent: stripped.len() - content.len(),
            text: content.to_string(),
            no,
        });
    }
    Ok(lines)
}

fn is_dash(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

/// 解析引号字符串，返回 (内容, 消耗字符数)。
fn parse_quoted(s: &str, line: usize) -> Result<(String, usize), String> {
    let chars: Vec<char> = s.chars().collect();
    let quote = chars[0];
    let mut out = String::new();
    let mut i = 1;
    while i < chars.len() {
        let c = chars[i];
        if quote == '"' && c == '\\' && i + 1 < chars.len() {
            out.push(match chars[i + 1] {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                other => other,
            });
            i += 2;
        } else if c == quote {
            if quote == '\'' && chars.get(i + 1) == Some(&'\'') {
                out.push('\'');
                i += 2;
            } else {
                let consumed: usize = chars[..=i].iter().map(|c| c.len_utf8()).sum();
                return Ok((out, consumed));
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    Err(format!("第 {line} 行：引号未闭合"))
}

/// 若一行是 `key: value` 形式，返回 (key, value 部分)。
/// 表达式如 `status != "a: b"`、`file.inFolder("x")` 不会被误判为 map。
fn split_key(text: &str) -> Option<(String, String)> {
    let text = text.trim();
    if text.starts_with('"') || text.starts_with('\'') {
        let (key, consumed) = parse_quoted(text, 0).ok()?;
        let rest = text[consumed..].trim_start();
        let rest = rest.strip_prefix(':')?;
        if rest.is_empty() || rest.starts_with(' ') {
            return Some((key, rest.trim().to_string()));
        }
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut quote: Option<char> = None;
    let mut depth = 0i32;
    for i in 0..chars.len() {
        let c = chars[i];
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None => match c {
                '"' | '\'' => quote = Some(c),
                '[' | '{' | '(' => depth += 1,
                ']' | '}' | ')' => depth -= 1,
                ':' if depth == 0 => {
                    let next_ok =
                        i + 1 == chars.len() || chars[i + 1] == ' ' || chars[i + 1] == '\t';
                    if !next_ok {
                        continue;
                    }
                    let key: String = chars[..i].iter().collect();
                    let key = key.trim();
                    // key 不能含表达式字符，否则是过滤表达式而非 map
                    if key.is_empty() || key.chars().any(|c| "=<>!&|()[]{}\"'#,`".contains(c)) {
                        return None;
                    }
                    let rest: String = chars[i + 1..].iter().collect();
                    return Some((key.to_string(), rest.trim().to_string()));
                }
                _ => {}
            },
        }
    }
    None
}

/// 按顶层逗号切分（引号/括号内不切）。
fn split_top_level(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut depth = 0i32;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some('"') => {
                cur.push(c);
                if c == '\\' {
                    if let Some(n) = chars.next() {
                        cur.push(n);
                    }
                } else if c == '"' {
                    quote = None;
                }
            }
            Some('\'') => {
                cur.push(c);
                if c == '\'' {
                    if chars.peek() == Some(&'\'') {
                        cur.push(chars.next().unwrap());
                    } else {
                        quote = None;
                    }
                }
            }
            _ => match c {
                '"' | '\'' => {
                    quote = Some(c);
                    cur.push(c);
                }
                '[' | '{' | '(' => {
                    depth += 1;
                    cur.push(c);
                }
                ']' | '}' | ')' => {
                    depth -= 1;
                    cur.push(c);
                }
                ',' if depth == 0 => {
                    parts.push(cur.trim().to_string());
                    cur = String::new();
                }
                _ => cur.push(c),
            },
        }
    }
    if !cur.trim().is_empty() || !parts.is_empty() {
        parts.push(cur.trim().to_string());
    }
    parts
}

/// 解析行内值：标量 / 引号 / [..] / {..}。
fn parse_flow_value(s: &str, line: usize) -> Result<Yaml, String> {
    let s = s.trim();
    if s.is_empty() || s == "~" || s.eq_ignore_ascii_case("null") {
        return Ok(Yaml::null(line));
    }
    // 块标量 / 锚点 / 别名 / 标签：明确报错
    if (s.starts_with('|') || s.starts_with('>'))
        && s[1..].chars().all(|c| "+-0123456789".contains(c))
    {
        return Err(format!(
            "第 {line} 行：不支持块标量（| / >），请用引号字符串"
        ));
    }
    for prefix in ['&', '*', '!'] {
        if let Some(rest) = s.strip_prefix(prefix) {
            let name_len = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                .count();
            if name_len > 0
                && rest
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphabetic() || c == '_')
                && (name_len == rest.chars().count() || rest.chars().nth(name_len) == Some(' '))
            {
                return Err(format!("第 {line} 行：不支持锚点/别名/标签（{prefix}…）"));
            }
        }
    }
    if s.starts_with('[') {
        if !s.ends_with(']') {
            return Err(format!("第 {line} 行：行内列表缺少 ]"));
        }
        let inner = &s[1..s.len() - 1];
        let items = if inner.trim().is_empty() {
            Vec::new()
        } else {
            split_top_level(inner)
                .iter()
                .map(|item| parse_flow_value(item, line))
                .collect::<Result<Vec<_>, _>>()?
        };
        return Ok(Yaml {
            line,
            kind: YamlKind::List(items),
        });
    }
    if s.starts_with('{') {
        if !s.ends_with('}') {
            return Err(format!("第 {line} 行：行内 map 缺少 }}"));
        }
        let inner = &s[1..s.len() - 1];
        let mut entries = Vec::new();
        if !inner.trim().is_empty() {
            for part in split_top_level(inner) {
                let (k, v) = split_key(&part)
                    .ok_or_else(|| format!("第 {line} 行：行内 map 条目无效「{part}」"))?;
                entries.push((k, parse_flow_value(&v, line)?));
            }
        }
        return Ok(Yaml {
            line,
            kind: YamlKind::Map(entries),
        });
    }
    if s.starts_with('"') || s.starts_with('\'') {
        let (value, consumed) = parse_quoted(s, line)?;
        if !s[consumed..].trim().is_empty() {
            return Err(format!("第 {line} 行：引号字符串后有多余内容"));
        }
        return Ok(Yaml {
            line,
            kind: YamlKind::Scalar(value),
        });
    }
    Ok(Yaml {
        line,
        kind: YamlKind::Scalar(s.to_string()),
    })
}

const MAX_YAML_DEPTH: usize = 64;

fn parse_block(lines: &[Line], i: &mut usize, indent: usize, depth: usize) -> Result<Yaml, String> {
    if depth > MAX_YAML_DEPTH {
        return Err(format!("第 {} 行：YAML 嵌套过深", lines[*i].no));
    }
    let first = &lines[*i];
    if is_dash(&first.text) {
        // 列表
        let start_line = first.no;
        let mut items = Vec::new();
        while *i < lines.len() && lines[*i].indent == indent && is_dash(&lines[*i].text) {
            let line = lines[*i].clone();
            let rest = line.text[1..].trim_start().to_string();
            if rest.is_empty() {
                *i += 1;
                if *i < lines.len() && lines[*i].indent > indent {
                    let child_indent = lines[*i].indent;
                    items.push(parse_block(lines, i, child_indent, depth + 1)?);
                } else {
                    items.push(Yaml::null(line.no));
                }
            } else {
                // 首行内容列 = dash 后内容起始列；后续更深缩进的行同属本条目
                let spaces = line.text[1..].len() - line.text[1..].trim_start().len();
                let content_col = indent + 1 + spaces;
                let mut sub = vec![Line {
                    indent: content_col,
                    text: rest,
                    no: line.no,
                }];
                *i += 1;
                while *i < lines.len() && lines[*i].indent > indent {
                    sub.push(lines[*i].clone());
                    *i += 1;
                }
                let mut j = 0;
                let item = parse_block(&sub, &mut j, content_col, depth + 1)?;
                if j < sub.len() {
                    return Err(format!("第 {} 行：缩进不一致，无法解析", sub[j].no));
                }
                items.push(item);
            }
        }
        return Ok(Yaml {
            line: start_line,
            kind: YamlKind::List(items),
        });
    }
    if split_key(&first.text).is_some() {
        // map
        let start_line = first.no;
        let mut entries = Vec::new();
        while *i < lines.len() && lines[*i].indent == indent {
            let Some((key, rest)) = split_key(&lines[*i].text) else {
                break;
            };
            let no = lines[*i].no;
            *i += 1;
            let value = if !rest.is_empty() {
                parse_flow_value(&rest, no)?
            } else if *i < lines.len() && lines[*i].indent > indent {
                let child_indent = lines[*i].indent;
                parse_block(lines, i, child_indent, depth + 1)?
            } else if *i < lines.len() && lines[*i].indent == indent && is_dash(&lines[*i].text) {
                // YAML 允许序列与父 key 同缩进
                parse_block(lines, i, indent, depth + 1)?
            } else {
                Yaml::null(no)
            };
            entries.push((key, value));
        }
        return Ok(Yaml {
            line: start_line,
            kind: YamlKind::Map(entries),
        });
    }
    // 单行标量
    let line = lines[*i].clone();
    *i += 1;
    parse_flow_value(&line.text, line.no)
}

fn parse_yaml(text: &str) -> Result<Yaml, String> {
    let lines = yaml_lines(text)?;
    if lines.is_empty() {
        return Ok(Yaml::null(1));
    }
    let mut i = 0;
    let indent = lines[0].indent;
    let doc = parse_block(&lines, &mut i, indent, 0)?;
    if i < lines.len() {
        return Err(format!(
            "第 {} 行：缩进不一致，无法解析「{}」",
            lines[i].no, lines[i].text
        ));
    }
    Ok(doc)
}

// ---------------------------------------------------------------------------
// .base 结构提取
// ---------------------------------------------------------------------------

fn parse_filter(y: &Yaml, depth: usize) -> Result<Filter, String> {
    if depth > 32 {
        return Err(format!("第 {} 行：filters 嵌套过深", y.line));
    }
    match &y.kind {
        YamlKind::Scalar(expr) => {
            parse_expr(expr).map_err(|e| format!("第 {} 行：过滤表达式错误：{e}", y.line))?;
            Ok(Filter::Expr(expr.clone()))
        }
        // 直接列表 = and
        YamlKind::List(items) => Ok(Filter::And(
            items
                .iter()
                .map(|item| parse_filter(item, depth + 1))
                .collect::<Result<Vec<_>, _>>()?,
        )),
        YamlKind::Map(entries) => {
            if entries.len() != 1 {
                return Err(format!(
                    "第 {} 行：filters 的 map 只能有 and/or/not 一个键",
                    y.line
                ));
            }
            let (key, value) = &entries[0];
            let items: Vec<Filter> = match &value.kind {
                YamlKind::List(items) => items
                    .iter()
                    .map(|item| parse_filter(item, depth + 1))
                    .collect::<Result<Vec<_>, _>>()?,
                _ => vec![parse_filter(value, depth + 1)?],
            };
            match key.to_ascii_lowercase().as_str() {
                "and" => Ok(Filter::And(items)),
                "or" => Ok(Filter::Or(items)),
                "not" => Ok(Filter::Not(items)),
                other => Err(format!(
                    "第 {} 行：filters 不支持键「{other}」，只支持 and/or/not",
                    y.line
                )),
            }
        }
        YamlKind::Null => Err(format!("第 {} 行：filters 不能为空", y.line)),
    }
}

fn scalar_list(y: &Yaml, what: &str) -> Result<Vec<String>, String> {
    match &y.kind {
        YamlKind::List(items) => items
            .iter()
            .map(|item| {
                item.as_scalar()
                    .map(|s| s.to_string())
                    .ok_or_else(|| format!("第 {} 行：{what} 应为字符串列表", item.line))
            })
            .collect(),
        YamlKind::Scalar(s) => Ok(vec![s.clone()]),
        YamlKind::Null => Ok(Vec::new()),
        _ => Err(format!("第 {} 行：{what} 应为字符串列表", y.line)),
    }
}

fn parse_view(y: &Yaml, lines: &[&str]) -> Result<Option<BaseView>, String> {
    let YamlKind::Map(_) = &y.kind else {
        return Err(format!("第 {} 行：views 条目应为 map", y.line));
    };
    let type_str = y
        .get("type")
        .and_then(|v| v.as_scalar())
        .unwrap_or("table")
        .to_ascii_lowercase();
    let kind = match type_str.as_str() {
        "table" => ViewKind::Table,
        "board" => ViewKind::Board,
        "cards" => ViewKind::Cards,
        "calendar" => ViewKind::Calendar,
        // 未知 view type：跳过该视图（至少保留一个，见 parse_base）
        _ => return Ok(None),
    };
    let name = y
        .get("name")
        .and_then(|v| v.as_scalar())
        .map(|s| s.to_string())
        .unwrap_or_else(|| match kind {
            ViewKind::Table => "表格".to_string(),
            ViewKind::Board => "看板".to_string(),
            ViewKind::Cards => "卡片".to_string(),
            ViewKind::Calendar => "日历".to_string(),
        });
    let columns = match y.get("order").or_else(|| y.get("columns")) {
        Some(v) => scalar_list(v, "order")?,
        None => vec!["file.name".to_string()],
    };
    let mut sort = Vec::new();
    if let Some(sort_yaml) = y.get("sort") {
        match &sort_yaml.kind {
            YamlKind::List(items) => {
                for item in items {
                    match &item.kind {
                        YamlKind::Map(_) => {
                            let property = item
                                .get("property")
                                .and_then(|v| v.as_scalar())
                                .ok_or_else(|| {
                                    format!("第 {} 行：sort 条目缺少 property", item.line)
                                })?
                                .to_string();
                            let direction = item
                                .get("direction")
                                .and_then(|v| v.as_scalar())
                                .unwrap_or("ASC");
                            sort.push(SortSpec {
                                property,
                                descending: matches!(
                                    direction.to_ascii_uppercase().as_str(),
                                    "DESC" | "DESCENDING"
                                ),
                            });
                        }
                        YamlKind::Scalar(s) => {
                            // 简写："due DESC"
                            let mut parts = s.rsplitn(2, char::is_whitespace);
                            let last = parts.next().unwrap_or("");
                            if matches!(last.to_ascii_uppercase().as_str(), "ASC" | "DESC") {
                                let property = parts.next().unwrap_or("").trim().to_string();
                                sort.push(SortSpec {
                                    property,
                                    descending: last.eq_ignore_ascii_case("DESC"),
                                });
                            } else {
                                sort.push(SortSpec {
                                    property: s.clone(),
                                    descending: false,
                                });
                            }
                        }
                        _ => return Err(format!("第 {} 行：sort 条目应为 map", item.line)),
                    }
                }
            }
            YamlKind::Null => {}
            _ => return Err(format!("第 {} 行：sort 应为列表", sort_yaml.line)),
        }
    }
    let group_by = match y.get("groupBy") {
        Some(v) => match &v.kind {
            YamlKind::Scalar(s) => Some(s.clone()),
            YamlKind::Map(_) => v
                .get("property")
                .and_then(|p| p.as_scalar())
                .map(|s| s.to_string()),
            YamlKind::Null => None,
            _ => {
                return Err(format!(
                    "第 {} 行：groupBy 应为字符串或含 property 的 map",
                    v.line
                ))
            }
        },
        None => None,
    };
    let mut column_widths = BTreeMap::new();
    if let Some(widths) = y.get("columnWidths") {
        if let YamlKind::Map(entries) = &widths.kind {
            for (col, v) in entries {
                let w: f64 = v
                    .as_scalar()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| format!("第 {} 行：columnWidths.{col} 应为数字", v.line))?;
                column_widths.insert(col.clone(), w);
            }
        }
    }
    let mut summaries = BTreeMap::new();
    if let Some(s) = y.get("summaries") {
        if let YamlKind::Map(entries) = &s.kind {
            for (col, v) in entries {
                let agg = v
                    .as_scalar()
                    .ok_or_else(|| format!("第 {} 行：summaries.{col} 应为聚合名", v.line))?;
                summaries.insert(col.clone(), agg.to_string());
            }
        }
    }
    let field = |key: &str| {
        y.get(key)
            .and_then(|v| v.as_scalar())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let known = [
        "type",
        "name",
        "order",
        "columns",
        "sort",
        "groupBy",
        "columnWidths",
        "summaries",
        "dateField",
        "endField",
        "titleField",
        "colorField",
        "mode",
    ];
    Ok(Some(BaseView {
        kind,
        name,
        columns,
        sort,
        group_by,
        column_widths,
        summaries,
        date_field: field("dateField"),
        end_field: field("endField"),
        title_field: field("titleField"),
        color_field: field("colorField"),
        calendar_mode: field("mode").filter(|m| matches!(m.as_str(), "month" | "week" | "day")),
        extra: unknown_key_lines(y, lines, &known, 4),
    }))
}

fn default_view() -> BaseView {
    BaseView {
        name: "表格".to_string(),
        columns: vec!["file.name".to_string()],
        ..BaseView::default()
    }
}

/// 捕获 map 中未知键的原始 YAML 行（键行 + 其缩进子行），
/// 统一重缩进到 `indent`，供 to_yaml 原样写回——未知键不丢。
fn unknown_key_lines(y: &Yaml, lines: &[&str], known: &[&str], indent: usize) -> Vec<String> {
    let YamlKind::Map(entries) = &y.kind else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, v) in entries {
        if known.contains(&key.as_str()) {
            continue;
        }
        // v.line 是值所在行；键可能同行（标量）或上一行（嵌套块）。
        let key_line = (1..=v.line)
            .rev()
            .find(|&ln| {
                lines
                    .get(ln - 1)
                    .map(|l| l.trim_start().starts_with(&format!("{key}:")))
                    .unwrap_or(false)
            })
            .unwrap_or(v.line);
        let Some(first) = lines.get(key_line - 1) else {
            continue;
        };
        let key_indent = first.len() - first.trim_start().len();
        out.push(format!("{}{}", " ".repeat(indent), first.trim_start()));
        for line in lines.iter().skip(key_line) {
            if line.trim().is_empty() {
                break;
            }
            let ind = line.len() - line.trim_start().len();
            if ind <= key_indent {
                break;
            }
            out.push(format!(
                "{}{}",
                " ".repeat(indent + (ind - key_indent)),
                line.trim_start()
            ));
        }
    }
    out
}

/// relation 声明：标量 = 目标文件夹简写；map 可含 folder 与
/// filter（表达式字符串或 and/or/not 结构）。
fn parse_relation(y: &Yaml) -> Result<RelationDef, String> {
    match &y.kind {
        YamlKind::Scalar(folder) => Ok(RelationDef {
            folder: Some(folder.clone()),
            filter: None,
        }),
        YamlKind::Map(_) => Ok(RelationDef {
            folder: y
                .get("folder")
                .and_then(|v| v.as_scalar())
                .map(|s| s.to_string()),
            filter: match y.get("filter").or_else(|| y.get("filters")) {
                Some(f) if f.kind != YamlKind::Null => Some(parse_filter(f, 0)?),
                _ => None,
            },
        }),
        YamlKind::Null => Ok(RelationDef::default()),
        _ => Err(format!(
            "第 {} 行：relation 应为文件夹字符串或含 folder/filter 的 map",
            y.line
        )),
    }
}

/// 解析 `.base` 文件内容。错误为中文说明并带行号。
pub fn parse_base(text: &str) -> Result<BaseDef, String> {
    let doc = parse_yaml(text)?;
    let lines: Vec<&str> = text.lines().collect();
    if doc.kind == YamlKind::Null {
        return Ok(BaseDef {
            filters: None,
            formulas: Vec::new(),
            display_names: BTreeMap::new(),
            relations: BTreeMap::new(),
            views: vec![default_view()],
            extra: Vec::new(),
        });
    }
    let YamlKind::Map(_) = &doc.kind else {
        return Err(format!(
            "第 {} 行：.base 顶层应为 map（filters/formulas/properties/views）",
            doc.line
        ));
    };

    let filters = match doc.get("filters") {
        Some(v) if v.kind != YamlKind::Null => Some(parse_filter(v, 0)?),
        _ => None,
    };

    let mut formulas = Vec::new();
    if let Some(f) = doc.get("formulas") {
        match &f.kind {
            YamlKind::Map(entries) => {
                for (name, v) in entries {
                    let expr = v.as_scalar().ok_or_else(|| {
                        format!("第 {} 行：公式「{name}」应为表达式字符串", v.line)
                    })?;
                    parse_expr(expr)
                        .map_err(|e| format!("第 {} 行：公式「{name}」表达式错误：{e}", v.line))?;
                    formulas.push((name.clone(), expr.to_string()));
                }
            }
            YamlKind::Null => {}
            _ => return Err(format!("第 {} 行：formulas 应为 map", f.line)),
        }
    }

    let mut display_names = BTreeMap::new();
    let mut relations = BTreeMap::new();
    if let Some(p) = doc.get("properties") {
        if let YamlKind::Map(entries) = &p.kind {
            for (name, v) in entries {
                match &v.kind {
                    YamlKind::Map(_) => {
                        if let Some(dn) = v.get("displayName").and_then(|d| d.as_scalar()) {
                            display_names.insert(name.clone(), dn.to_string());
                        }
                        if let Some(r) = v.get("relation") {
                            relations.insert(name.clone(), parse_relation(r)?);
                        }
                    }
                    // 简写：properties.status: 状态
                    YamlKind::Scalar(dn) => {
                        display_names.insert(name.clone(), dn.clone());
                    }
                    _ => {}
                }
            }
        }
    }

    let mut views = Vec::new();
    if let Some(v) = doc.get("views") {
        match &v.kind {
            YamlKind::List(items) => {
                for item in items {
                    if let Some(view) = parse_view(item, &lines)? {
                        views.push(view);
                    }
                }
            }
            YamlKind::Null => {}
            _ => return Err(format!("第 {} 行：views 应为列表", v.line)),
        }
    }
    if views.is_empty() {
        views.push(default_view());
    }

    let extra = unknown_key_lines(
        &doc,
        &lines,
        &["filters", "formulas", "properties", "views"],
        0,
    );
    Ok(BaseDef {
        filters,
        formulas,
        display_names,
        relations,
        views,
        extra,
    })
}

// ---------------------------------------------------------------------------
// 查询 API
// ---------------------------------------------------------------------------

fn eval_filter_in(
    f: &Filter,
    def: &BaseDef,
    note: &NoteData,
    depth: usize,
    all: Option<&[NoteData]>,
) -> bool {
    if depth > 64 {
        return false;
    }
    match f {
        Filter::Expr(src) => parse_expr_cached(src)
            .and_then(|e| {
                eval(
                    &e,
                    Ctx {
                        def,
                        note,
                        formula_depth: 0,
                        all,
                        relation_depth: 0,
                        resolver: None,
                    },
                )
            })
            .map(|v| v.truthy())
            .unwrap_or(false), // 表达式错误视为不匹配，不崩
        Filter::And(items) => items
            .iter()
            .all(|f| eval_filter_in(f, def, note, depth + 1, all)),
        Filter::Or(items) => items
            .iter()
            .any(|f| eval_filter_in(f, def, note, depth + 1, all)),
        Filter::Not(items) => !items
            .iter()
            .any(|f| eval_filter_in(f, def, note, depth + 1, all)),
    }
}

/// 笔记是否通过 def 的 filters（无 filters 时恒真）。
pub fn matches(def: &BaseDef, note: &NoteData) -> bool {
    matches_in(def, note, None)
}

/// 同 matches，但带全库快照（filter 里可用 rollup/related）。
pub fn matches_in(def: &BaseDef, note: &NoteData, all: Option<&[NoteData]>) -> bool {
    match &def.filters {
        None => true,
        Some(f) => eval_filter_in(f, def, note, 0, all),
    }
}

/// 求值公式表达式。类型错误/除零/未知函数返回 Err（中文说明）。
#[allow(dead_code)] // pub API surface
pub fn eval_formula(def: &BaseDef, note: &NoteData, expr: &str) -> Result<PropValue, String> {
    eval_formula_in(def, note, expr, None)
}

/// 同 eval_formula，带全库快照（rollup/lookup/related 需要）。
pub fn eval_formula_in(
    def: &BaseDef,
    note: &NoteData,
    expr: &str,
    all: Option<&[NoteData]>,
) -> Result<PropValue, String> {
    let parsed = parse_expr_cached(expr)?;
    let val = eval(
        &parsed,
        Ctx {
            def,
            note,
            formula_depth: 0,
            all,
            relation_depth: 0,
            resolver: None,
        },
    )?;
    Ok(val.to_prop())
}

/// 单元格值：列名解析 file.* / formula.* / 属性名；缺失（或公式出错）为 Null。
pub fn cell_value(def: &BaseDef, note: &NoteData, column: &str) -> PropValue {
    cell_value_in(def, note, column, None)
}

/// 同 cell_value，带全库快照（rollup 公式列需要）。
pub fn cell_value_in(
    def: &BaseDef,
    note: &NoteData,
    column: &str,
    all: Option<&[NoteData]>,
) -> PropValue {
    cell_value_ctx(def, note, column, all, None)
}

fn cell_value_resolved(
    def: &BaseDef,
    note: &NoteData,
    column: &str,
    all: &[NoteData],
    resolver: &Resolver,
) -> PropValue {
    cell_value_ctx(def, note, column, Some(all), Some(resolver))
}

fn cell_value_ctx(
    def: &BaseDef,
    note: &NoteData,
    column: &str,
    all: Option<&[NoteData]>,
    resolver: Option<&Resolver>,
) -> PropValue {
    let ctx = Ctx {
        def,
        note,
        formula_depth: 0,
        all,
        relation_depth: 0,
        resolver,
    };
    if let Some(member) = column.strip_prefix("file.") {
        return file_field(note, member)
            .map(|v| v.to_prop())
            .unwrap_or(PropValue::Null);
    }
    if let Some(name) = column.strip_prefix("formula.") {
        return eval_formula_named(ctx, name)
            .map(|v| v.to_prop())
            .unwrap_or(PropValue::Null);
    }
    if column == "tags" {
        return PropValue::List(note_tags(note));
    }
    if let Some(p) = note.props.get(column) {
        return p.clone();
    }
    if def.formulas.iter().any(|(n, _)| n == column) {
        return eval_formula_named(ctx, column)
            .map(|v| v.to_prop())
            .unwrap_or(PropValue::Null);
    }
    PropValue::Null
}

/// 列页脚统计：对当前行集的列值做聚合（summaries 声明）。
pub fn column_summary(
    def: &BaseDef,
    notes: &[NoteData],
    rows: &[usize],
    column: &str,
    agg: &str,
) -> PropValue {
    let vals: Vec<Val> = rows
        .iter()
        .map(|&i| Val::from_prop(&cell_value_in(def, &notes[i], column, Some(notes))))
        .collect();
    aggregate(&vals, agg, rows.len(), ", ")
        .map(|v| v.to_prop())
        .unwrap_or(PropValue::Null)
}

/// 受影响行：变更笔记本身 + relation 指向变更笔记的笔记 +
/// 被变更笔记 relation 指向的笔记（incoming rollup 的宿主）。
/// 增量重算只失效这些行的缓存，其余行 rollup 结果不变。
#[allow(dead_code)] // pub API surface（增量失效，bench/测试覆盖）
pub fn affected_paths(
    notes: &[NoteData],
    changed: &[String],
) -> std::collections::BTreeSet<String> {
    let changed_set: std::collections::BTreeSet<&str> =
        changed.iter().map(|s| s.as_str()).collect();
    let mut affected: std::collections::BTreeSet<String> = changed.iter().cloned().collect();
    let resolver = Resolver::build(notes);
    for n in notes {
        for value in n.props.values() {
            for target in link_targets(value) {
                if let Some(resolved) = resolver.resolve(notes, &target) {
                    if changed_set.contains(resolved.rel_path.as_str()) {
                        affected.insert(n.rel_path.clone());
                    }
                    if changed_set.contains(n.rel_path.as_str()) {
                        affected.insert(resolved.rel_path.clone());
                    }
                }
            }
        }
    }
    affected
}

/// 单元格值缓存（rollup 列增量重算）：key=(笔记路径, 列)。
/// 笔记变更时用 affected_paths 只失效受影响行。
#[derive(Default)]
pub struct CellCache {
    entries: std::collections::HashMap<(String, String), PropValue>,
    resolver: Option<(usize, usize, Resolver)>,
    /// 实际计算次数（测试/bench 断言增量效果）
    pub computes: usize,
}

#[allow(dead_code)] // new/invalidate 供 bench/测试与后续增量接入
impl CellCache {
    pub fn new() -> CellCache {
        CellCache::default()
    }
    pub fn get(
        &mut self,
        def: &BaseDef,
        note: &NoteData,
        column: &str,
        all: &[NoteData],
    ) -> PropValue {
        let key = (note.rel_path.clone(), column.to_string());
        if let Some(v) = self.entries.get(&key) {
            return v.clone();
        }
        self.computes += 1;
        // Resolver 按 (指针, 长度) 缓存：同一快照批量求值只建一次；
        // 快照更换（新 Vec）自动重建。路径集合变化但指针/长度相同
        // 的极端情况由调用方 clear() 兜底（UI 按 index generation 清）。
        let ptr = all.as_ptr() as usize;
        let stale = match &self.resolver {
            Some((p, l, _)) => *p != ptr || *l != all.len(),
            None => true,
        };
        if stale {
            self.resolver = Some((ptr, all.len(), Resolver::build(all)));
        }
        let resolver = &self.resolver.as_ref().unwrap().2;
        let value = cell_value_resolved(def, note, column, all, resolver);
        self.entries.insert(key, value.clone());
        value
    }
    /// 变更笔记后失效受影响行；返回失效行数。
    pub fn invalidate(&mut self, notes: &[NoteData], changed: &[String]) -> usize {
        let affected = affected_paths(notes, changed);
        let before = self.entries.len();
        self.entries.retain(|(path, _), _| !affected.contains(path));
        before - self.entries.len()
    }
    pub fn clear(&mut self) {
        self.entries.clear();
        self.resolver = None;
    }
}

/// 过滤 + 排序后返回 notes 下标序列。Null 恒排最后（升/降序皆然）；
/// 无 sort 时按标题。平局按标题、路径，保证稳定。
pub fn query(def: &BaseDef, view: &BaseView, notes: &[NoteData]) -> Vec<usize> {
    let mut rows: Vec<usize> = (0..notes.len())
        .filter(|&i| matches_in(def, &notes[i], Some(notes)))
        .collect();
    let resolver = Resolver::build(notes);
    rows.sort_by(|&a, &b| {
        for spec in &view.sort {
            let va = Val::from_prop(&cell_value_resolved(
                def,
                &notes[a],
                &spec.property,
                notes,
                &resolver,
            ));
            let vb = Val::from_prop(&cell_value_resolved(
                def,
                &notes[b],
                &spec.property,
                notes,
                &resolver,
            ));
            let ord = match (&va, &vb) {
                (Val::Null, Val::Null) => Ordering::Equal,
                (Val::Null, _) => return Ordering::Greater,
                (_, Val::Null) => return Ordering::Less,
                _ => {
                    let ord = cmp_vals(&va, &vb).unwrap_or(Ordering::Equal);
                    if spec.descending {
                        ord.reverse()
                    } else {
                        ord
                    }
                }
            };
            if ord != Ordering::Equal {
                return ord;
            }
        }
        notes[a]
            .title
            .cmp(&notes[b].title)
            .then_with(|| notes[a].rel_path.cmp(&notes[b].rel_path))
    });
    rows
}

/// board 分组：返回 (组名, 下标列表)，按组首次出现保序。无 group_by 时
/// 按第一个非 file.name 列；List 值取首项，Null/空组名为「（无）」。
pub fn group_notes(
    def: &BaseDef,
    view: &BaseView,
    notes: &[NoteData],
    rows: &[usize],
) -> Vec<(String, Vec<usize>)> {
    let column = view
        .group_by
        .clone()
        .or_else(|| {
            view.columns
                .iter()
                .find(|c| c.as_str() != "file.name")
                .cloned()
        })
        .unwrap_or_else(|| "file.name".to_string());
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for &row in rows {
        let name = match cell_value_in(def, &notes[row], &column, Some(notes)) {
            PropValue::Null => "（无）".to_string(),
            PropValue::List(items) => items
                .first()
                .cloned()
                .unwrap_or_else(|| "（无）".to_string()),
            other => {
                let s = Val::from_prop(&other).display();
                if s.is_empty() {
                    "（无）".to_string()
                } else {
                    s
                }
            }
        };
        match groups.iter_mut().find(|(n, _)| *n == name) {
            Some((_, members)) => members.push(row),
            None => groups.push((name, vec![row])),
        }
    }
    groups
}

/// 列显示名：display_names 优先，其次中文默认（file.name→名称 等），
/// formula.<名> 显示公式名，其余原样。
pub fn display_name<'a>(def: &'a BaseDef, column: &'a str) -> &'a str {
    if let Some(name) = def.display_names.get(column) {
        return name;
    }
    if let Some(bare) = column.strip_prefix("formula.") {
        if let Some(name) = def.display_names.get(bare) {
            return name;
        }
        return bare;
    }
    match column {
        "file.name" => "名称",
        "file.folder" => "文件夹",
        "file.path" => "路径",
        "file.ext" => "扩展名",
        "file.size" => "大小",
        "file.mtime" => "修改时间",
        "file.ctime" => "创建时间",
        "tags" => "标签",
        other => other,
    }
}

/// 示例 .base 内容：项目数据库，table + board 两视图，
/// filters 限「项目」文件夹，公式列「剩余天数」。
pub fn sample_base_yaml() -> &'static str {
    r#"# 项目数据库（ObNote Bases 示例）
filters:
  and:
    - file.inFolder("项目")
    - status != "已完成"
formulas:
  剩余天数: (date(due) - today()).days
  任务数: rollup("任务", "done", "count")
  完成率: rollup("任务", "done", "checked")
  总工时: rollup("任务", "hours", "sum")
properties:
  status:
    displayName: 状态
  priority:
    displayName: 优先级
  due:
    displayName: 截止日期
  任务:
    displayName: 任务
    relation: 任务
views:
  - type: table
    name: 表格
    order: [file.name, status, priority, due, 任务, formula.完成率, formula.总工时, formula.剩余天数]
    sort:
      - property: due
        direction: ASC
    columnWidths: # ObNote 扩展字段（Obsidian Bases 无此字段）
      status: 120
      formula.剩余天数: 100
    summaries: # ObNote 扩展字段：列页脚统计
      formula.总工时: sum
      formula.完成率: avg
  - type: board
    name: 看板
    groupBy: status
    order: [file.name, priority, due, 任务, formula.完成率]
  - type: cards
    name: 卡片
    order: [file.name, status, priority, due, formula.完成率]
  - type: calendar
    name: 日历
    dateField: due
    endField: end
    colorField: status
"#
}

// ---------------------------------------------------------------------------
// 日历视图（type: calendar）：行 -> 日历条目、改期写回计划
// ---------------------------------------------------------------------------

/// 日历视图解析出的字段（dateField 缺省自动探测）。
#[derive(Debug, Clone, PartialEq)]
pub struct CalendarFields {
    pub date: String,
    pub end: Option<String>,
    pub title: Option<String>,
    pub color: Option<String>,
}

/// 一行在日历上的条目（日期为 YYYY-MM-DD[THH:mm] 文本，
/// 直接喂宿主 Calendar 组件）。
#[derive(Debug, Clone, PartialEq)]
pub struct CalendarEntry {
    pub note_idx: usize,
    pub title: String,
    pub start: String,
    pub end: Option<String>,
    pub color: Option<String>,
    /// dateField 为普通属性才可拖拽改期；公式日期只读。
    pub draggable: bool,
}

fn field_present(def: &BaseDef, notes: &[NoteData], rows: &[usize], field: &str) -> bool {
    if let Some(name) = field.strip_prefix("formula.") {
        return def.formulas.iter().any(|(n, _)| n == name);
    }
    rows.iter().any(|&i| {
        notes
            .get(i)
            .map(|n| n.props.contains_key(field))
            .unwrap_or(false)
    })
}

/// 解析日历字段：dateField 显式优先，缺省按 due/date/start/deadline
/// 探测行集中出现的属性（或同名公式）；endField 缺省探测
/// end/dueEnd/endDate（仅当行集里真有该属性才启用，避免凭空造字段）。
pub fn calendar_fields(
    def: &BaseDef,
    view: &BaseView,
    notes: &[NoteData],
    rows: &[usize],
) -> Option<CalendarFields> {
    let date = match &view.date_field {
        Some(f) => f.clone(),
        None => ["due", "date", "start", "deadline"]
            .iter()
            .find(|f| field_present(def, notes, rows, f))
            .map(|f| f.to_string())?,
    };
    let end = match &view.end_field {
        Some(f) => Some(f.clone()),
        None => ["end", "dueEnd", "endDate"]
            .iter()
            .find(|f| field_present(def, notes, rows, f))
            .map(|f| f.to_string()),
    };
    Some(CalendarFields {
        date,
        end,
        title: view.title_field.clone(),
        color: view.color_field.clone(),
    })
}

/// 属性/公式值 -> 日历日期文本。接受 Date/Text（YYYY-MM-DD
/// 可带时间）、List 取首项；非法/空返回 None（进无日期列表）。
pub fn calendar_date_text(value: &PropValue) -> Option<String> {
    let text = match value {
        PropValue::Date(d) | PropValue::DateTime(d) => d.clone(),
        PropValue::Text(t) => t.trim().to_string(),
        PropValue::List(items) => items.first()?.trim().to_string(),
        _ => return None,
    };
    let parsed = parse_date_str(&text)?;
    let (y, m, d) = civil_from_days(parsed.days);
    Some(match parsed.secs {
        Some(secs) => format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}",
            secs / 3600,
            (secs % 3600) / 60
        ),
        None => format!("{y:04}-{m:02}-{d:02}"),
    })
}

const STATUS_COLORS: &[(&str, &str)] = &[
    ("进行中", "#7c5cff"),
    ("待开始", "#e8a13a"),
    ("已完成", "#3aa655"),
    ("已取消", "#8a8a8a"),
    ("高", "#d64545"),
    ("中", "#e8a13a"),
    ("低", "#4a90d9"),
];
const PALETTE: &[&str] = &[
    "#7c5cff", "#4a90d9", "#3aa655", "#e8a13a", "#d6457a", "#2aa5a0",
];

/// colorField 值 -> 条目颜色：#rrggbb 原样；常见状态词映射；
/// 其他文本按哈希进调色板（同值同色、确定性）。
pub fn calendar_color(value: &PropValue) -> Option<String> {
    let text = value.display();
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.len() == 7 && text.starts_with('#') && text[1..].bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Some(text.to_string());
    }
    if let Some((_, color)) = STATUS_COLORS.iter().find(|(k, _)| *k == text) {
        return Some(color.to_string());
    }
    let hash = text
        .bytes()
        .fold(0usize, |a, b| a.wrapping_mul(31) + b as usize);
    Some(PALETTE[hash % PALETTE.len()].to_string())
}

/// 行集 -> (有日期条目, 无日期行下标)。end 早于 start 时忽略 end
/// （单日条目），不报错。
pub fn calendar_entries(
    def: &BaseDef,
    fields: &CalendarFields,
    notes: &[NoteData],
    rows: &[usize],
) -> (Vec<CalendarEntry>, Vec<usize>) {
    let draggable = !fields.date.starts_with("formula.");
    let mut entries = Vec::new();
    let mut undated = Vec::new();
    for &i in rows {
        let note = &notes[i];
        let start = calendar_date_text(&cell_value_in(def, note, &fields.date, Some(notes)));
        let Some(start) = start else {
            undated.push(i);
            continue;
        };
        let end = fields
            .end
            .as_ref()
            .and_then(|f| calendar_date_text(&cell_value_in(def, note, f, Some(notes))))
            .filter(|e| e.as_str() >= start.as_str());
        let title = fields
            .title
            .as_ref()
            .map(|f| cell_value_in(def, note, f, Some(notes)).display())
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| note.title.clone());
        let color = fields
            .color
            .as_ref()
            .and_then(|f| calendar_color(&cell_value_in(def, note, f, Some(notes))));
        entries.push(CalendarEntry {
            note_idx: i,
            title,
            start,
            end,
            color,
            draggable,
        });
    }
    (entries, undated)
}

/// 拖拽改期写回计划：返回 (属性名, Some(新值)/None(删除属性)) 列表。
/// - dateField 为公式 -> Err（只读）；
/// - 原无 end 且新跨度为单日 -> 不凭空创建 end 属性；
/// - 原有 end -> 同步写新 end（保时长由宿主 drop 计算保证）；
/// - undo = 用 from/to 互换再调一次（原无 end 时删掉拖拽新建的 end）。
pub fn plan_reschedule(
    fields: &CalendarFields,
    from_start: &str,
    from_end: Option<&str>,
    to_start: &str,
    to_end: &str,
) -> Result<Vec<(String, Option<String>)>, String> {
    if fields.date.starts_with("formula.") {
        return Err(format!(
            "dateField「{}」是公式列，只读，不能拖拽改期",
            fields.date
        ));
    }
    let mut writes = vec![(fields.date.clone(), Some(to_start.to_string()))];
    if let Some(end_field) = &fields.end {
        if end_field.starts_with("formula.") {
            // end 是公式：只写 start。
        } else if from_end.is_some() {
            writes.push((end_field.clone(), Some(to_end.to_string())));
        } else if to_end != to_start {
            writes.push((end_field.clone(), Some(to_end.to_string())));
        }
    }
    let _ = from_start;
    Ok(writes)
}

/// 无日期行拖入/点选排期计划：只写 dateField（公式则 Err）。
pub fn plan_schedule(
    fields: &CalendarFields,
    day: &str,
) -> Result<Vec<(String, Option<String>)>, String> {
    plan_reschedule(fields, "", None, day, day)
}

/// 从 filters 里提取 file.inFolder("x") 的文件夹（双击新建笔记落点）；
/// 无则 None（调用方回退 .base 所在文件夹）。
pub fn filter_folder(def: &BaseDef) -> Option<String> {
    fn scan(f: &Filter) -> Option<String> {
        match f {
            Filter::Expr(expr) => {
                let start = expr.find("inFolder(")? + "inFolder(".len();
                let rest = expr[start..].trim_start();
                let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
                let inner = &rest[quote.len_utf8()..];
                let end = inner.find(quote)?;
                Some(inner[..end].to_string())
            }
            Filter::And(items) | Filter::Or(items) | Filter::Not(items) => {
                items.iter().find_map(scan)
            }
        }
    }
    def.filters.as_ref().and_then(scan)
}

/// 保守写回：只改/加指定视图的单个标量键（如 mode），
/// 其余行（注释、未知键、格式）原样保留。视图按出现顺序定位
/// （含未知 type 的视图也计数，与 parse 跳过逻辑对齐需调用方保证
/// 目标视图在文件中的序号；这里按 `- type:` 条目顺序数）。
pub fn update_view_scalar(text: &str, view_idx: usize, key: &str, value: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    // 找 views: 顶层键
    let views_at = lines.iter().position(|l| l.starts_with("views:"))?;
    // 收集视图条目起始行（缩进 + "- "）
    let mut starts = Vec::new();
    for (i, line) in lines.iter().enumerate().skip(views_at + 1) {
        if !line.trim().is_empty() && !line.starts_with(char::is_whitespace) {
            break; // 下一个顶层键
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with("- ") || trimmed == "-" {
            starts.push(i);
        }
    }
    let start = *starts.get(view_idx)?;
    let end = starts.get(view_idx + 1).copied().unwrap_or(lines.len());
    // 条目内键缩进：首个非条目行的缩进，缺省 4。
    let key_indent = lines[start + 1..end]
        .iter()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .unwrap_or(4);
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    for i in start..end {
        let trimmed = lines[i].trim_start();
        let body = trimmed.strip_prefix("- ").unwrap_or(trimmed);
        if body.starts_with(&format!("{key}:")) {
            let indent = lines[i].len() - trimmed.len() + (trimmed.len() - body.len());
            out[i] = format!("{}{key}: {}", " ".repeat(indent), yaml_scalar(value));
            return Some(out.join("\n") + "\n");
        }
    }
    out.insert(
        end,
        format!("{}{key}: {}", " ".repeat(key_indent), yaml_scalar(value)),
    );
    Some(out.join("\n") + "\n")
}

// ---------------------------------------------------------------------------
// 序列化回 YAML（只保证 parse_base 能读回等价结构）
// ---------------------------------------------------------------------------

fn yaml_scalar(s: &str) -> String {
    let needs_quote = s.is_empty()
        || s.trim() != s
        || s.eq_ignore_ascii_case("null")
        || s == "~"
        || s.eq_ignore_ascii_case("true")
        || s.eq_ignore_ascii_case("false")
        || s.parse::<f64>().is_ok()
        || s.starts_with([
            '-', '?', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@',
            '`',
        ])
        || s.contains([':', '#', '[', ']', '{', '}', '"', '\'', '\n', '\t'])
        || s.contains(", ");
    if needs_quote {
        let escaped = s
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\t', "\\t");
        format!("\"{escaped}\"")
    } else {
        s.to_string()
    }
}

fn write_filter(out: &mut String, f: &Filter, indent: usize) {
    let pad = " ".repeat(indent);
    match f {
        Filter::Expr(expr) => {
            out.push_str(&format!("{pad}{}\n", yaml_scalar(expr)));
        }
        Filter::And(items) | Filter::Or(items) | Filter::Not(items) => {
            let key = match f {
                Filter::And(_) => "and",
                Filter::Or(_) => "or",
                _ => "not",
            };
            if items.is_empty() {
                out.push_str(&format!("{pad}{key}: []\n"));
                return;
            }
            out.push_str(&format!("{pad}{key}:\n"));
            for item in items {
                match item {
                    Filter::Expr(expr) => {
                        out.push_str(&format!("{pad}  - {}\n", yaml_scalar(expr)));
                    }
                    nested => {
                        // 嵌套 and/or/not：列表项内放 map
                        let mut buf = String::new();
                        write_filter(&mut buf, nested, indent + 4);
                        let mut lines = buf.lines();
                        if let Some(first) = lines.next() {
                            out.push_str(&format!("{pad}  - {}\n", first.trim_start()));
                        }
                        for line in lines {
                            out.push_str(line);
                            out.push('\n');
                        }
                    }
                }
            }
        }
    }
}

/// 序列化为 YAML（UI 改列宽/排序后保存用）。
pub fn to_yaml(def: &BaseDef) -> String {
    let mut out = String::new();
    if let Some(filters) = &def.filters {
        out.push_str("filters:\n");
        write_filter(&mut out, filters, 2);
    }
    if !def.formulas.is_empty() {
        out.push_str("formulas:\n");
        for (name, expr) in &def.formulas {
            out.push_str(&format!("  {}: {}\n", yaml_scalar(name), yaml_scalar(expr)));
        }
    }
    if !def.display_names.is_empty() || !def.relations.is_empty() {
        out.push_str("properties:\n");
        let mut names: std::collections::BTreeSet<&String> = def.display_names.keys().collect();
        names.extend(def.relations.keys());
        for name in names {
            out.push_str(&format!("  {}:\n", yaml_scalar(name)));
            if let Some(display) = def.display_names.get(name) {
                out.push_str(&format!("    displayName: {}\n", yaml_scalar(display)));
            }
            if let Some(rel) = def.relations.get(name) {
                match (&rel.folder, &rel.filter) {
                    (Some(folder), None) => {
                        out.push_str(&format!("    relation: {}\n", yaml_scalar(folder)));
                    }
                    _ => {
                        out.push_str("    relation:\n");
                        if let Some(folder) = &rel.folder {
                            out.push_str(&format!("      folder: {}\n", yaml_scalar(folder)));
                        }
                        if let Some(filter) = &rel.filter {
                            out.push_str("      filter:\n");
                            write_filter(&mut out, filter, 8);
                        }
                    }
                }
            }
        }
    }
    out.push_str("views:\n");
    for view in &def.views {
        let kind = match view.kind {
            ViewKind::Table => "table",
            ViewKind::Board => "board",
            ViewKind::Cards => "cards",
            ViewKind::Calendar => "calendar",
        };
        out.push_str(&format!("  - type: {kind}\n"));
        out.push_str(&format!("    name: {}\n", yaml_scalar(&view.name)));
        let columns: Vec<String> = view.columns.iter().map(|c| yaml_scalar(c)).collect();
        out.push_str(&format!("    order: [{}]\n", columns.join(", ")));
        if !view.sort.is_empty() {
            out.push_str("    sort:\n");
            for spec in &view.sort {
                out.push_str(&format!(
                    "      - property: {}\n        direction: {}\n",
                    yaml_scalar(&spec.property),
                    if spec.descending { "DESC" } else { "ASC" }
                ));
            }
        }
        if let Some(group_by) = &view.group_by {
            out.push_str(&format!("    groupBy: {}\n", yaml_scalar(group_by)));
        }
        if !view.column_widths.is_empty() {
            out.push_str("    columnWidths:\n");
            for (col, w) in &view.column_widths {
                out.push_str(&format!("      {}: {}\n", yaml_scalar(col), fmt_num(*w)));
            }
        }
        if !view.summaries.is_empty() {
            out.push_str("    summaries:\n");
            for (col, agg) in &view.summaries {
                out.push_str(&format!(
                    "      {}: {}\n",
                    yaml_scalar(col),
                    yaml_scalar(agg)
                ));
            }
        }
        for (key, value) in [
            ("dateField", &view.date_field),
            ("endField", &view.end_field),
            ("titleField", &view.title_field),
            ("colorField", &view.color_field),
            ("mode", &view.calendar_mode),
        ] {
            if let Some(value) = value {
                out.push_str(&format!("    {key}: {}\n", yaml_scalar(value)));
            }
        }
        for line in &view.extra {
            out.push_str(line);
            out.push('\n');
        }
    }
    for line in &def.extra {
        out.push_str(line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(path: &str) -> NoteData {
        let (folder, file) = match path.rsplit_once('/') {
            Some((f, file)) => (f.to_string(), file),
            None => (String::new(), path),
        };
        NoteData {
            rel_path: path.to_string(),
            title: file.trim_end_matches(".md").to_string(),
            folder,
            tags: Vec::new(),
            props: BTreeMap::new(),
            links: Vec::new(),
            mtime: None,
            ctime: None,
            size: 0,
        }
    }

    fn with_props(mut n: NoteData, props: &[(&str, PropValue)]) -> NoteData {
        for (k, v) in props {
            n.props.insert(k.to_string(), v.clone());
        }
        n
    }

    fn text(s: &str) -> PropValue {
        PropValue::Text(s.to_string())
    }

    fn eval_ok(def: &BaseDef, note: &NoteData, expr: &str) -> PropValue {
        eval_formula(def, note, expr).unwrap_or_else(|e| panic!("{expr} 应求值成功：{e}"))
    }

    #[test]
    fn parse_sample_and_roundtrip() {
        let def = parse_base(sample_base_yaml()).unwrap();
        assert_eq!(def.views.len(), 4);
        assert_eq!(def.views[2].kind, ViewKind::Cards);
        assert_eq!(def.views[3].kind, ViewKind::Calendar);
        assert_eq!(def.views[3].date_field.as_deref(), Some("due"));
        assert_eq!(def.views[0].kind, ViewKind::Table);
        assert_eq!(def.views[1].kind, ViewKind::Board);
        assert_eq!(def.views[1].group_by.as_deref(), Some("status"));
        assert_eq!(def.views[0].sort.len(), 1);
        assert_eq!(def.views[0].sort[0].property, "due");
        assert!(!def.views[0].sort[0].descending);
        assert_eq!(def.views[0].column_widths.get("status"), Some(&120.0));
        assert_eq!(def.formulas.len(), 4);
        assert_eq!(def.formulas[0].0, "剩余天数");
        assert_eq!(
            def.relations.get("任务").and_then(|r| r.folder.as_deref()),
            Some("任务")
        );
        assert_eq!(
            def.views[0]
                .summaries
                .get("formula.总工时")
                .map(|s| s.as_str()),
            Some("sum")
        );
        assert_eq!(
            def.display_names.get("status").map(|s| s.as_str()),
            Some("状态")
        );
        assert!(matches!(def.filters, Some(Filter::And(_))));

        let reparsed = parse_base(&to_yaml(&def)).unwrap();
        assert_eq!(reparsed, def);
    }

    #[test]
    fn roundtrip_nested_filters() {
        let def = parse_base(
            r#"
filters:
  or:
    - file.hasTag("重要")
    - and:
        - status == "进行中"
        - not:
            - priority == "低"
views:
  - type: cards
    name: 卡片
    columns: [file.name, status]
"#,
        )
        .unwrap();
        assert_eq!(def.views[0].kind, ViewKind::Cards);
        assert_eq!(parse_base(&to_yaml(&def)).unwrap(), def);
    }

    #[test]
    fn filters_and_or_not_and_methods() {
        let def = parse_base(
            r#"
filters:
  and:
    - file.inFolder("项目")
    - status != "已完成"
"#,
        )
        .unwrap();
        let doing = with_props(note("项目/甲.md"), &[("status", text("进行中"))]);
        let sub = with_props(note("项目/子/乙.md"), &[("status", text("进行中"))]);
        let done = with_props(note("项目/丙.md"), &[("status", text("已完成"))]);
        let outside = with_props(note("笔记/丁.md"), &[("status", text("进行中"))]);
        let no_status = note("项目/戊.md");
        assert!(matches(&def, &doing));
        assert!(matches(&def, &sub)); // inFolder 含子文件夹
        assert!(!matches(&def, &done));
        assert!(!matches(&def, &outside));
        assert!(matches(&def, &no_status)); // 缺失属性 != 已完成

        let def = parse_base(
            r#"
filters:
  or:
    - file.hasTag("重要")
    - priority >= 3
"#,
        )
        .unwrap();
        let mut tagged = note("a.md");
        tagged.tags = vec!["重要/紧急".to_string()];
        assert!(matches(&def, &tagged)); // 嵌套标签
        let urgent = with_props(note("b.md"), &[("priority", PropValue::Number(5.0))]);
        assert!(matches(&def, &urgent));
        assert!(!matches(&def, &note("c.md")));

        let def = parse_base(
            r#"
filters:
  not:
    - file.hasLink("归档")
    - tags.contains("草稿")
"#,
        )
        .unwrap();
        let mut linked = note("d.md");
        linked.links = vec!["资料/归档.md".to_string()];
        assert!(!matches(&def, &linked)); // hasLink 按标题匹配
        let mut draft = note("e.md");
        draft.tags = vec!["草稿".to_string()];
        assert!(!matches(&def, &draft));
        assert!(matches(&def, &note("f.md")));

        // 直接列表 = and；单个字符串
        let def = parse_base("filters:\n  - status == \"进行中\"\n").unwrap();
        assert!(matches(&def, &doing));
        let def = parse_base("filters: status == \"进行中\"\n").unwrap();
        assert!(matches(&def, &doing));
        assert!(!matches(&def, &done));
    }

    #[test]
    fn formula_arithmetic_string_date_if() {
        let def = parse_base(sample_base_yaml()).unwrap();
        let n = with_props(
            note("项目/甲.md"),
            &[
                ("status", text("进行中")),
                ("due", PropValue::Date("2026-01-10".to_string())),
                ("score", PropValue::Number(7.5)),
            ],
        );
        assert_eq!(eval_ok(&def, &n, "1 + 2 * 3"), PropValue::Number(7.0));
        assert_eq!(eval_ok(&def, &n, "score * 2 + 1"), PropValue::Number(16.0));
        assert_eq!(eval_ok(&def, &n, "round(score)"), PropValue::Number(8.0));
        assert_eq!(eval_ok(&def, &n, "status + \"!\""), text("进行中!"));
        assert_eq!(
            eval_ok(&def, &n, "status.contains(\"进行\")"),
            PropValue::Bool(true)
        );
        assert_eq!(eval_ok(&def, &n, "status.length"), PropValue::Number(3.0));
        // 日期差（固定日期，不依赖 today）
        assert_eq!(
            eval_ok(&def, &n, "(date(due) - date(\"2026-01-01\")).days"),
            PropValue::Number(9.0)
        );
        assert_eq!(
            eval_ok(&def, &n, "date(due) - date(\"2026-01-01\")"),
            PropValue::Number(9.0)
        );
        assert_eq!(
            eval_ok(&def, &n, "date(due) + 5"),
            PropValue::Date("2026-01-15".to_string())
        );
        assert_eq!(
            eval_ok(&def, &n, "if(score > 5, \"高\", \"低\")"),
            text("高")
        );
        assert_eq!(
            eval_ok(&def, &n, "isEmpty(不存在的属性)"),
            PropValue::Bool(true)
        );
        assert_eq!(eval_ok(&def, &n, "不存在的属性"), PropValue::Null);
        assert_eq!(
            eval_ok(&def, &n, "file.name + \"@\" + file.folder"),
            text("甲@项目")
        );
        // 裸名引用公式 / formula. 前缀
        assert!(matches!(
            eval_ok(&def, &n, "formula.剩余天数"),
            PropValue::Number(_)
        ));
        // 错误不崩
        assert!(eval_formula(&def, &n, "1 / 0").is_err());
        assert!(eval_formula(&def, &n, "nosuchfn(1)").is_err());
        assert!(eval_formula(&def, &n, "1 +").is_err());
        assert!(eval_formula(&def, &n, "date(\"不是日期\")").is_err());
    }

    #[test]
    fn query_sort_null_last() {
        let def = parse_base(
            r#"
views:
  - type: table
    name: 表格
    order: [file.name, due]
    sort:
      - property: due
        direction: ASC
"#,
        )
        .unwrap();
        let notes = vec![
            with_props(
                note("b.md"),
                &[("due", PropValue::Date("2026-03-01".into()))],
            ),
            note("a.md"), // 无 due
            with_props(
                note("c.md"),
                &[("due", PropValue::Date("2026-01-01".into()))],
            ),
        ];
        let rows = query(&def, &def.views[0], &notes);
        assert_eq!(rows, vec![2, 0, 1]); // 日期升序，Null 最后

        let mut desc = def.views[0].clone();
        desc.sort[0].descending = true;
        let rows = query(&def, &desc, &notes);
        assert_eq!(rows, vec![0, 2, 1]); // 降序 Null 仍最后

        // 无 sort 按标题
        let mut plain = def.views[0].clone();
        plain.sort.clear();
        assert_eq!(query(&def, &plain, &notes), vec![1, 0, 2]);
    }

    #[test]
    fn group_notes_board() {
        let def = parse_base(sample_base_yaml()).unwrap();
        let board = &def.views[1];
        let notes = vec![
            with_props(note("项目/甲.md"), &[("status", text("进行中"))]),
            with_props(note("项目/乙.md"), &[("status", text("待办"))]),
            with_props(note("项目/丙.md"), &[("status", text("进行中"))]),
            note("项目/丁.md"), // 无 status
            with_props(note("项目/戊.md"), &[("status", text("已完成"))]), // 被过滤
        ];
        let rows = query(&def, board, &notes);
        let groups = group_notes(&def, board, &notes, &rows);
        // board 无 sort → rows 按标题（丁<丙<乙<甲），分组按首次出现保序
        let names: Vec<&str> = groups.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["（无）", "进行中", "待办"]);
        assert_eq!(groups[0].1, vec![3]);
        assert_eq!(groups[1].1.len(), 2);

        // List 值取首项；无 group_by 按第一个非 file.name 列
        let def2 = parse_base("views:\n  - type: board\n    order: [file.name, labels]\n").unwrap();
        let notes2 = vec![
            with_props(
                note("x.md"),
                &[("labels", PropValue::List(vec!["红".into(), "蓝".into()]))],
            ),
            with_props(note("y.md"), &[("labels", PropValue::List(vec![]))]),
        ];
        let rows2 = query(&def2, &def2.views[0], &notes2);
        let groups2 = group_notes(&def2, &def2.views[0], &notes2, &rows2);
        assert_eq!(groups2[0].0, "红");
        assert_eq!(groups2[1].0, "（无）");
    }

    #[test]
    fn cell_value_and_display_name() {
        let def = parse_base(sample_base_yaml()).unwrap();
        let mut n = with_props(
            note("项目/甲.md"),
            &[
                ("status", text("进行中")),
                ("due", PropValue::Date("2999-01-01".into())),
            ],
        );
        n.mtime = Some(0);
        n.size = 42;
        assert_eq!(cell_value(&def, &n, "file.name"), text("甲"));
        assert_eq!(cell_value(&def, &n, "file.folder"), text("项目"));
        assert_eq!(cell_value(&def, &n, "file.size"), PropValue::Number(42.0));
        assert_eq!(
            cell_value(&def, &n, "file.mtime"),
            PropValue::DateTime("1970-01-01T00:00:00".into())
        );
        assert_eq!(cell_value(&def, &n, "status"), text("进行中"));
        assert_eq!(cell_value(&def, &n, "不存在"), PropValue::Null);
        assert!(matches!(
            cell_value(&def, &n, "formula.剩余天数"),
            PropValue::Number(_)
        ));
        assert_eq!(display_name(&def, "status"), "状态");
        assert_eq!(display_name(&def, "file.name"), "名称");
        assert_eq!(display_name(&def, "file.mtime"), "修改时间");
        assert_eq!(display_name(&def, "formula.剩余天数"), "剩余天数");
        assert_eq!(display_name(&def, "priority"), "优先级");
        assert_eq!(display_name(&def, "other"), "other");
    }

    #[test]
    fn bad_yaml_and_expr_errors() {
        // 块标量报错带行号
        let err = parse_base("formulas:\n  x: |\n    1 + 2\n").unwrap_err();
        assert!(err.contains("第 2 行"), "{err}");
        // Tab 缩进
        let err = parse_base("views:\n\t- type: table\n").unwrap_err();
        assert!(err.contains("第 2 行"), "{err}");
        // 坏过滤表达式
        let err = parse_base("filters:\n  - status ==\n").unwrap_err();
        assert!(err.contains("第 2 行"), "{err}");
        // 坏公式表达式
        assert!(parse_base("formulas:\n  x: 1 +\n").is_err());
        // 锚点不支持
        assert!(parse_base("filters: &a status\n").is_err());
        // 顶层不是 map
        assert!(parse_base("- a\n- b\n").is_err());
        // 缩进不一致
        assert!(parse_base("views:\n  - type: table\n name: x\n").is_err());
    }

    #[test]
    fn unknown_keys_and_view_types() {
        let def = parse_base(
            r#"
someObsidianField: whatever
another:
  nested: true
views:
  - type: map
    name: 地图
  - type: table
    name: 表格
    limit: 100
"#,
        )
        .unwrap();
        assert_eq!(def.views.len(), 1); // 未知 type 跳过
        assert_eq!(def.views[0].name, "表格");

        // views 缺失 / 全部未知 → 默认 table
        let def = parse_base("filters: status == \"x\"\n").unwrap();
        assert_eq!(def.views.len(), 1);
        assert_eq!(def.views[0].kind, ViewKind::Table);
        let def = parse_base("views:\n  - type: map\n").unwrap();
        assert_eq!(def.views.len(), 1);
        assert_eq!(def.views[0].kind, ViewKind::Table);

        // 空文件
        let def = parse_base("").unwrap();
        assert!(def.filters.is_none());
        assert_eq!(def.views.len(), 1);
    }

    #[test]
    fn yaml_subset_features() {
        // 注释、引号标量、groupBy map 形式、sort DESC、序列与父 key 同缩进
        let def = parse_base(
            r#"
# 注释行
properties:
  status:
    displayName: "状 # 态"
views:
  - type: board
    name: '看板'
    groupBy:
      property: status
      direction: ASC
    sort:
    - property: due
      direction: DESC
"#,
        )
        .unwrap();
        assert_eq!(
            def.display_names.get("status").map(|s| s.as_str()),
            Some("状 # 态")
        );
        assert_eq!(def.views[0].name, "看板");
        assert_eq!(def.views[0].group_by.as_deref(), Some("status"));
        assert!(def.views[0].sort[0].descending);
    }

    fn relation_fixture() -> (BaseDef, Vec<NoteData>) {
        let def = parse_base(
            r#"
formulas:
  完成率: rollup("任务", "done", "checked")
  总工时: rollup("任务", "hours", "sum")
properties:
  任务:
    relation: 任务
views:
  - type: table
    order: [file.name, 任务, formula.完成率]
    summaries:
      formula.总工时: sum
"#,
        )
        .unwrap();
        let task = |name: &str, done: Option<bool>, hours: Option<f64>, due: &str| {
            let mut props = vec![("due", PropValue::Date(due.to_string()))];
            if let Some(d) = done {
                props.push(("done", PropValue::Bool(d)));
            }
            if let Some(h) = hours {
                props.push(("hours", PropValue::Number(h)));
            }
            with_props(note(&format!("任务/{name}.md")), &props)
        };
        let project = with_props(
            note("项目/甲.md"),
            &[(
                "任务",
                PropValue::List(vec![
                    "[[任务/A]]".into(),
                    "[[B|别名]]".into(),
                    "[[任务/C#小节]]".into(),
                    "[[不存在]]".into(),
                    "[[任务/A]]".into(),
                ]),
            )],
        );
        let empty = with_props(note("项目/乙.md"), &[("任务", PropValue::List(vec![]))]);
        let notes = vec![
            project,
            empty,
            task("A", Some(true), Some(2.0), "2026-12-20"),
            task("B", Some(false), Some(3.5), "2026-12-28"),
            task("C", None, None, "2026-12-25"),
        ];
        (def, notes)
    }

    #[test]
    fn relation_parse_resolve_and_candidates() {
        let (def, notes) = relation_fixture();
        // 解析：路径/标题/锚点/别名，去重，未解析跳过
        assert_eq!(
            relation_target_paths(&notes[0], "任务", &notes),
            vec!["任务/A.md", "任务/B.md", "任务/C.md"]
        );
        // 候选只含声明文件夹
        let cands = relation_candidates(&def, "任务", &notes);
        assert_eq!(cands.len(), 3);
        // 双向反查
        assert_eq!(
            incoming_source_paths(&notes[2], "任务", &notes),
            vec!["项目/甲.md"]
        );
        // roundtrip 保 relation + summaries
        assert_eq!(parse_base(&to_yaml(&def)).unwrap(), def);
    }

    #[test]
    fn rollup_aggregates_and_empty_semantics() {
        let (def, notes) = relation_fixture();
        let eval = |expr: &str| eval_formula_in(&def, &notes[0], expr, Some(&notes)).unwrap();
        assert_eq!(
            eval(r#"rollup("任务","done","count")"#),
            PropValue::Number(3.0)
        );
        assert_eq!(
            eval(r#"rollup("任务","done","checked")"#),
            PropValue::Number(50.0)
        );
        assert_eq!(
            eval(r#"rollup("任务","hours","sum")"#),
            PropValue::Number(5.5)
        );
        assert_eq!(
            eval(r#"rollup("任务","hours","avg")"#),
            PropValue::Number(2.75)
        );
        assert_eq!(
            eval(r#"rollup("任务","hours","min")"#),
            PropValue::Number(2.0)
        );
        assert_eq!(
            eval(r#"rollup("任务","hours","max")"#),
            PropValue::Number(3.5)
        );
        assert_eq!(
            eval(r#"rollup("任务","due","earliest")"#),
            PropValue::Date("2026-12-20".into())
        );
        assert_eq!(
            eval(r#"rollup("任务","due","latest")"#),
            PropValue::Date("2026-12-28".into())
        );
        assert_eq!(
            eval(r#"lookup("任务","file.name")"#),
            PropValue::List(vec!["A".into(), "B".into(), "C".into()])
        );
        assert_eq!(
            eval(r#"rollup("任务","done","join","/")"#),
            PropValue::Text("true/false".into())
        );
        assert_eq!(
            eval(r#"related("任务")"#),
            PropValue::List(vec!["A".into(), "B".into(), "C".into()])
        );
        // 反向 rollup：任务 A 被 1 个项目引用
        assert_eq!(
            eval_formula_in(
                &def,
                &notes[2],
                r#"rollupIncoming("任务","file.name","count")"#,
                Some(&notes)
            )
            .unwrap(),
            PropValue::Number(1.0)
        );
        // 空 relation：count=0，其余 Null（不误读为 0）
        let empty = |expr: &str| eval_formula_in(&def, &notes[1], expr, Some(&notes)).unwrap();
        assert_eq!(
            empty(r#"rollup("任务","done","count")"#),
            PropValue::Number(0.0)
        );
        assert_eq!(empty(r#"rollup("任务","hours","sum")"#), PropValue::Null);
        assert_eq!(empty(r#"rollup("任务","done","checked")"#), PropValue::Null);
        // 公式列 + 列汇总
        assert_eq!(
            cell_value_in(&def, &notes[0], "formula.完成率", Some(&notes)),
            PropValue::Number(50.0)
        );
        assert_eq!(
            column_summary(&def, &notes, &[0, 1], "formula.总工时", "sum"),
            PropValue::Number(5.5)
        );
        // 未知聚合报错
        assert!(eval_formula_in(
            &def,
            &notes[0],
            r#"rollup("任务","done","median")"#,
            Some(&notes)
        )
        .is_err());
    }

    #[test]
    fn rollup_cycle_is_guarded() {
        // 甲 -> 乙 -> 甲，公式互相 rollup：深度防护返回 Err/Null 不死循环
        let def = parse_base(
            "formulas:\n  x: rollup(\"rel\", \"formula.x\", \"sum\")\nviews:\n  - type: table\n",
        )
        .unwrap();
        let a = with_props(
            note("甲.md"),
            &[("rel", PropValue::List(vec!["[[乙]]".into()]))],
        );
        let b = with_props(
            note("乙.md"),
            &[("rel", PropValue::List(vec!["[[甲]]".into()]))],
        );
        let notes = vec![a, b];
        let v = cell_value_in(&def, &notes[0], "formula.x", Some(&notes));
        assert_eq!(v, PropValue::Null);
    }

    #[test]
    fn cell_cache_incremental_invalidation() {
        let (def, mut notes) = relation_fixture();
        // 扩到 200 个项目各挂 1 个任务，验证只失效受影响行
        for i in 0..200 {
            notes.push(with_props(
                note(&format!("任务/T{i}.md")),
                &[("done", PropValue::Bool(i % 2 == 0))],
            ));
            notes.push(with_props(
                note(&format!("项目/P{i}.md")),
                &[("任务", PropValue::List(vec![format!("[[任务/T{i}]]")]))],
            ));
        }
        let mut cache = CellCache::new();
        for n in notes.clone() {
            cache.get(&def, &n, "formula.完成率", &notes);
        }
        let computes_before = cache.computes;
        // 改一个任务：只失效它自己 + 引用它的项目
        let invalidated = cache.invalidate(&notes, &["任务/T7.md".to_string()]);
        assert!(invalidated <= 2, "失效行数应很小，实际 {invalidated}");
        for n in notes.clone() {
            cache.get(&def, &n, "formula.完成率", &notes);
        }
        assert!(
            cache.computes - computes_before <= 2,
            "增量重算应只算受影响行"
        );
    }

    #[test]
    fn formula_function_library_expansion() {
        let def = parse_base("views:\n  - type: table\n").unwrap();
        let n = note("甲.md");
        let eval = |expr: &str| eval_ok(&def, &n, expr);
        assert_eq!(eval(r#"lower("AbC")"#), text("abc"));
        assert_eq!(eval(r#"concat("a", "-", "b")"#), text("a-b"));
        assert_eq!(eval(r#"coalesce(null, "", "x")"#), text("x"));
        assert_eq!(
            eval(r#"split("a, b,c", ",")"#),
            PropValue::List(vec!["a".into(), "b".into(), "c".into()])
        );
        assert_eq!(eval(r#"contains("hello", "ell")"#), PropValue::Bool(true));
        assert_eq!(
            eval(r#"year(date("2026-12-25"))"#),
            PropValue::Number(2026.0)
        );
        assert_eq!(
            eval(r#"dateAdd(date("2026-01-31"), 1, "month")"#),
            PropValue::Date("2026-02-28".into())
        );
        assert_eq!(
            eval(r#"dateDiff(date("2026-12-25"), date("2026-12-20"))"#),
            PropValue::Number(5.0)
        );
        assert_eq!(eval("sqrt(9) + pow(2, 3)"), PropValue::Number(11.0));
        assert_eq!(
            eval(r#"weekday(date("2026-12-25"))"#),
            PropValue::Number(5.0)
        );
    }

    #[test]
    fn calendar_view_parse_roundtrip_unknown_keys() {
        let def = parse_base(
            "customTop: keep-me\nviews:\n  - type: calendar\n    name: 日历\n    dateField: due\n    endField: end\n    titleField: name2\n    colorField: status\n    mode: week\n    futureKey: abc\n    nested:\n      a: 1\n",
        )
        .unwrap();
        let view = &def.views[0];
        assert_eq!(view.kind, ViewKind::Calendar);
        assert_eq!(view.date_field.as_deref(), Some("due"));
        assert_eq!(view.end_field.as_deref(), Some("end"));
        assert_eq!(view.title_field.as_deref(), Some("name2"));
        assert_eq!(view.color_field.as_deref(), Some("status"));
        assert_eq!(view.calendar_mode.as_deref(), Some("week"));
        // 未知键（顶层+视图+嵌套）写回不丢且可再解析等价
        let yaml = to_yaml(&def);
        assert!(yaml.contains("customTop: keep-me"), "{yaml}");
        assert!(yaml.contains("futureKey: abc"), "{yaml}");
        assert!(yaml.contains("nested:"), "{yaml}");
        assert_eq!(parse_base(&yaml).unwrap(), def);
    }

    #[test]
    fn calendar_fields_autodetect_and_entries() {
        let def = parse_base("views:\n  - type: calendar\n    colorField: status\n").unwrap();
        let notes = vec![
            with_props(
                note("项目/甲.md"),
                &[
                    ("due", PropValue::Date("2026-12-24".into())),
                    ("end", PropValue::Date("2026-12-26".into())),
                    ("status", text("进行中")),
                ],
            ),
            with_props(
                note("项目/乙.md"),
                &[("due", text("不是日期")), ("status", text("#12ab34"))],
            ),
            note("项目/丙.md"),
            with_props(
                note("项目/丁.md"),
                &[
                    ("due", PropValue::DateTime("2026-12-25T09:30".into())),
                    ("end", PropValue::Date("2026-12-20".into())), // end<start 忽略
                ],
            ),
        ];
        let rows: Vec<usize> = (0..notes.len()).collect();
        let fields = calendar_fields(&def, &def.views[0], &notes, &rows).unwrap();
        assert_eq!(fields.date, "due"); // 自动探测
        assert_eq!(fields.end.as_deref(), Some("end")); // 行集有 end 才启用
        let (entries, undated) = calendar_entries(&def, &fields, &notes, &rows);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].start, "2026-12-24");
        assert_eq!(entries[0].end.as_deref(), Some("2026-12-26")); // 多日
        assert_eq!(entries[0].color.as_deref(), Some("#7c5cff")); // 状态映射
        assert!(entries[0].draggable);
        assert_eq!(entries[1].start, "2026-12-25T09:30");
        assert_eq!(entries[1].end, None);
        assert_eq!(undated, vec![1, 2]); // 非法日期 + 无日期
        assert_eq!(calendar_color(&text("#12ab34")).as_deref(), Some("#12ab34"));
        // 无任何日期属性 -> None（UI 给配置提示）
        let bare = vec![note("x.md")];
        assert!(calendar_fields(&def, &def.views[0], &bare, &[0]).is_none());
    }

    #[test]
    fn calendar_formula_date_field_readonly() {
        let def = parse_base(
            "formulas:\n  计划日: dateAdd(date(due), 2, \"day\")\nviews:\n  - type: calendar\n    dateField: formula.计划日\n",
        )
        .unwrap();
        let notes = vec![with_props(
            note("甲.md"),
            &[("due", PropValue::Date("2026-12-24".into()))],
        )];
        let fields = calendar_fields(&def, &def.views[0], &notes, &[0]).unwrap();
        let (entries, undated) = calendar_entries(&def, &fields, &notes, &[0]);
        assert!(undated.is_empty());
        assert_eq!(entries[0].start, "2026-12-26"); // 公式日期
        assert!(!entries[0].draggable); // 只读
        assert!(plan_schedule(&fields, "2026-12-27").is_err());
    }

    #[test]
    fn calendar_reschedule_plan_semantics() {
        let fields = CalendarFields {
            date: "due".into(),
            end: Some("end".into()),
            title: None,
            color: None,
        };
        // 原有 end：双写保时长
        assert_eq!(
            plan_reschedule(
                &fields,
                "2026-12-24",
                Some("2026-12-26"),
                "2026-12-28",
                "2026-12-30"
            )
            .unwrap(),
            vec![
                ("due".into(), Some("2026-12-28".into())),
                ("end".into(), Some("2026-12-30".into())),
            ]
        );
        // 原无 end、单日：不凭空创建 end
        assert_eq!(
            plan_reschedule(&fields, "2026-12-24", None, "2026-12-28", "2026-12-28").unwrap(),
            vec![("due".into(), Some("2026-12-28".into()))]
        );
        // 原无 end、拖成跨度（周视图小时轴）：创建 end
        assert_eq!(
            plan_reschedule(
                &fields,
                "2026-12-24",
                None,
                "2026-12-28T09:00",
                "2026-12-28T10:00"
            )
            .unwrap()
            .len(),
            2
        );
        // 无日期排期只写 date
        assert_eq!(
            plan_schedule(&fields, "2026-12-25").unwrap(),
            vec![("due".into(), Some("2026-12-25".into()))]
        );
    }

    #[test]
    fn update_view_scalar_preserves_rest() {
        let text = "# 注释保留\nfilters:\n  and:\n    - file.inFolder(\"项目\")\nviews:\n  - type: table\n    name: 表格\n  - type: calendar\n    dateField: due\n    futureKey: keep\n";
        let updated = update_view_scalar(text, 1, "mode", "week").unwrap();
        assert!(updated.contains("# 注释保留"));
        assert!(updated.contains("futureKey: keep"));
        assert!(updated.contains("    mode: week"));
        let def = parse_base(&updated).unwrap();
        assert_eq!(def.views[1].calendar_mode.as_deref(), Some("week"));
        // 已有 mode 时原地改，不重复
        let again = update_view_scalar(&updated, 1, "mode", "day").unwrap();
        assert_eq!(again.matches("mode:").count(), 1);
        assert!(again.contains("mode: day"));
        assert_eq!(filter_folder(&def).as_deref(), Some("项目"));
    }
}
