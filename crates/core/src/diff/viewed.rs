//! What a Viewed mark is kept under, from the donor's `lib/file-view-progress.ts` and `lib/pr-changes.ts`
//! (`changeContentKey`, the `changeId` hash in `src/pr-changes-service.ts`).
//!
//! A file's mark is kept under its change's content: path, previous path, status, blob and patch. A new head that
//! leaves the file's change alone has the same key, so its marks stay; a new change to the file starts afresh. A
//! symbol's mark is kept under the file's key and the symbol's id (`symbol_outline`), so it follows the file's.
//!
//! Ported in part: the donor keeps aliases from revision keys to content keys in the browser; Anvil has the diff on the
//! server and computes the content key directly. Not ported: review prints and tick carry-over across a changed file
//! (`earlierTicks`, `carryTicks`), sessions' untick memory for auto-view, Reset viewed and Undo.

use sha2::{Digest, Sha256};

use crate::diff::files::ChangedFile;

/// The file's change, as a key every revision with the same change shares.
pub fn content_key(file: &ChangedFile) -> String {
    let fields = serde_json::json!([
        file.filename,
        file.previous_filename,
        file.status.as_str(),
        file.sha,
        file.patch,
    ]);
    let digest = Sha256::digest(fields.to_string().as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// The stored key of a file's own mark.
pub fn file_mark(content_key: &str) -> String {
    format!("file:{content_key}")
}

/// The stored key of a symbol's mark, under its file's content key.
pub fn symbol_mark(content_key: &str, symbol_id: &str) -> String {
    format!("symbol:{}", serde_json::json!([content_key, symbol_id]))
}
