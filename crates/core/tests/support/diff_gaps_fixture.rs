//! The donor's `tests/fixtures/diff-gaps.ts` (frozen copy in `tests/fixtures/diff-gaps.ts`), mirrored line by line.
//! That fixture is TypeScript that builds its data, so the Rust tests rebuild the same strings here; nothing is
//! regenerated or written.
//!
//! `src/gaps.ts` has 200 lines before and 201 after. The first change replaces line 50 with two lines, so below it
//! the new side runs one line ahead of the old side. Its patch has two hunks, which leave three gaps: new lines 1–46,
//! 55–147 (old 54–146) and 155–201 (old 154–200). `zz/huge.ts` is a 3,000-line added file.
#![allow(dead_code)]

pub fn before_lines() -> Vec<String> {
    let mut before: Vec<String> = (1..=200)
        .map(|i| format!("export const g{i} = {i};"))
        .collect();
    // Line 152 is long enough to scroll sideways, so only the second hunk overflows.
    before[151] = format!("export const g152 = '{}';", "overflow ".repeat(40));
    before
}

pub fn after_lines_fixture() -> Vec<String> {
    let before = before_lines();
    let mut after: Vec<String> = before[..49].to_vec();
    after.push("export const g50 = 500;".into());
    after.push("export const g50b = 501;".into());
    after.extend_from_slice(&before[50..149]);
    after.push("export const g150 = 1500;".into());
    after.extend_from_slice(&before[150..]);
    after
}

pub fn gaps_patch() -> String {
    let (before, after) = (before_lines(), after_lines_fixture());
    let context = |from: usize, to: usize| {
        before[from - 1..to]
            .iter()
            .map(|l| format!(" {l}"))
            .collect::<Vec<_>>()
    };
    let mut lines = vec!["@@ -47,7 +47,8 @@".to_string()];
    lines.extend(context(47, 49));
    lines.push(format!("-{}", before[49]));
    lines.push(format!("+{}", after[49]));
    lines.push(format!("+{}", after[50]));
    lines.extend(context(51, 53));
    lines.push("@@ -147,7 +148,7 @@".into());
    lines.extend(context(147, 149));
    lines.push(format!("-{}", before[149]));
    lines.push(format!("+{}", after[150]));
    lines.extend(context(151, 153));
    lines.join("\n")
}

pub fn diff_gaps_before() -> String {
    format!("{}\n", before_lines().join("\n"))
}

pub fn diff_gaps_after() -> String {
    format!("{}\n", after_lines_fixture().join("\n"))
}

pub fn huge_lines() -> Vec<String> {
    (0..3000)
        .map(|k| format!("export function generated{k}(input: number): number {{ return input * {k} + {}; }}", k % 7))
        .collect()
}

pub fn huge_patch() -> String {
    let body: Vec<String> = huge_lines().iter().map(|l| format!("+{l}")).collect();
    format!("@@ -0,0 +1,3000 @@\n{}", body.join("\n"))
}
