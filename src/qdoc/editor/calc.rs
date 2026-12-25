// Ported from Quiet (s1dashu/quiet-md @36fbe1d, MIT © 2026 s1dashu):
// crates/core/src/editor/calc.rs. Adapted for ObNote (namespace crate::qdoc,
// edition 2021, stubbed neighbours; see THIRD_PARTY.md and
// src/qdoc/mod.rs). Upstream sync is manual.
//! 输入算式得出结果 (#570): the sum before a typed `=`, and what it comes to. Four operations, `^` (a root is
//! `^0.5`, or `√`), brackets, and the signs a Chinese input method types (`×÷（）`).

/// The answer to the sum at the end of `before` (the text up to the `=`), or None where there is none to give: no
/// operator, a letter or a date that only looks like one (`x-3`, `2026-12-13`), a division by zero.
pub fn answer(before: &str) -> Option<String> {
    let run = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| {
            matches!(c, '0'..='9' | '.' | ',' | ' ' | '\u{a0}') || sign(*c).is_some()
        })
        .last()?
        .0;
    let mut start = run;
    loop {
        let s = &before[start..];
        let lead = s.len() - s.trim_start().len();
        let (s, prev) = (
            s.trim_start(),
            before[..start + lead].trim_end().chars().last(),
        );
        let first = s.chars().next()?;
        // what stands before belongs to the sum: `x*3`, `f(2+3)`, `x - 3*2`
        let glued = lead == 0
            && before[..start]
                .chars()
                .last()
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$' | '\\'));
        let goes_on = prev.is_some_and(|c| sign(c).is_some_and(|c| c != '('));
        let bare = match sign(first) {
            Some('+' | '*' | '/' | '^' | ')') => true,
            Some('-') => prev.is_some_and(|c| !"：:，,。；;=＝(（".contains(c)),
            _ => false,
        };
        if glued || goes_on || bare {
            return None;
        }
        if !date(s.trim_end()) {
            if let Some(n) = value(s) {
                return written(n);
            }
        }
        // a bracket opened before the sum, or words and numbers before it: from the next one on
        start = before.len() - s.len()
            + if sign(first) == Some('(') {
                first.len_utf8()
            } else {
                s.find([' ', '\u{a0}'])?
            };
    }
}

/// A sign of the language, in ASCII.
fn sign(c: char) -> Option<char> {
    Some(match c {
        '+' | '＋' => '+',
        '-' | '−' | '－' => '-',
        '*' | '×' | '＊' | '·' => '*',
        '/' | '÷' | '／' => '/',
        '^' | '＾' => '^',
        '(' | '（' => '(',
        ')' | '）' => ')',
        '√' => '√',
        _ => return None,
    })
}

/// `2026-12-13`, `12/13/2026`.
fn date(s: &str) -> bool {
    ['-', '/'].iter().any(|sep| {
        let p: Vec<&str> = s.split(*sep).collect();
        p.len() == 3
            && p.iter()
                .all(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()))
            && matches!(
                [p[0].len(), p[1].len(), p[2].len()],
                [4, 1..=2, 1..=2] | [1..=2, 1..=2, 4]
            )
    })
}

/// As it is written: no more digits than the arithmetic is good for (0.1+0.2 is 0.3).
fn written(n: f64) -> Option<String> {
    if !n.is_finite() {
        return None;
    }
    if n == n.trunc() && n.abs() < 1e15 {
        return Some(format!("{}", n as i64));
    }
    let n: f64 = format!("{n:.11e}").parse().ok()?;
    Some(if n.abs() >= 1e15 || n.abs() < 1e-6 {
        format!("{n:e}")
    } else {
        format!("{n}")
    })
}

/// `s` worked out, when all of it is a sum with at least one operator in it.
fn value(s: &str) -> Option<f64> {
    let mut p = P {
        s: s.chars().filter(|c| !matches!(c, '\u{a0}')).collect(),
        i: 0,
        ops: 0,
        deep: 0,
    };
    let n = p.sum()?;
    p.gap();
    (p.i == p.s.len() && p.ops > 0).then_some(n)
}

struct P {
    s: Vec<char>,
    i: usize,
    ops: usize,
    deep: usize,
}

impl P {
    fn gap(&mut self) {
        while self.s.get(self.i) == Some(&' ') {
            self.i += 1;
        }
    }

    fn take(&mut self, any: &str) -> Option<char> {
        self.gap();
        let c = sign(*self.s.get(self.i)?).filter(|c| any.contains(*c))?;
        self.i += 1;
        Some(c)
    }

    fn sum(&mut self) -> Option<f64> {
        let mut n = self.product()?;
        while let Some(c) = self.take("+-") {
            self.ops += 1;
            let m = self.product()?;
            if c == '+' {
                n += m
            } else {
                n -= m
            }
        }
        Some(n)
    }

    fn product(&mut self) -> Option<f64> {
        let mut n = self.signed()?;
        while let Some(c) = self.take("*/") {
            self.ops += 1;
            let m = self.signed()?;
            if c == '*' {
                n *= m
            } else {
                n /= m
            }
        }
        Some(n)
    }

