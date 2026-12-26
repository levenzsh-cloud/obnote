//! LaTeX 子集排版（自研）。
//!
//! 路线评估：Quiet 用 katex-rs（原生 Rust 移植 KaTeX，依赖
//! bon/phf/serde/strum/unicode-normalization 等）生成 HTML 树，再用
//! 1,243 行 CSS 模拟 + 544K KaTeX 字体在 GPUI 里排版。整套搬入
//! 体积与维护成本过高，故自研子集：解析 LaTeX 为盒子树，用 GPUI
//! flex 排版（分式上下叠、根号、上下标、大算子上下限）。
//!
//! 支持范围：希腊字母与常用符号命令、\frac/\dfrac/\tfrac、
//! \sqrt[n]{}、上下标 ^ _、\sum/\prod/\int/\lim 上下限、
//! \left\right 定界符、\text/\mathrm/\mathbf/\mathit/\mathbb/
//! \mathcal、\begin{matrix/pmatrix/bmatrix/cases} 行列（& 与 \\）、
//! 间距命令、转义字符。未知命令原样显示为 \name（不丢字符）。

use gpui::{div, prelude::*, px, AnyElement};

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Row(Vec<Node>),
    /// (text, italic, bold)
    Text(String, bool, bool),
    Frac(Box<Node>, Box<Node>),
    Sqrt(Option<Box<Node>>, Box<Node>),
    Script {
        base: Box<Node>,
        sup: Option<Box<Node>>,
        sub: Option<Box<Node>>,
    },
    /// 大算子（∑/∏/∫/lim）：上下限叠排。
    BigOp {
        sym: String,
        sup: Option<Box<Node>>,
        sub: Option<Box<Node>>,
    },
    /// 矩阵/分段：行 × 列，left/right 为定界符。
    Matrix {
        rows: Vec<Vec<Node>>,
        left: &'static str,
        right: &'static str,
    },
}

fn symbol(name: &str) -> Option<&'static str> {
    Some(match name {
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" | "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" | "vartheta" => "θ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" => "π",
        "rho" => "ρ",
        "sigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" | "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Upsilon" => "Υ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "forall" => "∀",
        "exists" => "∃",
        "nexists" => "∄",
        "in" => "∈",
        "notin" => "∉",
        "ni" => "∋",
        "subset" => "⊂",
        "supset" => "⊃",
        "subseteq" => "⊆",
        "supseteq" => "⊇",
        "cup" => "∪",
        "cap" => "∩",
        "emptyset" | "varnothing" => "∅",
        "setminus" => "∖",
        "cdot" => "·",
        "cdots" => "⋯",
        "ldots" | "dots" => "…",
        "vdots" => "⋮",
        "ddots" => "⋱",
        "times" => "×",
        "div" => "÷",
        "pm" => "±",
        "mp" => "∓",
        "ast" => "∗",
        "star" => "⋆",
        "circ" => "∘",
        "bullet" => "•",
        "oplus" => "⊕",
        "otimes" => "⊗",
        "odot" => "⊙",
        "leq" | "le" => "≤",
        "geq" | "ge" => "≥",
        "neq" | "ne" => "≠",
        "approx" => "≈",
        "equiv" => "≡",
        "sim" => "∼",
        "simeq" => "≃",
        "cong" => "≅",
        "propto" => "∝",
        "ll" => "≪",
        "gg" => "≫",
        "prec" => "≺",
        "succ" => "≻",
        "preceq" => "≼",
        "succeq" => "≽",
        "to" | "rightarrow" => "→",
        "leftarrow" => "←",
        "Rightarrow" => "⇒",
        "Leftarrow" => "⇐",
        "leftrightarrow" => "↔",
        "Leftrightarrow" => "⇔",
        "uparrow" => "↑",
        "downarrow" => "↓",
        "mapsto" => "↦",
        "longrightarrow" => "⟶",
        "implies" => "⟹",
        "iff" => "⟺",
        "land" | "wedge" => "∧",
        "lor" | "vee" => "∨",
        "lnot" | "neg" => "¬",
        "angle" => "∠",
        "perp" => "⊥",
        "parallel" => "∥",
        "triangle" => "△",
        "square" => "□",
        "diamond" => "◇",
        "prime" => "′",
        "degree" => "°",
        "hbar" => "ℏ",
        "ell" => "ℓ",
        "Re" => "ℜ",
        "Im" => "ℑ",
        "aleph" => "ℵ",
        "sin" => "sin",
        "cos" => "cos",
        "tan" => "tan",
        "cot" => "cot",
        "sec" => "sec",
        "csc" => "csc",
        "arcsin" => "arcsin",
        "arccos" => "arccos",
        "arctan" => "arctan",
        "sinh" => "sinh",
        "cosh" => "cosh",
        "tanh" => "tanh",
        "log" => "log",
        "ln" => "ln",
        "exp" => "exp",
        "max" => "max",
        "min" => "min",
        "sup" => "sup",
        "inf" => "inf",
        "det" => "det",
        "dim" => "dim",
        "ker" => "ker",
        "gcd" => "gcd",
        "deg" => "deg",
        "arg" => "arg",
        "langle" => "⟨",
        "rangle" => "⟩",
        "lfloor" => "⌊",
        "rfloor" => "⌋",
        "lceil" => "⌈",
        "rceil" => "⌉",
        "mid" => "∣",
        "nmid" => "∤",
        "vdash" => "⊢",
        "models" => "⊨",
        "therefore" => "∴",
        "because" => "∵",
        _ => return None,
    })
}

