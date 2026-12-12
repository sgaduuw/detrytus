//! Fuzz for #123 Task 1 (from the review): random small modules, the
//! table `word_abi` makes, checked against
//! 1. an independent naive fixed point over the generator's own abstract
//!    program (round robin from the top, every function every round, no
//!    use of word.rs), which must be equal: the greatest solution;
//! 2. a concrete interpreter that runs the program and records every
//!    value that crosses a call: each must lie in the range its state
//!    claims (soundness).

use super::*;

const M32: i128 = 0xffff_ffff;
const WMAX: i128 = 3_812_798_742_493;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
}

#[derive(Clone, Debug)]
enum Opnd {
    Val(usize),
    Param(usize),
    Int(i64),
    Undef,
}

#[derive(Clone, Debug)]
enum Def {
    Load,
    Zext,
    Sext,
    Lw,
    Add1(Opnd),
    /// `sdiv` (true) or `srem` (false) of two operands (#120).
    Div(bool, Opnd, Opnd),
    Select(Opnd, Opnd),
    /// `zext` of the `trunc` to i32 of an operand: the only use of an
    /// operand that reads its low 32 bits alone (#133).
    Trunc(Opnd),
    Freeze(usize),
    /// callee index, through its alias, c literal (None = %c), args
    Call(usize, bool, Option<bool>, Opnd, Opnd),
    /// a call whose signature is not the definition's (returns i32)
    BadCall(usize),
    /// `store ptr @fG`: no value, but numbered for simplicity
    Store(usize),
}

#[derive(Clone, Debug)]
struct Fun {
    defs: Vec<Def>,
    rets: Vec<Opnd>,
}

struct Prog {
    funs: Vec<Fun>, // funs[0] is main
    aliased: Vec<bool>,
    extra_root: Option<usize>,
}

fn make(r: &mut Rng) -> Prog {
    let n = 1 + r.below(6) as usize; // non-main functions
    let total = n + 1;
    let mut funs = Vec::new();
    for fi in 0..total {
        let m = 1 + r.below(6) as usize;
        let mut defs: Vec<Def> = Vec::new();
        // A parameter that this function only truncates (#133): it is
        // an operand of a `Trunc` and of nothing else.
        let only_trunc = [r.chance(30), r.chance(30)];
        let opnd = |r: &mut Rng, k: usize, main: bool| -> Opnd {
            loop {
                match r.below(10) {
                    0..=3 if k > 0 => return Opnd::Val(r.below(k as u64) as usize),
                    4..=5 if !main => {
                        let q = r.below(2) as usize;
                        if !only_trunc[q] {
                            return Opnd::Param(q);
                        }
                    }
                    6..=8 => {
                        let ks: [i64; 10] = [
                            0,
                            5,
                            -9,
                            4294967295,
                            4294967296,
                            -4294967296,
                            3_812_798_742_493,
                            3_812_798_742_494,
                            -3_812_798_742_494,
                            i64::MIN,
                        ];
                        return Opnd::Int(ks[r.below(ks.len() as u64) as usize]);
                    }
                    9 => return Opnd::Undef,
                    _ => {}
                }
            }
        };
        for k in 0..m {
            let d = match r.below(16) {
                14 | 15 => {
                    let x = if fi > 0 && r.chance(60) {
                        Opnd::Param(r.below(2) as usize)
                    } else {
                        opnd(r, k, fi == 0)
                    };
                    Def::Trunc(x)
                }
                12 | 13 => Def::Div(r.chance(50), opnd(r, k, fi == 0), opnd(r, k, fi == 0)),
                0 => Def::Load,
                1 => Def::Zext,
                2 => Def::Sext,
                3 => Def::Lw,
                4 => Def::Add1(opnd(r, k, fi == 0)),
                5 => Def::Select(opnd(r, k, fi == 0), opnd(r, k, fi == 0)),
                6 if k > 0 => Def::Freeze(r.below(k as u64) as usize),
                7 if r.chance(25) => Def::BadCall(1 + r.below(n as u64) as usize),
                8 if r.chance(25) => Def::Store(1 + r.below(n as u64) as usize),
                _ => {
                    let g = 1 + r.below(n as u64) as usize;
                    let c = match r.below(3) {
                        0 => None,
                        1 => Some(true),
                        _ => Some(false),
                    };
                    Def::Call(g, r.chance(10), c, opnd(r, k, fi == 0), opnd(r, k, fi == 0))
                }
            };
            defs.push(d);
        }
        let nrets = if fi == 0 { 0 } else { 1 + r.below(2) as usize };
        let rets = (0..nrets).map(|_| opnd(r, m, false)).collect();
        funs.push(Fun { defs, rets });
    }
    let aliased = (0..total).map(|i| i > 0 && r.chance(8)).collect();
    let extra_root = if r.chance(15) { Some(1 + r.below(n as u64) as usize) } else { None };
    Prog { funs, aliased, extra_root }
}

