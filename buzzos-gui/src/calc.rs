//! Motor de la Calculadora, sin interfaz: entrada tecla a tecla, prioridades, memoria, historial, enteros de programador y conversiones

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode { Standard, Scientific, Programmer, Converter }

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct V { pub f: f64, pub i: i64 }

#[derive(Clone, Debug, PartialEq)]
enum Tok { Num(V, String), Op(char), Open, Close }

type R<T> = Result<T, &'static str>;
pub const ZERO: &str = "No se puede dividir entre cero";
const BAD: &str = "Entrada no válida";
const BIG: &str = "Desbordamiento";

pub struct Calc {
    pub mode: Mode, toks: Vec<Tok>,
    /// lo que se está escribiendo; vacío si en pantalla hay un resultado
    cur: String, val: V, label: Option<String>,
    /// hay un operando listo (escrito, calculado o entre paréntesis)
    ready: bool, shown: String, last: Option<(char, V, String)>, pub err: Option<&'static str>,
    pub mem: Option<V>, pub hist: Vec<(String, V)>, pub deg: bool, pub base: u32, pub bits: u32, done: bool,
}

fn level(o: char) -> u8 { match o { '|' => 1, '⊕' => 2, '&' => 3, '«' | '»' => 4, '+' | '−' => 5, '×' | '÷' | '%' => 6, '^' | '√' => 7, _ => 0 } }
fn sign(o: char) -> &'static str { match o { '%' => "mod", '|' => "OR", '&' => "AND", '⊕' => "XOR", '«' => "<<", '»' => ">>", '+' => "+", '−' => "−", '×' => "×", '÷' => "÷", '^' => "^", _ => "yroot" } }

/// Quita el ruido binario de una suma que se anula (0,1 + 0,2 − 0,3 = 0)
fn add(a: f64, b: f64) -> f64 { let r = a + b; if r.abs() < a.abs().max(b.abs()) * 1e-15 { 0.0 } else { r } }
/// Recorta al tamaño de palabra, con signo
fn wrap(v: i64, bits: u32) -> i64 { if bits >= 64 { v } else { (v << (64 - bits)) >> (64 - bits) } }

/// Agrupa las cifras: «1234567» → «1.234.567»
fn group(s: &str, n: usize, sep: char) -> String {
    let c: Vec<char> = s.chars().collect(); let mut o = String::new();
    for (i, x) in c.iter().enumerate() { if i > 0 && (c.len() - i) % n == 0 { o.push(sep); } o.push(*x); }
    o
}

/// Con coma decimal y puntos de millar; 15 cifras como mucho
pub fn show(v: f64) -> String {
    if v == 0.0 { return "0".into(); }
    if !v.is_finite() { return BIG.into(); }
    let e = format!("{v:.14e}"); let (m, x) = e.split_once('e').unwrap(); let x: i32 = x.parse().unwrap_or(0);
    let trim = |s: &str| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s.to_string() };
    if !(-9..16).contains(&x) { return format!("{}e{}{}", trim(m).replace('.', ","), if x < 0 { "-" } else { "+" }, x.abs()); }
    nice(&trim(&format!("{:.*}", (14 - x).max(0) as usize, v)))
}
/// «-1234.5» → «-1.234,5», respetando lo que se está escribiendo («0.», «1.50»)
fn nice(s: &str) -> String {
    let (neg, s) = match s.strip_prefix('-') { Some(r) => ("-", r), None => ("", s) };
    match s.split_once('.') { Some((a, b)) => format!("{neg}{},{b}", group(a, 3, '.')), None => format!("{neg}{}", group(s, 3, '.')) }
}

pub fn show_int(v: i64, base: u32, bits: u32) -> String {
    let mask = if bits >= 64 { u64::MAX } else { (1u64 << bits) - 1 }; let u = v as u64 & mask;
    match base { 16 => group(&format!("{u:X}"), 4, ' '), 8 => group(&format!("{u:o}"), 3, ' '), 2 => { let s = format!("{u:b}"); group(&format!("{}{s}", "0".repeat((4 - s.len() % 4) % 4)), 4, ' ') }
        _ => { let s = v.unsigned_abs().to_string(); format!("{}{}", if v < 0 { "-" } else { "" }, group(&s, 3, '.')) } }
}

