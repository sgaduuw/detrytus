//! Random functions in the shapes the lowering writes, for holding two
//! back ends to each other. They are never run.

use detrytus_tc::alloc::{Func, vreg};

/// xorshift64, so that a seed gives the same functions everywhere.
pub struct Random(pub u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 11) % n as u64) as usize
    }

    fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }

    /// A function of up to 46 variables and 14 blocks that jump to each
    /// other at random, to the return and to three panics, two the same.
    pub fn function<'a>(&mut self, name: &'a str) -> Func<'a> {
        let most = self.of(&[4, 45]);
        let vars = 2 + self.below(most);
        let blocks = 1 + self.below(14);
        let mut b = Body { lines: Vec::new(), made: vars };
        let params = self.below(7).min(vars);
        for i in 0..params {
            b.op(format!("mv    {}, a{i}", vreg(i)));
        }
        for i in params..vars {
            b.op(match self.below(2) {
                0 => format!("li    {}, {}", vreg(i), self.below(3)),
                _ => format!("lw    {}, {}({})", vreg(i), 3 * i, vreg(self.below(params.max(1)))),
            });
        }
        for k in 0..blocks {
            b.lines.push(format!("{name}${k}:"));
            for _ in 0..self.below(12) {
                self.line(vars, &mut b);
            }
            self.jump(name, vars, blocks, &mut b);
        }
        let results = self.below(3);
        for i in 0..results {
            b.op(format!("mv    a{i}, {}", vreg(self.below(vars))));
        }
        b.op(format!("j     {name}$ret"));
        for k in 0..3 {
            b.lines.push(format!("{name}$p{k}:"));
            b.op(format!("la    a0, msg{}", k / 2));
            b.op("callnr tryst_panic, 1".into());
        }
        let slots = self.of(&[0, 0, 1, 9000, 7_174_400]);
        Func { name, results, slots, stack_params: self.below(5) == 0, body: b.lines }
    }

    fn line(&mut self, vars: usize, b: &mut Body) {
        let [x, y, z] = [(); 3].map(|()| vreg(self.below(vars)));
        match self.below(20) {
            0..=3 => b.op(format!("mv    {x}, {y}")),
            4 => {
                let op = self.of(&["add", "sub", "mul", "min", "cmp", "div", "tmax"]);
                b.op(format!("{op:<5} {x}, {y}, {z}"));
            }
            5 => {
                let c = self.of(&[0, 1, 7, -5, 21523360, -21523360]);
                b.op(match self.below(4) {
                    0 => format!("cmpi  {x}, {y}, {c}"),
                    1 => format!("shi   {x}, {y}, {}", c % 9),
                    _ => format!("addi  {x}, {y}, {c}"),
                });
            }
            6 => {
                let (t, op) = (b.fresh(), self.of(&["add", "sub", "mul"]));
                let c =
                    self.of(&[0i64, 1, 3, 9, 27, 5, 21523360, 21523361, -21523361, 3812798742493]);
                b.op(format!("li    {t}, {c}"));
                b.op(format!("{op:<5} {x}, {y}, {t}"));
            }
            7 => b.op(format!("lw    {x}, {}({y})", 3 * self.below(9))),
            8 => b.op(format!("sw    {x}, {}({y})", 3 * self.below(9))),
            9..=11 => {
                let n = self.below(7);
                for a in (0..n).rev() {
                    b.op(format!("mv    a{a}, {}", vreg(self.below(vars))));
                }
                b.op(format!("call  g{}, {n}", self.below(4)));
                if self.below(3) > 0 {
                    let t = b.fresh();
                    b.op(format!("mv    {t}, a0"));
                    b.op(format!("mv    {x}, {t}"));
                }
            }
            12 => {
                let [p, q, c] = [(); 3].map(|()| b.fresh());
                for (to, from) in [(p, x), (q, y), (c, z)] {
                    b.op(format!("mv    {to}, {from}"));
                }
                b.op(format!("{:<5} {p}, {q}, {c}", self.of(&["tmove", "tfill", "bsum"])));
                if self.below(2) == 0 {
                    b.op(format!("mv    {x}, {p}"));
                }
            }
            13 => {
                b.op(format!("mv    a1, {y}"));
                b.op(format!("mv    a0, {z}"));
                b.op("sys   2".into());
                b.op(format!("mv    {x}, a0"));
            }
            14 => {
                let t = b.fresh();
                b.op(format!("mv    {t}, {y}"));
                b.op(format!("addi  {t}, {t}, 1"));
                b.op(format!("mv    {x}, {t}"));
            }
            15 => b.op(format!("cas.aq {x}, {y}, ({z})")),
            16 => b.op(format!("neg   {x}, {y}")),
            17 => b.op(format!("tins  {x}, {y}, {}, 3", self.below(9))),
            // An address and what is at it, either offset near or far.
            18 => {
                let (t, c) = (b.fresh(), self.of(&[3, -21523360, 21523360, 21523362]));
                b.op(format!("addi  {t}, {y}, {c}"));
                let at = self.of(&[0, -6, 21523359, 21523362, -21523362]);
                b.op(format!("{}    {x}, {at}({t})", self.of(&["lw", "sw", "lt", "st"])));
            }
            _ => {
                let t = b.fresh();
                b.op(format!("add   {t}, {y}, {z}"));
                b.op(format!("mv    {x}, {t}"));
            }
        }
    }

    fn jump(&mut self, name: &str, vars: usize, blocks: usize, b: &mut Body) {
        let to = match self.below(8) {
            0 => format!("{name}$ret"),
            1 => format!("{name}$p{}", self.below(3)),
            _ => format!("{name}${}", self.below(blocks)),
        };
        let (x, y) = (vreg(self.below(vars)), vreg(self.below(vars)));
        let op = self.of(&["beq", "bne", "blt", "bge", "ble", "bgt"]);
        match self.below(8) {
            0..=2 => b.op(format!("{op:<5} {x}, {y}, {to}")),
            3 => b.op(format!("{:<5} {x}, {to}", format!("{op}z"))),
            4 => b.op(format!("j     {to}")),
            5 => {
                let [s, t] = [(); 2].map(|()| self.below(blocks));
                b.op(format!("br3   {x}, {name}${s}, {name}${t}"));
            }
            _ => {}
        }
    }
}

/// The lines so far, and how many registers they name.
struct Body {
    lines: Vec<String>,
    made: usize,
}

impl Body {
    fn op(&mut self, line: String) {
        self.lines.push(format!("        {line}"));
    }

    fn fresh(&mut self) -> &'static str {
        self.made += 1;
        vreg(self.made - 1)
    }
}