fn name(i: usize) -> String {
    if i == 0 { "main".into() } else { format!("f{i}") }
}

fn text(p: &Prog) -> String {
    let o = |x: &Opnd| match x {
        Opnd::Val(k) => format!("%v{k}"),
        Opnd::Param(k) => format!("%p{k}"),
        Opnd::Int(k) => format!("{k}"),
        Opnd::Undef => "undef".into(),
    };
    let mut s = String::from("declare i64 @detrytus.lw(ptr)\n");
    for (i, a) in p.aliased.iter().enumerate() {
        if *a {
            s += &format!("@a{i} = internal alias i64 (i1, i64, i64, ptr), ptr @f{i}\n");
        }
    }
    for (i, f) in p.funs.iter().enumerate() {
        if i == 0 {
            s += "define void @main(i1 %c, ptr %q) {\nstart:\n";
        } else {
            s +=
                &format!("define internal i64 @f{i}(i1 %c, i64 %p0, i64 %p1, ptr %q) {{\nstart:\n");
        }
        for (k, d) in f.defs.iter().enumerate() {
            let line = match d {
                Def::Load => format!("%v{k} = load i64, ptr %q, align 8"),
                Def::Zext => {
                    format!("%t{k} = load i32, ptr %q, align 4\n  %v{k} = zext i32 %t{k} to i64")
                }
                Def::Sext => {
                    format!("%t{k} = load i32, ptr %q, align 4\n  %v{k} = sext i32 %t{k} to i64")
                }
                Def::Lw => format!("%v{k} = call i64 @detrytus.lw(ptr %q)"),
                Def::Add1(a) => format!("%v{k} = add i64 {}, 1", o(a)),
                Def::Div(q, a, b) => {
                    let op = if *q { "sdiv" } else { "srem" };
                    format!("%v{k} = {op} i64 {}, {}", o(a), o(b))
                }
                Def::Select(a, b) => format!("%v{k} = select i1 %c, i64 {}, i64 {}", o(a), o(b)),
                Def::Trunc(a) => {
                    format!("%t{k} = trunc i64 {} to i32\n  %v{k} = zext i32 %t{k} to i64", o(a))
                }
                Def::Freeze(j) => format!("%v{k} = freeze i64 %v{j}"),
                Def::Call(g, via, c, a, b) => {
                    let callee =
                        if *via && p.aliased[*g] { format!("a{g}") } else { format!("f{g}") };
                    let c = match c {
                        None => "%c".to_string(),
                        Some(t) => t.to_string(),
                    };
                    format!(
                        "%v{k} = call i64 @{callee}(i1 {c}, i64 {}, i64 {}, ptr %q)",
                        o(a),
                        o(b)
                    )
                }
                Def::BadCall(g) => {
                    format!(
                        "%x{k} = call i32 @f{g}(i1 %c, i64 1, i64 2, ptr %q)\n  %v{k} = zext i32 %x{k} to i64"
                    )
                }
                Def::Store(g) => {
                    format!("store ptr @f{g}, ptr %q, align 4\n  %v{k} = load i64, ptr %q, align 8")
                }
            };
            s += &format!("  {line}\n");
        }
        if i == 0 {
            s += "  ret void\n}\n";
        } else if f.rets.len() == 1 {
            s += &format!("  ret i64 {}\n}}\n", o(&f.rets[0]));
        } else {
            s += &format!(
                "  br i1 %c, label %ra, label %rb\nra:\n  ret i64 {}\nrb:\n  ret i64 {}\n}}\n",
                o(&f.rets[0]),
                o(&f.rets[1])
            );
        }
    }
    s
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum L {
    Limbs,
    Word,
    Uns,
    /// Only the low 32 bits are read (#133): outside the order, and
    /// claims nothing of the caller's value.
    Low32,
}

fn of_int(k: i128) -> L {
    if (0..=M32).contains(&k) {
        L::Uns
    } else if (-WMAX..=WMAX).contains(&k) {
        L::Word
    } else {
        L::Limbs
    }
}

struct Oracle {
    reach: Vec<bool>,
    local: Vec<bool>,
    params: Vec<[L; 2]>,
    rets: Vec<L>,
}

fn oracle(p: &Prog) -> Oracle {
    let total = p.funs.len();
    // Reachability from the roots through calls (and through aliases)
    // and stored addresses.
    let mut reach = vec![false; total];
    let mut todo = vec![0usize];
    if let Some(r) = p.extra_root {
        todo.push(r);
    }
    while let Some(f) = todo.pop() {
        if reach[f] {
            continue;
        }
        reach[f] = true;
        for d in &p.funs[f].defs {
            match d {
                Def::Call(g, ..) | Def::BadCall(g) | Def::Store(g) => todo.push(*g),
                _ => {}
            }
        }
    }
    let mut kept = vec![false; total];
    kept[0] = true;
    if let Some(r) = p.extra_root {
        kept[r] = true;
    }
    for (i, a) in p.aliased.iter().enumerate() {
        if *a {
            kept[i] = true;
        }
    }
    for f in 0..total {
        if !reach[f] {
            continue;
        }
        for d in &p.funs[f].defs {
            match d {
                Def::BadCall(g) | Def::Store(g) => kept[*g] = true,
                _ => {}
            }
        }
    }
    let local: Vec<bool> = (0..total).map(|f| reach[f] && !kept[f]).collect();
    let top = |f: usize| if local[f] { L::Uns } else { L::Limbs };
    let mut params: Vec<[L; 2]> = (0..total).map(|f| [top(f), top(f)]).collect();
    let mut rets: Vec<L> = (0..total).map(top).collect();
    loop {
        let mut np: Vec<[L; 2]> = (0..total).map(|f| [top(f), top(f)]).collect();
        let mut nr: Vec<L> = (0..total).map(top).collect();
        for f in 0..total {
            if !reach[f] {
                continue;
            }
            let fun = &p.funs[f];
            let mut lv: Vec<L> = Vec::new();
            let param = |k: usize| if local[f] { params[f][k] } else { L::Limbs };
            let join = |lv: &Vec<L>, x: &Opnd| match x {
                Opnd::Val(k) => lv[*k],
                Opnd::Param(k) => param(*k),
                Opnd::Int(k) => of_int(*k as i128),
                Opnd::Undef => L::Limbs,
            };
            let arg = |lv: &Vec<L>, x: &Opnd| match x {
                Opnd::Undef => L::Uns,
                x => join(lv, x),
            };
            for d in &fun.defs {
                let l = match d {
                    Def::Load | Def::Add1(_) | Def::Store(_) => L::Limbs,
                    Def::Zext | Def::Trunc(_) | Def::BadCall(_) => L::Uns,
                    Def::Sext | Def::Lw => L::Word,
                    Def::Select(a, b) => join(&lv, a).min(join(&lv, b)),
                    // A word when both operands are, never unsigned.
                    Def::Div(_, a, b) => join(&lv, a).min(join(&lv, b)).min(L::Word),
                    Def::Freeze(j) => lv[*j],
                    Def::Call(g, _, _, a, b) => {
                        if local[*g] {
                            np[*g][0] = np[*g][0].min(arg(&lv, a));
                            np[*g][1] = np[*g][1].min(arg(&lv, b));
                            rets[*g]
                        } else {
                            L::Limbs
                        }
                    }
                };
                lv.push(l);
            }
            for x in &fun.rets {
                nr[f] = nr[f].min(arg(&lv, x));
            }
        }
        // Monotone from the top: the new judgement is never above the old.
        let np: Vec<[L; 2]> =
            np.iter().zip(&params).map(|(n, o)| [n[0].min(o[0]), n[1].min(o[1])]).collect();
        let nr: Vec<L> = nr.iter().zip(&rets).map(|(n, o)| (*n).min(*o)).collect();
        if np == params && nr == rets {
            break;
        }
        params = np;
        rets = nr;
    }
    // A parameter that is used, and only as the operand of a `Trunc`,
    // travels as its low limb unless every caller gives it unsigned.
    for (f, slots) in params.iter_mut().enumerate().skip(1) {
        if !local[f] {
            continue;
        }
        let fun = &p.funs[f];
        for (k, slot) in slots.iter_mut().enumerate() {
            let (mut trunc, mut other) = (false, false);
            let mut see = |x: &Opnd, is_trunc: bool| {
                if matches!(x, Opnd::Param(q) if *q == k) {
                    if is_trunc { trunc = true } else { other = true }
                }
            };
            for d in &fun.defs {
                match d {
                    Def::Trunc(a) => see(a, true),
                    Def::Add1(a) => see(a, false),
                    Def::Select(a, b) | Def::Div(_, a, b) | Def::Call(_, _, _, a, b) => {
                        see(a, false);
                        see(b, false);
                    }
                    _ => {}
                }
            }
            fun.rets.iter().for_each(|x| see(x, false));
            if trunc && !other && *slot != L::Uns {
                *slot = L::Low32;
            }
        }
    }
    Oracle { reach, local, params, rets }
}

fn conv(s: State) -> L {
    match s {
        State::Limbs => L::Limbs,
        State::Word => L::Word,
        State::Unsigned => L::Uns,
        State::Low32 => L::Low32,
    }
}

/// Values seen crossing calls: (function, slot 0/1 param or 2 return).
struct Run<'a> {
    p: &'a Prog,
    r: Rng,
    seen: Vec<(usize, usize, i64)>,
    steps: u32,
}