/// Factorial, también de números con decimales (función gamma)
fn fact(x: f64) -> R<f64> {
    if x < 0.0 && x.fract() == 0.0 { return Err(BAD); }
    if x > 170.7 { return Err(BIG); }
    if x.fract() == 0.0 { return Ok((1..=x as u64).map(|k| k as f64).product()); }
    if x > 0.0 && (x * 2.0).fract() == 0.0 { return Ok((0..=x as u64).map(|k| k as f64 + 0.5).product::<f64>() * std::f64::consts::PI.sqrt()); }
    const G: [f64; 9] = [0.999_999_999_999_809_9, 676.520_368_121_885_1, -1_259.139_216_722_402_8, 771.323_428_777_653_1, -176.615_029_162_140_6, 12.507_343_278_686_905, -0.138_571_095_265_720_12, 9.984_369_578_019_572e-6, 1.505_632_735_149_311_6e-7];
    fn gamma(z: f64) -> f64 {
        use std::f64::consts::PI;
        if z < 0.5 { return PI / ((PI * z).sin() * gamma(1.0 - z)); }
        let z = z - 1.0; let t = z + 7.5; let s = G[1..].iter().enumerate().fold(G[0], |s, (i, g)| s + g / (z + i as f64 + 1.0));
        (2.0 * PI).sqrt() * t.powf(z + 0.5) * (-t).exp() * s
    }
    Ok(gamma(x + 1.0))
}

impl Default for Calc { fn default() -> Self { Self::new() } }
impl Calc {
    pub fn new() -> Self {
        Calc { mode: Mode::Standard, toks: vec![], cur: String::new(), val: V::default(), label: None, ready: true, shown: String::new(), last: None, err: None, mem: None, hist: vec![], deg: true, base: 10, bits: 64, done: false }
    }
    pub fn set_mode(&mut self, m: Mode) {
        let v = self.value(); let was = self.mode; self.mode = m; self.clear();
        if was == Mode::Programmer { self.base = 10; }
        self.val = if m == Mode::Programmer { V { f: 0.0, i: if v.f.abs() < 9.2e18 { v.f.trunc() as i64 } else { 0 } } } else if was == Mode::Programmer { V { f: v.i as f64, i: 0 } } else { v };
        self.mem = None;
    }
    fn int(&self) -> bool { self.mode == Mode::Programmer }
    pub fn value(&self) -> V {
        if self.cur.is_empty() { return self.val; }
        if self.int() { V { f: 0.0, i: self.parse_int(&self.cur).unwrap_or(0) } } else { V { f: self.cur.trim_end_matches('e').trim_end_matches("e-").parse().unwrap_or(0.0), i: 0 } }
    }
    fn parse_int(&self, s: &str) -> Option<i64> {
        if self.base == 10 { return s.parse::<i64>().ok().filter(|v| wrap(*v, self.bits) == *v); }
        u64::from_str_radix(s, self.base).ok().filter(|v| self.bits >= 64 || *v < 1 << self.bits).map(|v| wrap(v as i64, self.bits))
    }
    fn fmt(&self, v: V) -> String { if self.int() { show_int(v.i, self.base, self.bits) } else { show(v.f) } }
    pub fn text(&self, v: V) -> String { self.fmt(v) }
    /// Lo que se ve grande
    pub fn display(&self) -> String {
        if let Some(e) = self.err { return e.into(); }
        if self.cur.is_empty() || self.int() { return self.fmt(self.value()); }
        match self.cur.split_once('e') { Some((m, e)) => format!("{}e{}", nice(m), if e.starts_with('-') { e.to_string() } else { format!("+{e}") }), None => nice(&self.cur) }
    }
    /// La operación, encima del resultado
    pub fn expr(&self) -> String {
        if self.done { return self.shown.clone(); }
        let mut s = self.write(&self.toks); if let Some(l) = self.label.as_ref().filter(|_| self.ready) { if !s.is_empty() { s.push(' '); } s += l; } s
    }
    fn write(&self, t: &[Tok]) -> String {
        let mut o = String::new();
        for k in t {
            let w = match k { Tok::Num(_, l) => l.clone(), Tok::Op(c) => sign(*c).into(), Tok::Open => "(".into(), Tok::Close => ")".into() };
            if !o.is_empty() && !o.ends_with('(') && *k != Tok::Close { o.push(' '); } o += &w;
        }
        o
    }
    pub fn open(&self) -> usize { self.toks.iter().filter(|t| **t == Tok::Open).count() - self.toks.iter().filter(|t| **t == Tok::Close).count() }
    pub fn clear(&mut self) { self.toks.clear(); self.cur.clear(); self.val = V::default(); self.label = None; self.ready = true; self.err = None; self.last = None; self.done = false; self.shown.clear(); }
    pub fn clear_entry(&mut self) { if self.err.is_some() || self.done { return self.clear(); } self.cur.clear(); self.val = V::default(); self.label = None; }
    pub fn back(&mut self) { if self.err.is_some() { return self.clear(); } if self.cur.is_empty() { if self.done { self.shown.clear(); self.done = false; } return; } self.cur.pop(); if self.cur == "-" || self.cur.is_empty() { self.cur.clear(); self.val = V::default(); } }

