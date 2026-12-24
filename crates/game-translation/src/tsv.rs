//! A translation memory's field escaping: tabs, line feeds, carriage returns and backslashes
//! are written `\t`, `\n`, `\r`, `\\`.

pub fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r")
}

pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(o) => out.push(o),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let s = "a\tb\nc\rd\\e";
        assert_eq!(escape(s), "a\\tb\\nc\\rd\\\\e");
        assert_eq!(unescape(&escape(s)), s);
    }
}