impl Run<'_> {
    fn wide(&mut self) -> i64 {
        match self.r.below(6) {
            0 => self.r.below(10) as i64,
            1 => -(self.r.below(10) as i64),
            2 => (1i64 << 32) + self.r.below(3) as i64 - 1,
            3 => 3_812_798_742_493 + self.r.below(3) as i64 - 1,
            4 => -3_812_798_742_493 - self.r.below(3) as i64 + 1,
            _ => self.r.next() as i64,
        }
    }

    fn call(&mut self, f: usize, c: bool, p: [i64; 2], depth: u32) -> Option<i64> {
        self.steps += 1;
        if depth > 5 || self.steps > 5000 {
            return None;
        }
        if f != 0 {
            self.seen.push((f, 0, p[0]));
            self.seen.push((f, 1, p[1]));
        }
        let fun = self.p.funs[f].clone();
        let mut v: Vec<i64> = Vec::new();
        let get = |v: &Vec<i64>, x: &Opnd| match x {
            Opnd::Val(k) => v[*k],
            Opnd::Param(k) => p[*k],
            Opnd::Int(k) => *k,
            // undef: any value; 0 is a choice every state allows.
            Opnd::Undef => 0,
        };
        for d in &fun.defs {
            let x = match d {
                Def::Load | Def::Store(_) => self.wide(),
                Def::Zext => self.r.next() as u32 as i64,
                Def::Sext => self.r.next() as u32 as i32 as i64,
                Def::Lw => (self.r.next() % (2 * WMAX as u64 + 1)) as i64 - WMAX as i64,
                Def::Add1(a) => get(&v, a).wrapping_add(1),
                // A zero divisor traps (isa.md 7.1; UB in LLVM), so the
                // run would end here: the old 0 or dividend stand in.
                Def::Div(q, a, b) => {
                    let (x, y) = (get(&v, a), get(&v, b));
                    match (q, y) {
                        (true, 0) => 0,
                        (false, 0) => x,
                        (true, _) => x.wrapping_div(y),
                        (false, _) => x.wrapping_rem(y),
                    }
                }
                Def::Trunc(a) => get(&v, a) as u32 as i64,
                Def::Select(a, b) => {
                    if c {
                        get(&v, a)
                    } else {
                        get(&v, b)
                    }
                }
                Def::Freeze(j) => v[*j],
                Def::Call(g, _, cc, a, b) => {
                    let cc = cc.unwrap_or(c);
                    let args = [get(&v, a), get(&v, b)];
                    self.call(*g, cc, args, depth + 1)?
                }
                Def::BadCall(g) => {
                    let r = self.call(*g, c, [1, 2], depth + 1)?;
                    r as u32 as i64
                }
            };
            v.push(x);
        }
        if f == 0 {
            return Some(0);
        }
        let r =
            if fun.rets.len() == 1 || c { get(&v, &fun.rets[0]) } else { get(&v, &fun.rets[1]) };
        self.seen.push((f, 2, r));
        Some(r)
    }
}