    /// A minus is looser than a power: -2^2 is -4.
    fn signed(&mut self) -> Option<f64> {
        let mut neg = false;
        while self.take("-").is_some() {
            neg = !neg;
        }
        let n = self.power()?;
        Some(if neg { -n } else { n })
    }

    /// Powers go from the right: 2^3^2 is 2^9.
    fn power(&mut self) -> Option<f64> {
        self.deep += 1;
        if self.deep > 64 {
            return None;
        }
        let n = self.atom()?;
        let n = if self.take("^").is_some() {
            self.ops += 1;
            n.powf(self.signed()?)
        } else {
            n
        };
        self.deep -= 1;
        Some(n)
    }

    fn atom(&mut self) -> Option<f64> {
        if self.take("√").is_some() {
            self.ops += 1;
            self.deep += 1;
            if self.deep > 64 {
                return None;
            }
            let n = self.atom()?.sqrt();
            self.deep -= 1;
            return Some(n);
        }
        if self.take("(").is_some() {
            let n = self.sum()?;
            return self.take(")").map(|_| n);
        }
        self.gap();
        let from = self.i;
        while self
            .s
            .get(self.i)
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
        {
            self.i += 1;
        }
        let t: String = self.s[from..self.i].iter().collect();
        let (whole, part) = t.split_once('.').unwrap_or((&t, ""));
        // 1,200: thousands
        let grouped = !whole.contains(',')
            || whole.split(',').enumerate().all(|(i, g)| {
                if i == 0 {
                    (1..=3).contains(&g.len())
                } else {
                    g.len() == 3
                }
            });
        if !grouped || part.contains([',', '.']) {
            return None;
        }
        t.replace(',', "").parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::answer;

    #[test]
    fn sums_before_an_equals_sign() {
        for (s, want) in [
            ("3.14*2.5+(144)^0.5", "19.85"),
            ("1+2", "3"),
            ("0.1+0.2", "0.3"),
            ("10 / 4", "2.5"),
            ("1/3", "0.333333333333"),
            ("2^10", "1024"),
            ("2^3^2", "512"),
            ("-2^2", "-4"),
            ("2*-3", "-6"),
            ("√144+1", "13"),
            ("（3＋4）×2÷7", "2"),
            ("1,200*3", "3600"),
            ("((1+2)*3", "9"),
            ("123456789*1000", "123456789000"),
            ("10^20", "1e20"),
            ("5-5", "0"),
            // after words
            ("一共 3*12", "36"),
            ("一共3*12", "36"),
            ("total: 3*12", "36"),
            ("房间 2 3*12", "36"),
            ("温差：-3-5", "-8"),
            ("1+1=2+3", "5"),
            ("10-2-3", "5"),
            ("（3+4", "7"),
        ] {
            assert_eq!(answer(s).as_deref(), Some(want), "{s}")
        }
        for s in [
            "",
            " ",
            "3",
            "a",
            "x",
            "(3)",
            "x+3",
            "x*3+1",
            "x - 3*2",
            "x -3*2",
            "f(2+3)",
            "x2*3",
            "a_1+2",
            "2026-12-13",
            "12/13/2026",
            "日期 2026-12-13",
            "1/0",
            "(-4)^0.5",
            "√(1-2)",
            "1.2.3+1",
            "3+",
            "3++4",
            "3 4",
            "12,34+1",
            "2*(3+4",
            "3+4)",
            "* 3*2",
            "价格$3*2",
            "-",
            "√",
            "2^",
        ] {
            assert_eq!(answer(s), None, "{s}")
        }
        assert_eq!(answer(&"(".repeat(5000)), None);
        assert_eq!(answer(&format!("{}1", "√".repeat(5000))), None);
        assert_eq!(
            answer(&format!("{}1+1{}", "(".repeat(500), ")".repeat(500))),
            None,
            "no stack to run out of"
        );
    }

    /// The ends of what is taken: zeros and signs, bare points, long and tiny numbers, other scripts' spaces and digits.
    #[test]
    fn sums_at_the_edges() {
        for (s, want) in [
            ("0*-1", "0"),
            ("0/5", "0"),
            (".5+1", "1.5"),
            ("1.+1", "2"),
            ("1+2  ", "3"),
            ("1\u{a0}+\u{a0}2", "3"),
            ("--2+1", "3"),
            ("2^-1", "0.5"),
            ("√√16", "2"),
            ("√9*2", "6"),
            ("2*√9", "6"),
            ("1,234,567+1", "1234568"),
            ("999999999999999+0", "999999999999999"),
            ("999999999999999+1", "1e15"),
            ("1/10000000", "1e-7"),
            ("7-7.5", "-0.5"),
            ("（2）*（3）", "6"),
        ] {
            assert_eq!(answer(s).as_deref(), Some(want), "{s}")
        }
        for s in [
            "=",
            "1+2=",
            "0/0",
            "9^9^9",
            "１+２",
            "()",
            "()+1",
            "1+()",
            "1,2345+1",
            ",5+1",
            ".+1",
            "\n",
            "电话 010-1234-5678x",
        ] {
            assert_eq!(answer(s), None, "{s}")
        }
    }
}