fn blackboard(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'R' => 'ℝ',
            'N' => 'ℕ',
            'Z' => 'ℤ',
            'Q' => 'ℚ',
            'C' => 'ℂ',
            'P' => 'ℙ',
            'H' => 'ℍ',
            _ => c,
        })
        .collect()
}

struct Parser<'a> {
    chars: Vec<char>,
    pos: usize,
    _src: &'a str,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }
    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }
    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(c) if c.is_whitespace()) {
            self.pos += 1;
        }
    }
    /// 读一个参数：{...} 组、\command 或单个字符。
    fn arg(&mut self) -> Node {
        self.skip_ws();
        match self.peek() {
            Some('{') => {
                self.pos += 1;
                let n = self.row_until(&['}']);
                if self.peek() == Some('}') {
                    self.pos += 1;
                }
                n
            }
            Some(_) => self.atom(),
            None => Node::Row(vec![]),
        }
    }
    fn command_name(&mut self) -> String {
        // 当前字符为 '\'
        self.pos += 1;
        let mut name = String::new();
        while let Some(c) = self.peek() {
            if c.is_ascii_alphabetic() {
                name.push(c);
                self.pos += 1;
            } else {
                break;
            }
        }
        if name.is_empty() {
            if let Some(c) = self.next() {
                name.push(c);
            }
        }
        name
    }
    fn atom(&mut self) -> Node {
        self.skip_ws();
        match self.peek() {
            None => Node::Row(vec![]),
            Some('{') => self.arg(),
            Some('\\') => {
                let name = self.command_name();
                match name.as_str() {
                    "frac" | "dfrac" | "tfrac" | "cfrac" => {
                        let a = self.arg();
                        let b = self.arg();
                        Node::Frac(Box::new(a), Box::new(b))
                    }
                    "sqrt" => {
                        self.skip_ws();
                        let idx = if self.peek() == Some('[') {
                            self.pos += 1;
                            let n = self.row_until(&[']']);
                            if self.peek() == Some(']') {
                                self.pos += 1;
                            }
                            Some(Box::new(n))
                        } else {
                            None
                        };
                        Node::Sqrt(idx, Box::new(self.arg()))
                    }
                    "sum" | "prod" | "int" | "oint" | "lim" | "bigcup" | "bigcap" => {
                        let sym = match name.as_str() {
                            "sum" => "∑",
                            "prod" => "∏",
                            "int" => "∫",
                            "oint" => "∮",
                            "lim" => "lim",
                            "bigcup" => "⋃",
                            _ => "⋂",
                        };
                        Node::BigOp {
                            sym: sym.to_string(),
                            sup: None,
                            sub: None,
                        }
                    }
                    "text" | "mathrm" | "operatorname" | "textbf" | "textit" | "mathbf"
                    | "mathit" | "mathbb" | "mathcal" | "mathfrak" | "boldsymbol" => {
                        let inner = self.arg();
                        let plain = plain_text(&inner);
                        match name.as_str() {
                            "mathbf" | "textbf" | "boldsymbol" => Node::Text(plain, false, true),
                            "mathit" | "textit" => Node::Text(plain, true, false),
                            "mathbb" => Node::Text(blackboard(&plain), false, false),
                            _ => Node::Text(plain, false, false),
                        }
                    }
                    "left" | "right" | "big" | "Big" | "bigg" | "Bigg" | "bigl" | "bigr"
                    | "Bigl" | "Bigr" | "displaystyle" | "textstyle" | "limits" | "nolimits"
                    | "limitswitch" => {
                        // 定界符本体是下一个字符；样式命令无本体。
                        if matches!(
                            name.as_str(),
                            "displaystyle" | "textstyle" | "limits" | "nolimits"
                        ) {
                            Node::Row(vec![])
                        } else {
                            self.skip_ws();
                            match self.next() {
                                Some('.') | None => Node::Row(vec![]),
                                Some('\\') => {
                                    self.pos -= 1;
                                    self.atom()
                                }
                                Some(c) => Node::Text(c.to_string(), false, false),
                            }
                        }
                    }
                    "begin" => self.environment(),
                    "end" => {
                        let _ = self.arg();
                        Node::Row(vec![])
                    }
                    "," | ";" | ":" | " " | "quad" | "qquad" | "enspace" | "thinspace" => {
                        Node::Text(" ".into(), false, false)
                    }
                    "!" => Node::Row(vec![]),
                    "%" | "$" | "&" | "#" | "_" | "{" | "}" => {
                        Node::Text(name.clone(), false, false)
                    }
                    "\\" => Node::Text("\n".into(), false, false),
                    _ => match symbol(&name) {
                        Some(s) => {
                            let upright = s.chars().all(|c| c.is_ascii_alphabetic());
                            Node::Text(
                                s.to_string(),
                                !upright
                                    && s.chars().count() == 1
                                    && s.chars()
                                        .next()
                                        .is_some_and(|c| ('\u{3b1}'..='\u{3c9}').contains(&c)),
                                false,
                            )
                        }
                        None => Node::Text(format!("\\{name}"), false, false),
                    },
                }
            }
            Some(c) => {
                self.pos += 1;
                let italic = c.is_ascii_alphabetic();
                Node::Text(c.to_string(), italic, false)
            }
        }
    }
    fn environment(&mut self) -> Node {
        let env = plain_text(&self.arg());
        let (left, right) = match env.as_str() {
            "pmatrix" => ("(", ")"),
            "bmatrix" => ("[", "]"),
            "Bmatrix" => ("{", "}"),
            "vmatrix" => ("|", "|"),
            "Vmatrix" => ("‖", "‖"),
            "cases" => ("{", ""),
            _ => ("", ""),
        };
        if !matches!(
            env.as_str(),
            "matrix"
                | "pmatrix"
                | "bmatrix"
                | "Bmatrix"
                | "vmatrix"
                | "Vmatrix"
                | "cases"
                | "aligned"
                | "align"
                | "gathered"
                | "split"
                | "array"
        ) {
            // 未知环境：内容照常解析（不丢字符）。
            return self.row_until(&[]);
        }
        if env == "array" {
            let _ = self.arg(); // 列格式 {cc}
        }
        let mut rows: Vec<Vec<Node>> = vec![vec![]];
        loop {
            // 读一格，直到 & \\ 或 \end
            let cell = self.row_until(&['&']);
            rows.last_mut().unwrap().push(cell);
            match self.peek() {
                Some('&') => {
                    self.pos += 1;
                }
                _ => {
                    // 检查 \\ 或 \end
                    let save = self.pos;
                    self.skip_ws();
                    if self.peek() == Some('\\') {
                        let name = self.command_name();
                        if name == "\\" {
                            rows.push(vec![]);
                            continue;
                        }
                        if name == "end" {
                            let _ = self.arg();
                            break;
                        }
                    }
                    if self.peek().is_none() {
                        break;
                    }
                    self.pos = save;
                    break;
                }
            }
        }
        Node::Matrix { rows, left, right }
    }
    /// 解析一行直到 stop 字符（不消费）或 \end / \\（矩阵格内由调用方处理，
    /// 这里靠 row_until 只停在 &，\\ 与 \end 在 atom 前预检）。
    fn row_until(&mut self, stop: &[char]) -> Node {
        let mut out: Vec<Node> = Vec::new();
        loop {
            self.skip_ws();
            match self.peek() {
                None => break,
                Some(c) if stop.contains(&c) || c == '}' => break,
                Some('\\') => {
                    // 预检 \\ 与 \end：留给矩阵调用方；普通行里 \\ 换行。
                    let save = self.pos;
                    let name = self.command_name();
                    if name == "end" {
                        self.pos = save;
                        break;
                    }
                    if name == "\\" && stop.contains(&'&') {
                        self.pos = save;
                        break;
                    }
                    self.pos = save;
                    out.push(self.scripted());
                }
                Some(_) => out.push(self.scripted()),
            }
        }
        match out.len() {
            0 => Node::Row(vec![]),
            1 => out.pop().unwrap(),
            _ => Node::Row(out),
        }
    }
    fn scripted(&mut self) -> Node {
        let mut base = self.atom();
        loop {
            self.skip_ws();
            match self.peek() {
                Some('^') | Some('_') => {
                    let is_sup = self.next() == Some('^');
                    let script = Box::new(self.arg());
                    base = match base {
                        Node::BigOp { sym, sup, sub } => Node::BigOp {
                            sym,
                            sup: if is_sup { Some(script.clone()) } else { sup },
                            sub: if is_sup { sub } else { Some(script) },
                        },
                        Node::Script { base, sup, sub } => Node::Script {
                            base,
                            sup: if is_sup { Some(script.clone()) } else { sup },
                            sub: if is_sup { sub } else { Some(script) },
                        },
                        other => Node::Script {
                            base: Box::new(other),
                            sup: is_sup.then_some(script.clone()),
                            sub: (!is_sup).then_some(script),
                        },
                    };
                }
                Some('\'') => {
                    self.pos += 1;
                    base = Node::Row(vec![base, Node::Text("′".into(), false, false)]);
                }
                _ => break,
            }
        }
        base
    }
}

