//! A text as it is edited, with every line end as `\n`, and the file's own line ends put back when it is saved.

use std::time::{Duration, Instant};

use similar::{Algorithm, DiffTag, capture_diff_slices_deadline};

const BOM: char = '\u{feff}';

/// Each line and what ends it: `\r\n`, `\n`, `\r`, or nothing after the last one.
fn lines(text: &str) -> Vec<(&str, &str)> {
    let mut out = vec![];
    let mut rest = text;
    while !rest.is_empty() {
        let at = rest.find(['\r', '\n']).unwrap_or(rest.len());
        let end = match &rest[at..] {
            r if r.starts_with("\r\n") => 2,
            "" => 0,
            _ => 1,
        };
        out.push((&rest[..at], &rest[at..at + end]));
        rest = &rest[at + end..];
    }
    out
}

/// The file's text to edit: no byte order mark, and `\n` after every line.
pub fn plain(file: &str) -> String {
    let text = file.strip_prefix(BOM).unwrap_or(file);
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// `text`, an edit of `plain(file)`, as the file keeps it: its byte order mark, an unchanged line's own end, and the
/// end most of the file's lines have after a new one.
pub fn restore(file: &str, text: &str) -> String {
    let (mark, old) = match file.strip_prefix(BOM) {
        Some(rest) => (&file[..BOM.len_utf8()], lines(rest)),
        None => ("", lines(file)),
    };
    let new = lines(text);
    let count = |end: &str| old.iter().filter(|(_, e)| *e == end).count();
    // The last of the most common: `\n` wins a tie, and a file without a line end.
    let common = ["\r", "\r\n", "\n"]
        .into_iter()
        .max_by_key(|e| count(e))
        .unwrap_or("\n");
    let mut ends = vec![common; new.len()];
    let words = |l: &[(&str, &str)]| l.iter().map(|(t, _)| t.to_string()).collect::<Vec<_>>();
    // Two long texts with little in common: past the deadline, the rest counts as new lines.
    let deadline = Instant::now() + Duration::from_secs(1);
    for op in
        capture_diff_slices_deadline(Algorithm::Myers, &words(&old), &words(&new), Some(deadline))
    {
        let (tag, was, is) = op.as_tag_tuple();
        if tag != DiffTag::Equal {
            continue;
        }
        for (o, n) in was.zip(is) {
            if !old[o].1.is_empty() {
                ends[n] = old[o].1;
            }
        }
    }
    let mut out = String::from(mark);
    for ((line, end), own) in new.iter().zip(ends) {
        out.push_str(line);
        if !end.is_empty() {
            out.push_str(own);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_that_changes_nothing_gives_the_file_back() {
        for file in [
            "",
            "a",
            "a\r\nb\nc\rd",
            "\u{feff}a\r\n\r\n",
            "\r\n\n\r\r\n",
            "\n",
        ] {
            assert_eq!(restore(file, &plain(file)), file, "{file:?}");
        }
    }

    #[test]
    fn an_unchanged_line_keeps_its_end_and_a_new_one_takes_the_most_common() {
        let file = "\u{feff}one\r\ntwo\nthree\r\nfour";
        assert_eq!(plain(file), "one\ntwo\nthree\nfour");
        assert_eq!(
            restore(file, "one\nnew\ntwo\nthree\nfour\nfive\n"),
            "\u{feff}one\r\nnew\r\ntwo\nthree\r\nfour\r\nfive\r\n"
        );
        assert_eq!(restore("a", "a\nb\n"), "a\nb\n");
        assert_eq!(restore("a\r\nb\r\n", ""), "");
    }
}
