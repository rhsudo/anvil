//! A git remote as the reader may see it: its URL and git's errors without a login (invariant 7).

/// `url` without the userinfo of a `scheme://user[:pass]@host/…` URL; scp-style `git@host:path` and paths as they are.
pub fn shown_url(url: &str) -> String {
    redacted(url)
}

/// `text` with the userinfo of every `scheme://userinfo@` dropped.
pub fn redacted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        // The authority ends at the first `/`, whitespace or end; its last `@` ends the userinfo.
        let end = tail
            .find(|c: char| c == '/' || c.is_whitespace())
            .unwrap_or(tail.len());
        match tail[..end].rfind('@') {
            Some(at) => rest = &tail[at + 1..],
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

/// Why git failed, from its stderr: the first non-empty line that isn't a push's `To <url>`, without logins.
pub fn git_reason(stderr: &str) -> String {
    let line = stderr
        .lines()
        .find(|l| !l.trim().is_empty() && !l.starts_with("To "))
        .unwrap_or("no message");
    redacted(line)
}
