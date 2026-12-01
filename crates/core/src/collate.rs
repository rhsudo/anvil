//! Text order for names, titles and labels: the donor's `localeCompare(…, { sensitivity: 'base', numeric: true })`.

use std::cmp::Ordering;

/// Case-insensitive, with digit runs compared as numbers ("PR 9" < "PR 10").
// shortcut: not accent-insensitive and orders punctuation by code point (no ICU); add `icu_collator` if users notice.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let run = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.next_if(char::is_ascii_digit) {
                        s.push(c);
                    }
                    s
                };
                let (x, y) = (run(&mut a), run(&mut b));
                let (x, y) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                let order = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::natural_cmp;
    use std::cmp::Ordering::*;

    #[test]
    fn numeric_and_case_insensitive() {
        assert_eq!(natural_cmp("PR 9", "pr 10"), Less);
        assert_eq!(natural_cmp("Bug", "bug"), Equal);
        assert_eq!(natural_cmp("a2", "a02"), Equal);
        assert_eq!(natural_cmp("alpha", "beta"), Less);
        assert_eq!(natural_cmp("ab", "a"), Greater);
    }
}
