//! Cleaning what people type: titles, emoji, links, quantities.

/// Trimmed, at most `max` characters, `None` when empty.
#[must_use]
pub fn clip(s: Option<&str>, max: usize) -> Option<String> {
    s.map(|s| s.trim().chars().take(max).collect::<String>())
        .filter(|s| !s.is_empty())
}

/// A required title: trimmed, at most `max` characters, with control characters removed.
#[must_use]
pub fn title(s: &str, max: usize) -> Option<String> {
    let t: String = s
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect();
    let t = t.trim().to_string();
    (!t.is_empty()).then_some(t)
}

/// Any emoji is fine, however it was typed or pasted: one short symbol with no
/// letters or spaces in it. Keycaps (1️⃣, #️⃣) are the one place digits belong.
#[must_use]
pub fn emoji(raw: Option<&str>) -> Option<String> {
    let e = raw?.trim();
    let keycap = e.contains('\u{20E3}');
    let ok = !e.is_empty()
        && e.chars().count() <= 16
        && !e.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || c == '<'
                || c == '>'
                || c == '&'
                || c == '"'
                || c == '\''
        })
        && (keycap || !e.chars().any(char::is_alphanumeric));
    ok.then(|| e.to_string())
}

/// A hue rotation, 0–359; 0 (no tint) is stored as nothing.
#[must_use]
pub fn hue(raw: Option<&str>) -> Option<i64> {
    raw.and_then(|h| h.trim().parse::<i64>().ok())
        .map(|h| h.rem_euclid(360))
        .filter(|h| *h != 0)
}

/// Only plain web links, so nothing like `javascript:` ever lands in an href.
#[must_use]
pub fn link(s: Option<&str>) -> Option<String> {
    let link = clip(s, 2000)?;
    let lower = link.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    (!host.is_empty()
        && !host.contains('@')
        && !link
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '<' || c == '>'))
    .then_some(link)
}

/// "www.ikea.com/se/..." shows as "ikea.com".
#[must_use]
pub fn link_host(link: &str) -> Option<String> {
    let rest = link.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?;
    Some(host.trim_start_matches("www.").to_string()).filter(|h| !h.is_empty())
}

/// "2 milk", "milk x2" and "milk ×2" all mean two of milk.
#[must_use]
pub fn split_quantity(title: &str) -> (String, Option<String>) {
    let title = title.trim();
    if let Some((n, rest)) = title.split_once(' ') {
        let n = n.trim_end_matches(['x', '×']);
        if !n.is_empty()
            && n.len() <= 3
            && n.chars().all(|c| c.is_ascii_digit())
            && rest.chars().next().is_some_and(char::is_alphabetic)
        {
            return (rest.trim().to_string(), Some(n.to_string()));
        }
    }
    if let Some((rest, n)) = title.rsplit_once(' ') {
        let n = n.trim_start_matches(['x', '×']);
        let marked = title.len() > rest.len() + 1 + n.len();
        if marked && !n.is_empty() && n.len() <= 3 && n.chars().all(|c| c.is_ascii_digit()) {
            return (rest.trim().to_string(), Some(n.to_string()));
        }
    }
    (title.to_string(), None)
}

/// A same-site path for `?next=`, so a crafted link can't bounce someone elsewhere.
#[must_use]
pub fn safe_next(next: Option<&str>) -> &str {
    match next {
        Some(p)
            if p.starts_with('/')
                && !p.starts_with("//")
                && !p.contains('\\')
                && !p.contains("://")
                && !p.chars().any(char::is_control)
                && !p.starts_with("/login") =>
        {
            p
        }
        _ => "/",
    }
}

/// Percent-encodes a path for `?next=`.
#[must_use]
pub fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn quantities() {
        assert_eq!(split_quantity("2 milk"), ("milk".into(), Some("2".into())));
        assert_eq!(split_quantity("milk x2"), ("milk".into(), Some("2".into())));
        assert_eq!(
            split_quantity("eggs ×12"),
            ("eggs".into(), Some("12".into()))
        );
        assert_eq!(split_quantity("7up"), ("7up".into(), None));
        assert_eq!(split_quantity("2% milk"), ("2% milk".into(), None));
        assert_eq!(split_quantity("Route 66"), ("Route 66".into(), None));
    }

    #[test]
    fn links() {
        assert_eq!(
            link(Some("https://example.com/x")).as_deref(),
            Some("https://example.com/x")
        );
        assert_eq!(link(Some("javascript:alert(1)")), None);
        assert_eq!(link(Some("https://")), None);
        assert_eq!(link(Some("https://a b.com")), None);
        assert_eq!(link(Some("https://user@evil.com")), None);
        assert_eq!(link(Some("https://x.com/\"onmouseover=")), None);
        assert_eq!(
            link_host("https://www.ikea.com/se/x").as_deref(),
            Some("ikea.com")
        );
    }

    #[test]
    fn any_emoji_but_no_words() {
        for ok in ["🧹", "🧑‍🍳", "👩🏽‍💻", "🏳️‍🌈", "🇸🇪", "1️⃣", "♻️", "🫠"]
        {
            assert_eq!(emoji(Some(ok)).as_deref(), Some(ok), "{ok}");
        }
        for bad in ["", " ", "abc", "a🧹", "🧹 🧹", "1", "<", "\"🧹"] {
            assert_eq!(emoji(Some(bad)), None, "{bad:?}");
        }
    }

    #[test]
    fn next_paths() {
        assert_eq!(safe_next(Some("/lists/3")), "/lists/3");
        for bad in [
            "//evil.com",
            "https://evil.com",
            "/\\evil",
            "/login?next=/",
            "lists",
            "/a\nb",
        ] {
            assert_eq!(safe_next(Some(bad)), "/", "{bad}");
        }
    }

    proptest! {
        /// Whatever comes in, a cleaned link is http(s) and has no characters that could break out of an attribute.
        #[test]
        fn cleaned_links_are_safe(s in ".{0,60}") {
            if let Some(l) = link(Some(&s)) {
                let lower = l.to_ascii_lowercase();
                prop_assert!(lower.starts_with("http://") || lower.starts_with("https://"));
                prop_assert!(!l.contains('"') && !l.contains('<') && !l.chars().any(char::is_whitespace));
            }
        }

        #[test]
        fn safe_next_stays_on_site(s in ".{0,40}") {
            let n = safe_next(Some(&s));
            prop_assert!(n.starts_with('/') && !n.starts_with("//"));
        }

        #[test]
        fn titles_are_bounded(s in ".{0,300}") {
            if let Some(t) = title(&s, 120) {
                prop_assert!(t.chars().count() <= 120);
                prop_assert!(!t.is_empty());
                prop_assert!(!t.chars().any(char::is_control));
            }
        }
    }
}