fn fits(l: L, v: i64) -> bool {
    let v = v as i128;
    match l {
        L::Limbs => true,
        L::Word => (-WMAX..=WMAX).contains(&v),
        L::Uns => (0..=M32).contains(&v),
        L::Low32 => true,
    }
}

#[test]
fn word_abi_agrees_with_a_naive_fixed_point_and_with_execution() {
    let iters: u64 = std::env::var("FUZZ_ITERS").ok().and_then(|s| s.parse().ok()).unwrap_or(800);
    let (mut nontrivial, mut low32) = (0, 0);
    for seed in 1..=iters {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let p = make(&mut r);
        let src = text(&p);
        let mut m = Module::default();
        crate::ll::ir::parse(&src, "fuzz.ll", 0, &mut m).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
        let low = Lower::new(&m);
        let mut roots = vec!["main".to_string()];
        if let Some(x) = p.extra_root {
            roots.push(name(x));
        }
        let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
        let (funcs, globals, _) = low.reachable(&roots);
        let abi = low.word_abi(&roots, &funcs, &globals);
        super::abi::assert_fixed_point(&low, &funcs, &abi);
        let o = oracle(&p);
        for f in 1..p.funs.len() {
            let n = name(f);
            assert_eq!(funcs.contains(&n), o.reach[f], "seed {seed} reach {n}\n{src}");
            assert_eq!(abi.is_local(&n), o.local[f], "seed {seed} local {n}\n{src}");
            let got = [conv(abi.param(&n, 1)), conv(abi.param(&n, 2)), conv(abi.ret(&n))];
            let want = [o.params[f][0], o.params[f][1], o.rets[f]];
            assert_eq!(got, want, "seed {seed} {n} params/ret\n{src}");
            assert_eq!(abi.param(&n, 0), State::Limbs);
            assert_eq!(abi.param(&n, 3), State::Limbs);
            if got.iter().any(|l| *l != L::Limbs) {
                nontrivial += 1;
            }
            low32 += got[..2].iter().filter(|l| **l == L::Low32).count();
        }
        // Soundness: run main (and the extra root, as the assembly would,
        // with any values) and check what crossed.
        for run in 0..8u64 {
            let mut x = Run {
                p: &p,
                r: Rng((seed << 8 | run).wrapping_mul(0x2545_F491_4F6C_DD1D) | 1),
                seen: Vec::new(),
                steps: 0,
            };
            let c = x.r.chance(50);
            let _ = x.call(0, c, [0, 0], 0);
            if let Some(er) = p.extra_root {
                let a = [x.wide(), x.wide()];
                x.steps = 0;
                let _ = x.call(er, !c, a, 0);
            }
            for (f, slot, v) in x.seen {
                let n = name(f);
                let l = if slot == 2 { conv(abi.ret(&n)) } else { conv(abi.param(&n, slot + 1)) };
                assert!(
                    fits(l, v),
                    "seed {seed} run {run}: {n} slot {slot} = {v} claimed {l:?}\n{src}"
                );
            }
        }
    }
    eprintln!(
        "fuzz: {iters} modules, {nontrivial} functions with a non-limbs slot, \
         {low32} Low32 parameters"
    );
    assert!(iters < 200 || low32 > 0, "the fuzz never made a Low32 parameter");
}
