//! Git LFS pointers (G14), from the donor's `lib/git-lfs.ts`: a small text file standing for a large one. A local
//! diff shows "LFS file, 12.0 MB" instead of the pointer's lines. Downloads are not ported.

pub struct LfsPointer {
    pub oid: String,
    pub size: u64,
}

/// The spec line every v1 pointer starts with is `version https://git-lfs.<host>/spec/v1`.
fn is_version(line: &str) -> bool {
    line.strip_prefix("version https://git-lfs.")
        .is_some_and(|rest| rest.ends_with("/spec/v1") && !rest.contains(' '))
}

pub fn parse_lfs_pointer(content: &str) -> Option<LfsPointer> {
    if content.len() > 1024 {
        return None;
    }
    let text = content.replace("\r\n", "\n");
    let lines: Vec<&str> = text.trim_end().split('\n').collect();
    if !is_version(lines.first()?) {
        return None;
    }
    let oids: Vec<&str> = lines
        .iter()
        .filter(|l| l.starts_with("oid "))
        .copied()
        .collect();
    let sizes: Vec<&str> = lines
        .iter()
        .filter(|l| l.starts_with("size "))
        .copied()
        .collect();
    if oids.len() != 1 || sizes.len() != 1 {
        return None;
    }
    let oid = oids[0].strip_prefix("oid sha256:")?;
    if oid.len() != 64 || !oid.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) {
        return None;
    }
    let size = sizes[0].strip_prefix("size ")?;
    if size.is_empty() || !size.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(LfsPointer {
        oid: oid.into(),
        size: size.parse().ok().filter(|s| *s < (1u64 << 53))?,
    })
}

pub fn lfs_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}
