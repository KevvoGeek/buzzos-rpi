//! Comparación de versiones estilo rpm/pacman: "1.10.2-1" > "1.9-3"
use std::cmp::Ordering;

pub fn cmp(a: &str, b: &str) -> Ordering {
    let (av, ar) = split_rel(a);
    let (bv, br) = split_rel(b);
    match cmp_segments(av, bv) {
        Ordering::Equal => cmp_segments(ar, br),
        o => o,
    }
}

fn split_rel(v: &str) -> (&str, &str) {
    match v.rsplit_once('-') {
        Some((ver, rel)) => (ver, rel),
        None => (v, "0"),
    }
}

fn cmp_segments(a: &str, b: &str) -> Ordering {
    let seg = |s: &str| -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut digit = None;
        for c in s.chars() {
            if !c.is_ascii_alphanumeric() {
                if !cur.is_empty() { out.push(std::mem::take(&mut cur)); }
                digit = None;
                continue;
            }
            let d = c.is_ascii_digit();
            if digit.is_some() && digit != Some(d) { out.push(std::mem::take(&mut cur)); }
            digit = Some(d);
            cur.push(c);
        }
        if !cur.is_empty() { out.push(cur); }
        out
    };
    let (sa, sb) = (seg(a), seg(b));
    for (x, y) in sa.iter().zip(sb.iter()) {
        let o = match (x.parse::<u128>(), y.parse::<u128>()) {
            (Ok(n), Ok(m)) => n.cmp(&m),
            (Ok(_), Err(_)) => Ordering::Greater, // numérico > alfabético
            (Err(_), Ok(_)) => Ordering::Less,
            _ => x.cmp(y),
        };
        if o != Ordering::Equal { return o; }
    }
    sa.len().cmp(&sb.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn orden() {
        assert_eq!(cmp("1.10", "1.9"), Ordering::Greater);
        assert_eq!(cmp("1.0-2", "1.0-10"), Ordering::Less);
        assert_eq!(cmp("2.0", "2.0"), Ordering::Equal);
        assert_eq!(cmp("1.0a", "1.0"), Ordering::Greater);
        assert_eq!(cmp("1.0.1", "1.0"), Ordering::Greater);
    }
}
