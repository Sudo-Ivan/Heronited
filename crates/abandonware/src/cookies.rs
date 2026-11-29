//! Cookie jar helpers: merge `Set-Cookie` headers into name-value pairs.

use std::collections::HashMap;

pub type Jar = Vec<(String, String)>;

/// Turns the jar into a single `Cookie` header value.
pub fn header(jar: &Jar) -> String {
    jar.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")
}

/// Reads every `Set-Cookie` line from a response and updates `jar`.
pub fn absorb(jar: &mut Jar, headers: &[(String, String)]) {
    let mut map: HashMap<String, String> = jar.iter().cloned().collect();
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("set-cookie") {
            continue;
        }
        let pair = value.split_once(';').map(|(p, _)| p).unwrap_or(value.as_str());
        let Some((k, v)) = pair.split_once('=') else { continue };
        let k = k.trim();
        if k.is_empty() {
            continue;
        }
        map.insert(k.to_string(), v.trim().to_string());
    }
    *jar = map.into_iter().collect();
}

/// Merges another jar into this one (later values win).
#[cfg(test)]
fn merge(jar: &mut Jar, other: &Jar) {
    let mut map: HashMap<String, String> = jar.iter().cloned().collect();
    for (k, v) in other {
        map.insert(k.clone(), v.clone());
    }
    *jar = map.into_iter().collect();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_the_latest_value() {
        let mut jar = vec![("a".into(), "1".into()), ("b".into(), "2".into())];
        let other = vec![("b".into(), "9".into()), ("c".into(), "3".into())];
        merge(&mut jar, &other);
        jar.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(jar, vec![("a".into(), "1".into()), ("b".into(), "9".into()), ("c".into(), "3".into())]);
    }

    #[test]
    fn absorb_reads_set_cookie() {
        let mut jar = Vec::new();
        absorb(&mut jar, &[("set-cookie".into(), "sid=abc; Path=/".into())]);
        absorb(&mut jar, &[("set-cookie".into(), "x=1".into())]);
        jar.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(jar, vec![("sid".into(), "abc".into()), ("x".into(), "1".into())]);
    }

    #[test]
    fn header_joins_pairs() {
        let jar = vec![("a".into(), "1".into()), ("b".into(), "2".into())];
        assert_eq!(header(&jar), "a=1; b=2");
    }
}
