//! How large a goal's pull request is: a warning past `LARGE_PR` lines, never a limit.

use super::file_kinds::path_file_kinds;

pub const LARGE_PR: u64 = 5000;

/// The added and removed lines in `git diff --numstat -z`'s output, without lockfiles, generated files and fixtures.
pub fn changed_lines(numstat: &str) -> u64 {
    let mut parts = numstat.split('\0');
    let mut lines = 0;
    while let Some(part) = parts.next() {
        let mut cols = part.splitn(3, '\t');
        // A binary file has `-` for both.
        let mut count = || cols.next().and_then(|c| c.parse().ok()).unwrap_or(0);
        let changed: u64 = count() + count();
        // A renamed file's paths come after its counts, old then new.
        let path = match cols.next() {
            Some("") => parts.nth(1).unwrap_or_default(),
            path => path.unwrap_or_default(),
        };
        if counts(path) {
            lines += changed;
        }
    }
    lines
}

/// Whether a reader reads `path`: not a lockfile, a generated file or a fixture.
pub(crate) fn counts(path: &str) -> bool {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = name.split('.').next().unwrap_or_default();
    // The generated TypeScript client's files: goal_pb.ts.
    !(path_file_kinds(path).generated.value
        || stem.ends_with("_pb")
        || dir.split('/').any(|d| d == "fixtures"))
}

/// What to say of a pull request with `lines` changed lines; None when it isn't a large one.
pub fn large_pr(lines: u64) -> Option<String> {
    (lines > LARGE_PR).then(|| {
        format!(
            "This pull request has {} changed lines, over {}. Generated files, lockfiles and fixtures aren't counted. \
             Nothing is held for it: it only takes longer to review.",
            thousands(lines),
            thousands(LARGE_PR)
        )
    })
}

fn thousands(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        _ => format!("{},{:03}", thousands(n / 1000), n % 1000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_what_a_reviewer_reads() {
        let files = [
            "10\t5\tsrc/a.rs",
            "-\t-\tlogo.png",
            "3\t1\t",
            "Cargo.lock",
            "src/new.rs",
            "900\t0\tCargo.lock",
            "900\t0\tclient/goal_pb.ts",
            "900\t0\ttests/fixtures/a.json",
            "900\t0\ta.generated.ts",
        ];
        assert_eq!(changed_lines(&files.join("\0")), 19);
        assert_eq!(changed_lines(""), 0);
        assert_eq!(large_pr(5000), None);
        assert!(
            large_pr(1_234_567)
                .unwrap()
                .contains("has 1,234,567 changed")
        );
    }
}