pub fn parse(src: &str) -> Node {
    let mut p = Parser {
        chars: src.chars().collect(),
        pos: 0,
        _src: src,
    };
    p.row_until(&[])
}

/// 纯文本投影（行内显示/测试）：上下标用 Unicode 角标（可映射时），
/// 分式 (a)/(b)，根号 √，矩阵分号分隔。
pub fn plain_text(node: &Node) -> String {
    match node {
        Node::Row(ns) => ns.iter().map(plain_text).collect(),
        Node::Text(s, _, _) => s.clone(),
        Node::Frac(a, b) => format!("({})/({})", plain_text(a), plain_text(b)),
        Node::Sqrt(idx, body) => match idx {
            Some(i) => format!("√[{}]({})", plain_text(i), plain_text(body)),
            None => format!("√({})", plain_text(body)),
        },
        Node::Script { base, sup, sub } => {
            let mut s = plain_text(base);
            if let Some(sup) = sup {
                s.push_str(&script_text(&plain_text(sup), true));
            }
            if let Some(sub) = sub {
                s.push_str(&script_text(&plain_text(sub), false));
            }
            s
        }
        Node::BigOp { sym, sup, sub } => {
            let mut s = sym.clone();
            if let Some(sub) = sub {
                s.push_str(&script_text(&plain_text(sub), false));
            }
            if let Some(sup) = sup {
                s.push_str(&script_text(&plain_text(sup), true));
            }
            s
        }
        Node::Matrix { rows, left, right } => {
            let inner = rows
                .iter()
                .map(|r| r.iter().map(plain_text).collect::<Vec<_>>().join(" "))
                .collect::<Vec<_>>()
                .join("; ");
            format!("{left}{inner}{right}")
        }
    }
}