    /// Empieza un operando nuevo si lo que hay es un resultado
    fn begin(&mut self) {
        if self.err.is_some() || self.done { let l = self.last.take(); self.clear(); self.last = l; }
        // «(2+3) 4»: lo nuevo sustituye al paréntesis
        if self.toks.last() == Some(&Tok::Close) { self.drop_group(); }
        self.label = None; self.ready = true;
    }
    fn drop_group(&mut self) { let mut n = 0; while let Some(t) = self.toks.pop() { match t { Tok::Close => n += 1, Tok::Open => { n -= 1; if n == 0 { break; } } _ => {} } } }
    pub fn digit(&mut self, d: char) {
        let int = self.int(); if int && !d.to_ascii_uppercase().is_digit(self.base) || !int && !d.is_ascii_digit() { return; }
        self.begin(); let mut n = self.cur.clone(); if n == "0" { n.clear(); } n.push(d.to_ascii_uppercase());
        if int { if self.parse_int(&n).is_some() { self.cur = n; } return; }
        let e = n.split_once('e'); if e.map_or(n.chars().filter(char::is_ascii_digit).count() > 16, |(_, x)| x.trim_start_matches('-').len() > 3) { return; }
        self.cur = n;
    }
    pub fn point(&mut self) { if self.int() { return; } self.begin(); if self.cur.contains(['.', 'e']) { return; } if self.cur.is_empty() { self.cur.push('0'); } self.cur.push('.'); }
    pub fn exp(&mut self) { if self.int() { return; } self.begin(); if !self.cur.contains('e') { if self.cur.is_empty() { self.cur.push('1'); } self.cur.push('e'); } }
    pub fn negate(&mut self) {
        if self.err.is_some() { return; }
        if self.cur.is_empty() || self.int() && self.base != 10 { let v = self.value(); return self.unary_set(V { f: -v.f, i: wrap(v.i.wrapping_neg(), self.bits) }, "negate"); }
        self.cur = match self.cur.split_once('e') {
            Some((m, e)) => match e.strip_prefix('-') { Some(r) => format!("{m}e{r}"), None => format!("{m}e-{e}") },
            None => match self.cur.strip_prefix('-') { Some(r) => r.into(), None => format!("-{}", self.cur) } };
    }
    fn unary_set(&mut self, v: V, name: &str) {
        if name == "negate" && v == V::default() { return; }
        let arg = self.operand(); if self.toks.last() == Some(&Tok::Close) { self.drop_group(); }
        if self.done { self.toks.clear(); self.done = false; }
        self.label = Some(format!("{name}({})", arg.strip_prefix('(').and_then(|a| a.strip_suffix(')')).unwrap_or(&arg))); self.val = v; self.cur.clear(); self.ready = true;
    }
    /// Cómo se escribe el operando actual en la operación
    fn operand(&self) -> String {
        if self.toks.last() == Some(&Tok::Close) { let mut n = 0; let i = self.toks.iter().rposition(|t| { match t { Tok::Close => n += 1, Tok::Open => n -= 1, _ => {} } n == 0 }).unwrap_or(0); return self.write(&self.toks[i..]); }
        self.label.clone().unwrap_or_else(|| self.fmt(self.value()))
    }
    fn fail(&mut self, e: &'static str) { self.err = Some(e); self.toks.clear(); self.cur.clear(); self.label = None; self.done = false; }

    fn ap(&self, o: char, a: V, b: V) -> R<V> {
        if self.int() {
            let (x, y) = (a.i, b.i); let sh = |y: i64| if (0..self.bits as i64).contains(&y) { Ok(y as u32) } else { Err(BAD) };
            return Ok(V { f: 0.0, i: wrap(match o { '+' => x.wrapping_add(y), '−' => x.wrapping_sub(y), '×' => x.wrapping_mul(y), '÷' | '%' if y == 0 => return Err(ZERO), '÷' => x.wrapping_div(y), '%' => x.wrapping_rem(y),
                '&' => x & y, '|' => x | y, '⊕' => x ^ y, '«' => x.wrapping_shl(sh(y)?), '»' => x.wrapping_shr(sh(y)?), _ => return Err(BAD) }, self.bits) });
        }
        let (x, y) = (a.f, b.f);
        let r = match o { '+' => add(x, y), '−' => add(x, -y), '×' => x * y, '÷' | '%' if y == 0.0 => return Err(ZERO), '÷' => x / y, '%' => x - y * (x / y).floor(), '^' => x.powf(y),
            '√' if y == 0.0 => return Err(ZERO), '√' if x < 0.0 && y.rem_euclid(2.0) == 1.0 => -(-x).powf(1.0 / y), '√' => { let r = x.powf(1.0 / y); if r.round().powf(y) == x { r.round() } else { r } } _ => return Err(BAD) };
        if r.is_nan() { Err(BAD) } else if r.is_infinite() { Err(BIG) } else { Ok(V { f: r, i: 0 }) }
    }
    /// Evalúa con prioridades (en la estándar, de izquierda a derecha)
    fn eval(&self, t: &[Tok]) -> R<V> {
        let (mut nums, mut ops): (Vec<V>, Vec<Option<char>>) = (vec![], vec![]);
        let lv = |o: char| if self.mode == Mode::Standard { 1 } else { level(o) };
        let red = |nums: &mut Vec<V>, o: char| -> R<()> { let b = nums.pop().ok_or(BAD)?; let a = nums.pop().ok_or(BAD)?; nums.push(self.ap(o, a, b)?); Ok(()) };
        for k in t { match k {
            Tok::Num(v, _) => nums.push(*v), Tok::Open => ops.push(None),
            Tok::Close => while let Some(o) = ops.pop() { match o { Some(o) => red(&mut nums, o)?, None => break } },
            Tok::Op(o) => { while let Some(Some(p)) = ops.last().copied() { if lv(p) >= lv(*o) { ops.pop(); red(&mut nums, p)?; } else { break; } } ops.push(Some(*o)); }
        } }
        while let Some(o) = ops.pop() { if let Some(o) = o { red(&mut nums, o)?; } }
        nums.pop().ok_or(BAD)
    }
    /// Mete el operando actual en la operación
    fn push(&mut self) { if self.toks.last() != Some(&Tok::Close) { let t = Tok::Num(self.value(), self.operand()); self.toks.push(t); } self.cur.clear(); self.label = None; }
    pub fn op(&mut self, o: char) {
        if self.err.is_some() || self.int() && matches!(o, '^' | '√') || !self.int() && level(o) < 5 { return; }
        if self.done { let v = self.val; self.toks.clear(); self.done = false; self.label = None; self.val = v; self.ready = true; }
        if !self.ready { if let Some(Tok::Op(p)) = self.toks.last_mut() { *p = o; return; } }
        self.push();
        // resultado parcial: lo que ya se puede calcular desde el último paréntesis abierto
        let mut n = 0; let from = self.toks.iter().rposition(|t| { match t { Tok::Close => n += 1, Tok::Open => n -= 1, _ => {} } n < 0 }).map_or(0, |i| i + 1);
        let lv = |o: char| if self.mode == Mode::Standard { 1 } else { level(o) };
        let mut cut = from; let mut d = 0;
        for (i, t) in self.toks.iter().enumerate().skip(from) { match t { Tok::Open => d += 1, Tok::Close => d -= 1, Tok::Op(p) if d == 0 && lv(*p) < lv(o) => cut = i + 1, _ => {} } }
        match self.eval(&self.toks[cut..]) { Ok(v) => self.val = v, Err(e) => return self.fail(e) }
        if self.mode == Mode::Standard { let l = self.fmt(self.val); self.toks = vec![Tok::Num(self.val, l)]; }
        self.toks.push(Tok::Op(o)); self.ready = false;
    }
    pub fn paren(&mut self, open: bool) {
        if self.err.is_some() || matches!(self.mode, Mode::Standard | Mode::Converter) { return; }
        if open { if self.done { self.clear(); } if self.toks.last() == Some(&Tok::Close) || self.open() >= 25 { return; } self.toks.push(Tok::Open); self.cur.clear(); self.val = V::default(); self.label = None; self.ready = true; return; }
        if self.open() == 0 || self.done { return; }
        self.push(); self.toks.push(Tok::Close);
        let mut n = 0; let i = self.toks.iter().rposition(|t| { match t { Tok::Close => n += 1, Tok::Open => n -= 1, _ => {} } n == 0 }).unwrap_or(0);
        match self.eval(&self.toks[i..]) { Ok(v) => { self.val = v; self.ready = true; } Err(e) => self.fail(e) }
    }
    pub fn equals(&mut self) {
        if self.err.is_some() { return self.clear(); }
        if self.done || self.toks.is_empty() {
            // «=» otra vez: repite la última operación
            if let Some((o, b, l)) = self.last.clone() { let a = self.value(); let la = self.operand_plain(); self.toks = vec![Tok::Num(a, la), Tok::Op(o), Tok::Num(b, l)]; self.cur.clear(); }
            else { let v = self.value(); self.toks = vec![Tok::Num(v, self.operand())]; }
        } else {
            self.push(); for _ in 0..self.open() { self.toks.push(Tok::Close); }
            self.last = match self.toks.as_slice() { [.., Tok::Op(o), Tok::Num(v, l)] => Some((*o, *v, l.clone())), _ => None };
        }
        match self.eval(&self.toks) {
            Ok(v) => { self.shown = format!("{} =", self.write(&self.toks)); self.hist.insert(0, (self.shown.clone(), v)); self.hist.truncate(200); self.val = v; self.toks.clear(); self.cur.clear(); self.label = None; self.ready = true; self.done = true; }
            Err(e) => self.fail(e),
        }
    }
    fn operand_plain(&self) -> String { self.fmt(self.value()) }
    /// Toma un valor de la memoria o del historial
    pub fn recall(&mut self, v: V) { self.begin(); self.cur.clear(); self.val = v; }
    pub fn percent(&mut self) {
        if self.err.is_some() || self.int() { return; }
        let v = self.value().f; let r = match self.toks.as_slice() { [.., Tok::Num(a, _), Tok::Op('+' | '−')] if !self.done => a.f * v / 100.0, _ if self.toks.is_empty() && !self.done && self.mode == Mode::Standard => 0.0, _ => v / 100.0 };
        if self.toks.last() == Some(&Tok::Close) { self.drop_group(); } if self.done { self.done = false; }
        self.cur.clear(); self.val = V { f: r, i: 0 }; self.label = Some(show(r)); self.ready = true;
    }
    pub fn unary(&mut self, name: &str) {
        if self.err.is_some() { return; }
        let v = self.value(); let x = v.f;
        if self.int() { if name == "NOT" { self.unary_set(V { f: 0.0, i: wrap(!v.i, self.bits) }, "NOT"); } return; }
        let ang = |x: f64| if self.deg { x.to_radians() } else { x }; let back = |x: f64| if self.deg { x.to_degrees() } else { x };
        // en grados, los ángulos exactos dan valores exactos
        let quarter = if self.deg { Some(x / 90.0).filter(|q| q.fract() == 0.0).map(|q| q.rem_euclid(4.0) as i32) } else { None };
        let clean = |r: f64| if r.abs() < 1e-15 { 0.0 } else { r };
        let tan = || match quarter { Some(1 | 3) => Err(BAD), Some(_) => Ok(0.0), None => Ok(clean(ang(x).tan())) };
        let r: R<f64> = match name {
            "√" => if x < 0.0 { Err(BAD) } else { Ok(x.sqrt()) }, "∛" => Ok(x.cbrt()), "sqr" => Ok(x * x), "cube" => Ok(x * x * x), "1/" => if x == 0.0 { Err(ZERO) } else { Ok(1.0 / x) },
            "abs" => Ok(x.abs()), "fact" => fact(x), "ln" | "log" => if x <= 0.0 { Err(BAD) } else if name == "ln" { Ok(x.ln()) } else { Ok(x.log10()) }, "10^" => Ok(10f64.powf(x)), "2^" => Ok(x.exp2()), "e^" => Ok(x.exp()),
            "sin" => Ok(match quarter { Some(q) => [0.0, 1.0, 0.0, -1.0][q as usize], None => clean(ang(x).sin()) }), "cos" => Ok(match quarter { Some(q) => [1.0, 0.0, -1.0, 0.0][q as usize], None => clean(ang(x).cos()) }), "tan" => tan(),
            "asin" | "acos" if x.abs() > 1.0 => Err(BAD), "asin" => Ok(back(x.asin())), "acos" => Ok(back(x.acos())), "atan" => Ok(back(x.atan())),
            "floor" => Ok(x.floor()), "ceil" => Ok(x.ceil()), _ => return };
        match r { Ok(r) if r.is_finite() => self.unary_set(V { f: r, i: 0 }, name), Ok(r) if r.is_nan() => self.fail(BAD), Ok(_) => self.fail(BIG), Err(e) => self.fail(e) }
    }
    pub fn constant(&mut self, x: f64, l: &str) { if self.int() { return; } self.begin(); self.cur.clear(); self.val = V { f: x, i: 0 }; self.label = Some(l.into()); }
    pub fn set_base(&mut self, b: u32) { let v = self.value(); self.base = b; self.cur.clear(); self.val = v; }
    pub fn set_bits(&mut self, b: u32) { let v = self.value(); self.bits = b; self.cur.clear(); self.val = V { f: 0.0, i: wrap(v.i, b) }; self.toks.clear(); self.label = None; self.done = false; }
    pub fn mem_add(&mut self, s: f64) { let v = self.value(); let m = self.mem.unwrap_or_default(); self.mem = Some(V { f: add(m.f, v.f * s), i: wrap(m.i.wrapping_add(if s < 0.0 { v.i.wrapping_neg() } else { v.i }), self.bits) }); self.fix(); }
    pub fn mem_store(&mut self) { self.mem = Some(self.value()); self.fix(); }
    pub fn mem_recall(&mut self) { if let Some(m) = self.mem { self.recall(m); } }
    /// lo escrito pasa a ser un valor: la próxima cifra empieza un número nuevo
    fn fix(&mut self) { let v = self.value(); self.cur.clear(); self.val = v; }
    /// Pega un número escrito a la española («1.234,5») o con punto decimal («1234.5», «1,234.5»)
    pub fn paste(&mut self, t: &str) -> bool {
        let t: String = t.trim().chars().filter(|c| !c.is_whitespace() && *c != '_').collect::<String>().replace('−', "-");
        if self.int() { let s = t.replace('.', ""); let s = s.strip_prefix("0x").or(s.strip_prefix("0b")).unwrap_or(&s); return match self.parse_int(s) { Some(v) => { self.recall(V { f: 0.0, i: v }); true } None => false }; }
        let n = match (t.rfind(','), t.rfind('.')) { (Some(c), Some(p)) if c > p => t.replace('.', "").replace(',', "."), (Some(_), Some(_)) => t.replace(',', ""), (Some(_), None) if t.matches(',').count() == 1 => t.replace(',', "."), (None, Some(_)) if t.matches('.').count() > 1 => t.replace('.', ""), _ => t };
        if !n.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.') { return false; }
        match n.parse::<f64>() { Ok(v) if v.is_finite() => { self.recall(V { f: v, i: 0 }); true } _ => false }
    }
}

/// Conversor: (categoría, [(unidad, cuántas unidades base son)]). La temperatura va aparte
pub type Units = (&'static str, &'static [(&'static str, f64)]);
pub const UNITS: [Units; 11] = [
    ("Longitud", &[("Milímetros", 1e-3), ("Centímetros", 1e-2), ("Metros", 1.0), ("Kilómetros", 1e3), ("Pulgadas", 0.0254), ("Pies", 0.3048), ("Yardas", 0.9144), ("Millas", 1609.344), ("Millas náuticas", 1852.0), ("Micrómetros", 1e-6), ("Nanómetros", 1e-9)]),
    ("Peso y masa", &[("Miligramos", 1e-6), ("Gramos", 1e-3), ("Kilogramos", 1.0), ("Toneladas", 1e3), ("Onzas", 0.028349523125), ("Libras", 0.45359237), ("Quilates", 2e-4)]),
    ("Temperatura", &[("Celsius", 0.0), ("Fahrenheit", 1.0), ("Kelvin", 2.0)]),
    ("Volumen", &[("Mililitros", 1e-3), ("Centilitros", 1e-2), ("Litros", 1.0), ("Metros cúbicos", 1e3), ("Cucharaditas (EE. UU.)", 0.00492892159375), ("Cucharadas (EE. UU.)", 0.01478676478125), ("Tazas (EE. UU.)", 0.2365882365), ("Pintas (EE. UU.)", 0.473176473), ("Galones (EE. UU.)", 3.785411784), ("Pintas (R. U.)", 0.56826125), ("Galones (R. U.)", 4.54609)]),
    ("Área", &[("Centímetros cuadrados", 1e-4), ("Metros cuadrados", 1.0), ("Hectáreas", 1e4), ("Kilómetros cuadrados", 1e6), ("Pies cuadrados", 0.09290304), ("Acres", 4046.8564224), ("Millas cuadradas", 2589988.110336)]),
    ("Velocidad", &[("Metros por segundo", 1.0), ("Kilómetros por hora", 1.0 / 3.6), ("Millas por hora", 0.44704), ("Nudos", 1852.0 / 3600.0), ("Pies por segundo", 0.3048), ("Mach", 340.3)]),
    ("Tiempo", &[("Milisegundos", 1e-3), ("Segundos", 1.0), ("Minutos", 60.0), ("Horas", 3600.0), ("Días", 86400.0), ("Semanas", 604800.0), ("Años", 31557600.0)]),
    ("Datos", &[("Bits", 0.125), ("Bytes", 1.0), ("Kilobytes", 1e3), ("Kibibytes", 1024.0), ("Megabytes", 1e6), ("Mebibytes", 1048576.0), ("Gigabytes", 1e9), ("Gibibytes", 1073741824.0), ("Terabytes", 1e12), ("Tebibytes", 1099511627776.0), ("Megabits", 125e3), ("Gigabits", 125e6)]),
    ("Energía", &[("Julios", 1.0), ("Kilojulios", 1e3), ("Calorías", 4.184), ("Kilocalorías", 4184.0), ("Vatios hora", 3600.0), ("Kilovatios hora", 3.6e6), ("BTU", 1055.05585262)]),
    ("Presión", &[("Pascales", 1.0), ("Kilopascales", 1e3), ("Bares", 1e5), ("Atmósferas", 101325.0), ("Milímetros de mercurio", 133.322387415), ("PSI", 6894.757293168)]),
    ("Ángulo", &[("Grados", 1.0), ("Radianes", 180.0 / std::f64::consts::PI), ("Gradianes", 0.9)]),
];
pub fn convert(cat: usize, from: usize, to: usize, v: f64) -> f64 {
    let u = UNITS[cat].1; if from == to { return v; }
    if UNITS[cat].0 == "Temperatura" {
        let c = match from { 0 => v, 1 => (v - 32.0) * 5.0 / 9.0, _ => add(v, -273.15) };
        return match to { 0 => c, 1 => add(c * 9.0 / 5.0, 32.0), _ => add(c, 273.15) };
    }
    v * u[from].1 / u[to].1
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Teclas: cifras , + - * / ^ m(mod) ( ) = % n(±) r(√) s(x²) i(1/x) < (borrar) c(CE)
    fn keys(c: &mut Calc, s: &str) { for k in s.chars() { match k { ',' => c.point(), '+' => c.op('+'), '-' => c.op('−'), '*' => c.op('×'), '/' => c.op('÷'), '^' => c.op('^'), 'm' => c.op('%'), '(' => c.paren(true), ')' => c.paren(false), '=' => c.equals(), '%' => c.percent(), 'n' => c.negate(), 'r' => c.unary("√"), 's' => c.unary("sqr"), 'i' => c.unary("1/"), '<' => c.back(), 'c' => c.clear_entry(), '&' | '|' | '«' | '»' | '⊕' => c.op(k), d => c.digit(d) } } }
    fn run(m: Mode, s: &str) -> String { let mut c = Calc::new(); c.set_mode(m); keys(&mut c, s); c.display() }
    #[test]
    fn estandar() {
        for (a, b) in [("2+3*4=", "20"), ("0,1+0,2=", "0,3"), ("0,1+0,2-0,3=", "0"), ("1/3*3=", "1"), ("5+=", "10"), ("5+3==", "11"), ("5+3=2=", "5"), ("200+10%=", "220"), ("200*10%=", "20"), ("50%", "0"), ("9r", "3"), ("5n", "-5"), ("5+3n=", "2"), ("8/0=", ZERO), ("8/0=7", "7"),
            ("1234567,5", "1.234.567,5"), ("12<", "1"), ("1<", "0"), ("12+34c5=", "17"), ("2+-3=", "-1"), ("4i", "0,25"), ("1,0", "1,0"), ("00,50", "0,50"), ("9999999999999999*9999999999999999=", "1e+32"), ("3s+4s=", "25"), ("2+3=*4=", "20"), ("=", "0"), ("7=", "7")] { assert_eq!(run(Mode::Standard, a), b, "{a}"); }
    }
    #[test]
    fn cientifica() {
        for (a, b) in [("2+3*4=", "14"), ("(2+3)*4=", "20"), ("2*(3+4", "4"), ("2*(3+4=", "14"), ("2^3^2=", "64"), ("2^10=", "1.024"), ("10m3=", "1"), ("2*(3+4)r=", "5,29150262212918"), ("((2+3)*2)=", "10"), ("(2+3)4=", "4"), ("2+3*4-", "14"), ("5-(2-3)=", "6")] { assert_eq!(run(Mode::Scientific, a), b, "{a}"); }
        let f = |x: f64, n: &str| { let mut c = Calc::new(); c.set_mode(Mode::Scientific); c.recall(V { f: x, i: 0 }); c.unary(n); c.display() };
        for (x, n, r) in [(30.0, "sin", "0,5"), (180.0, "sin", "0"), (90.0, "cos", "0"), (45.0, "tan", "1"), (90.0, "tan", BAD), (5.0, "fact", "120"), (0.5, "fact", "0,886226925452758"), (200.0, "fact", BIG), (-1.0, "fact", BAD), (-4.0, "√", BAD), (1000.0, "log", "3"), (0.0, "ln", BAD), (27.0, "∛", "3"), (1.0, "asin", "90")] { assert_eq!(f(x, n), r, "{n}({x})"); }
        let mut c = Calc::new(); c.set_mode(Mode::Scientific); keys(&mut c, "2*(3+4)"); assert_eq!(c.expr(), "2 × (3 + 4)"); c.unary("sqr"); assert_eq!((c.expr().as_str(), c.display().as_str()), ("2 × sqr(3 + 4)", "49"));
        let mut c = Calc::new(); c.set_mode(Mode::Scientific); keys(&mut c, "2"); c.exp(); keys(&mut c, "3n"); assert_eq!(c.display(), "2e-3"); keys(&mut c, "="); assert_eq!(c.display(), "0,002");
        let mut c = Calc::new(); c.set_mode(Mode::Scientific); keys(&mut c, "27"); c.op('√'); keys(&mut c, "3="); assert_eq!(c.display(), "3");
    }
    #[test]
    fn programador() {
        for (a, b) in [("7/2=", "3"), ("12&10=", "8"), ("12|3=", "15"), ("1«10=", "1.024"), ("1|2&3=", "3"), ("5-8=", "-3"), ("1/0=", ZERO), ("6⊕3=", "5"), ("1«64=", BAD), ("9223372036854775807+1=", "-9.223.372.036.854.775.808")] { assert_eq!(run(Mode::Programmer, a), b, "{a}"); }
        let mut c = Calc::new(); c.set_mode(Mode::Programmer); keys(&mut c, "255"); c.set_base(16); assert_eq!(c.display(), "FF"); keys(&mut c, "+1="); assert_eq!(c.display(), "100"); c.set_base(2); assert_eq!(c.display(), "0001 0000 0000"); keys(&mut c, "2"); assert_eq!(c.display(), "0001 0000 0000");
        let mut c = Calc::new(); c.set_mode(Mode::Programmer); keys(&mut c, "300"); c.set_bits(8); assert_eq!(c.display(), "44"); keys(&mut c, "200"); assert_eq!(c.display(), "20"); c.unary("NOT"); assert_eq!(c.display(), "-21"); c.set_base(16); assert_eq!(c.display(), "EB");
    }
    #[test]
    fn memoria_pegar_y_conversor() {
        let mut c = Calc::new(); keys(&mut c, "5"); c.mem_store(); keys(&mut c, "3"); c.mem_add(1.0); c.mem_add(-2.0); c.clear(); c.mem_recall(); assert_eq!(c.display(), "2"); keys(&mut c, "+4="); assert_eq!(c.display(), "6"); assert_eq!(c.hist[0].0, "2 + 4 =");
        for (a, b) in [("1.234,5", "1.234,5"), ("1234.5", "1.234,5"), ("1,234.5", "1.234,5"), ("1.234.567", "1.234.567"), ("-3,5", "-3,5"), (" 12 \n", "12")] { assert!(c.paste(a)); assert_eq!(c.display(), b); }
        for x in ["hola", "inf", "NaN", "", "1e999"] { assert!(!c.paste(x), "{x}"); }
        for (k, a, b, v, r) in [(0, 7, 3, 1.0, "1,609344"), (2, 0, 1, 100.0, "212"), (2, 1, 0, 32.0, "0"), (2, 2, 0, 0.0, "-273,15"), (7, 7, 5, 1.0, "1.024"), (5, 1, 0, 36.0, "10"), (6, 3, 2, 1.5, "90"), (10, 0, 1, 180.0, "3,14159265358979")] { assert_eq!(show(convert(k, a, b, v)), r); }
        for u in UNITS { for a in 0..u.1.len() { let k = UNITS.iter().position(|x| x.0 == u.0).unwrap(); for b in 0..u.1.len() { let x = convert(k, b, a, convert(k, a, b, 7.0)); assert!((x - 7.0).abs() < 1e-9); } } }
        assert_eq!((show(1e16).as_str(), show(1e-10).as_str(), show(123456789012345.0).as_str(), show(-0.5).as_str()), ("1e+16", "1e-10", "123.456.789.012.345", "-0,5"));
    }
    #[test]
    fn teclas_al_azar() {
        let k: Vec<char> = "0123456789,+-*/^m()=%nrsi<c".chars().collect(); let mut x = 12345u64;
        for m in [Mode::Standard, Mode::Scientific, Mode::Programmer] { let mut c = Calc::new(); c.set_mode(m); for _ in 0..200_000 { x ^= x << 13; x ^= x >> 7; x ^= x << 17; keys(&mut c, &k[(x % k.len() as u64) as usize].to_string()); let _ = (c.display(), c.expr(), c.open()); } }
    }
}