fn script_text(s: &str, sup: bool) -> String {
    let map = |c: char| -> Option<char> {
        Some(match (sup, c) {
            (true, '0') => '⁰',
            (true, '1') => '¹',
            (true, '2') => '²',
            (true, '3') => '³',
            (true, '4') => '⁴',
            (true, '5') => '⁵',
            (true, '6') => '⁶',
            (true, '7') => '⁷',
            (true, '8') => '⁸',
            (true, '9') => '⁹',
            (true, '+') => '⁺',
            (true, '-') => '⁻',
            (true, '=') => '⁼',
            (true, '(') => '⁽',
            (true, ')') => '⁾',
            (true, 'n') => 'ⁿ',
            (true, 'i') => 'ⁱ',
            (true, 'x') => 'ˣ',
            (false, '0') => '₀',
            (false, '1') => '₁',
            (false, '2') => '₂',
            (false, '3') => '₃',
            (false, '4') => '₄',
            (false, '5') => '₅',
            (false, '6') => '₆',
            (false, '7') => '₇',
            (false, '8') => '₈',
            (false, '9') => '₉',
            (false, '+') => '₊',
            (false, '-') => '₋',
            (false, '=') => '₌',
            (false, '(') => '₍',
            (false, ')') => '₎',
            (false, 'a') => 'ₐ',
            (false, 'e') => 'ₑ',
            (false, 'i') => 'ᵢ',
            (false, 'n') => 'ₙ',
            (false, 'x') => 'ₓ',
            _ => return None,
        })
    };
    if s.chars().all(|c| map(c).is_some()) && !s.is_empty() {
        s.chars().filter_map(map).collect()
    } else if sup {
        format!("^({s})")
    } else {
        format!("_({s})")
    }
}

/// 行内公式的显示文本（渲染子集的 Unicode 形态）。
pub fn inline_label(src: &str) -> String {
    plain_text(&parse(src))
}

/// 块公式 GPUI 排版：分式叠排、根号、上下标、大算子上下限、矩阵。
pub fn element(src: &str, size: f32, color: u32) -> AnyElement {
    node_element(&parse(src), size, color)
}

fn node_element(node: &Node, size: f32, color: u32) -> AnyElement {
    match node {
        Node::Row(ns) => {
            let mut row = div().flex().flex_row().items_center().gap(px(size * 0.12));
            for n in ns {
                row = row.child(node_element(n, size, color));
            }
            row.into_any_element()
        }
        Node::Text(s, italic, bold) => {
            let mut d = div()
                .text_size(px(size))
                .line_height(px(size * 1.25))
                .text_color(crate::c(color))
                .child(s.clone());
            if *italic {
                d = d.italic();
            }
            if *bold {
                d = d.font_weight(gpui::FontWeight::BOLD);
            }
            d.into_any_element()
        }
        Node::Frac(a, b) => div()
            .flex()
            .flex_col()
            .items_center()
            .px(px(size * 0.15))
            .child(node_element(a, size * 0.92, color))
            .child(div().w_full().h(px(1.)).my(px(1.)).bg(crate::c(color)))
            .child(node_element(b, size * 0.92, color))
            .into_any_element(),
        Node::Sqrt(idx, body) => {
            let mut row = div().flex().flex_row().items_center();
            if let Some(i) = idx {
                row = row.child(div().relative().top(px(-size * 0.45)).child(node_element(
                    i,
                    size * 0.62,
                    color,
                )));
            }
            row.child(
                div()
                    .text_size(px(size * 1.15))
                    .line_height(px(size * 1.25))
                    .text_color(crate::c(color))
                    .child("√"),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(crate::c(color))
                    .px(px(size * 0.12))
                    .child(node_element(body, size, color)),
            )
            .into_any_element()
        }
        Node::Script { base, sup, sub } => {
            let mut row = div().flex().flex_row().items_center();
            row = row.child(node_element(base, size, color));
            let mut col = div().flex().flex_col().justify_center();
            if let Some(s) = sup {
                col = col.child(node_element(s, size * 0.68, color));
            }
            if let Some(s) = sub {
                col = col.child(node_element(s, size * 0.68, color));
            }
            row.child(col).into_any_element()
        }
        Node::BigOp { sym, sup, sub } => {
            let mut col = div().flex().flex_col().items_center();
            if let Some(s) = sup {
                col = col.child(node_element(s, size * 0.68, color));
            }
            col = col.child(
                div()
                    .text_size(px(size * 1.35))
                    .line_height(px(size * 1.3))
                    .text_color(crate::c(color))
                    .child(sym.clone()),
            );
            if let Some(s) = sub {
                col = col.child(node_element(s, size * 0.68, color));
            }
            col.into_any_element()
        }
        Node::Matrix { rows, left, right } => {
            let mut row = div().flex().flex_row().items_center().gap(px(size * 0.2));
            if !left.is_empty() {
                row = row.child(
                    div()
                        .text_size(px(size * 1.6))
                        .text_color(crate::c(color))
                        .child(left.to_string()),
                );
            }
            let mut grid = div().flex().flex_col().gap(px(size * 0.25));
            for r in rows {
                let mut line = div().flex().flex_row().items_center().gap(px(size * 0.7));
                for cell in r {
                    line = line.child(node_element(cell, size, color));
                }
                grid = grid.child(line);
            }
            row = row.child(grid);
            if !right.is_empty() {
                row = row.child(
                    div()
                        .text_size(px(size * 1.6))
                        .text_color(crate::c(color))
                        .child(right.to_string()),
                );
            }
            row.into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subset_plain_text() {
        assert_eq!(inline_label(r"E = mc^2"), "E=mc²");
        assert_eq!(inline_label(r"\alpha + \beta \leq \pi"), "α+β≤π");
        assert_eq!(inline_label(r"\frac{a+b}{2}"), "(a+b)/(2)");
        assert_eq!(inline_label(r"\sqrt{x^2+y^2}"), "√(x²+y²)");
        assert_eq!(inline_label(r"\sqrt[3]{x}"), "√[3](x)");
        assert_eq!(inline_label(r"\sum_{i=1}^{n} i"), "∑ᵢ₌₁ⁿi");
        assert_eq!(inline_label(r"x_{max}"), "x_(max)");
        assert_eq!(inline_label(r"\mathbb{R}^n"), "ℝⁿ");
        assert_eq!(inline_label(r"\text{速度} v"), "速度v");
        assert_eq!(
            inline_label(r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}"),
            "(a b; c d)"
        );
        // 未知命令不丢字符。
        assert_eq!(inline_label(r"\foo{bar}"), "\\foobar");
    }

    #[test]
    fn frac_and_bigop_structure() {
        match parse(r"\frac{1}{2}") {
            Node::Frac(a, b) => {
                assert_eq!(plain_text(&a), "1");
                assert_eq!(plain_text(&b), "2");
            }
            n => panic!("frac expected: {n:?}"),
        }
        match parse(r"\int_0^1 f(x) dx") {
            Node::Row(ns) => match &ns[0] {
                Node::BigOp { sym, sup, sub } => {
                    assert_eq!(sym, "∫");
                    assert!(sup.is_some() && sub.is_some());
                }
                n => panic!("bigop expected: {n:?}"),
            },
            n => panic!("row expected: {n:?}"),
        }
    }
}
