//! The Custom Endpoint models the reader has in VS Code on this machine, for the workbench to offer a copy. VS Code's
//! file is only read, and no key leaves this module: a group goes on with the fields named here and no others.

use serde_json::{Map, Value};
use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};

/// The vendor of VS Code's "Custom Endpoint" entries, the kind the bundled Copilot reads too.
const VENDOR: &str = "customendpoint";
/// A group's fields, but for `apiKey` (its key, or VS Code's reference to it) and `models`.
const GROUP: [&str; 1] = ["apiType"];
/// A model's fields in Copilot's schema (its package.json, `languageModelChatProviders`), but for `requestHeaders`: a
/// header can hold a key.
const MODEL: [&str; 19] = [
    "id",
    "name",
    "url",
    "apiType",
    "adaptiveThinking",
    "minThinkingBudget",
    "maxThinkingBudget",
    "toolCalling",
    "vision",
    "maxInputTokens",
    "maxOutputTokens",
    "contextWindow",
    "editTools",
    "thinking",
    "streaming",
    "zeroDataRetentionEnabled",
    "statefulResponses",
    "supportsReasoningEffort",
    "reasoningEffortFormat",
];
const OPTIONS: [&str; 2] = ["temperature", "top_p"];

#[derive(Debug, PartialEq)]
pub struct Group {
    pub name: String,
    /// `apiType` and `models`, as VS Code's file has them.
    pub configuration: Value,
    pub has_key: bool,
    pub has_headers: bool,
}

/// VS Code's own list, under the reader's configuration folder (`~/Library/Application Support` on a Mac).
/// shortcut: its default profile only; another profile's list is in `Code/User/profiles/<id>/`.
pub fn file(config: &Path) -> PathBuf {
    config.join("Code/User/chatLanguageModels.json")
}

/// The groups in `file`; none when VS Code has no such file.
pub async fn read(file: &Path) -> Result<Vec<Group>> {
    match tokio::fs::read_to_string(file).await {
        // The parser's own words could quote a key: the failure names the file only.
        Ok(text) => groups(&text).ok_or_else(|| {
            let said = format!("{} isn't a list VS Code can read", file.display());
            Error::new(ErrorKind::InvalidInput, said)
        }),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn pick(from: &Map<String, Value>, fields: &[&str]) -> Map<String, Value> {
    let kept = |f: &&str| Some(((*f).to_owned(), from.get(*f)?.clone()));
    fields.iter().filter_map(kept).collect()
}

fn groups(text: &str) -> Option<Vec<Group>> {
    let text = plain_json(text);
    if text.trim().is_empty() {
        return Some(Vec::new());
    }
    let Value::Array(all) = serde_json::from_str(&text).ok()? else {
        return None;
    };
    Some(all.iter().filter_map(group).collect())
}

fn group(entry: &Value) -> Option<Group> {
    let entry = entry.as_object()?;
    if entry.get("vendor")?.as_str()? != VENDOR {
        return None;
    }
    let models: Vec<_> = entry
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .collect();
    let copied = models.iter().map(|m| {
        let mut copy = pick(m, &MODEL);
        if let Some(options) = m.get("modelOptions").and_then(Value::as_object) {
            copy.insert("modelOptions".into(), pick(options, &OPTIONS).into());
        }
        Value::from(copy)
    });
    let mut configuration = pick(entry, &GROUP);
    configuration.insert("models".into(), copied.collect());
    Some(Group {
        name: entry.get("name")?.as_str()?.to_owned(),
        configuration: configuration.into(),
        has_key: entry.contains_key("apiKey"),
        has_headers: models.iter().any(|m| m.contains_key("requestHeaders")),
    })
}

/// `text` without its comments and trailing commas, which VS Code accepts in this file and JSON does not.
fn plain_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('"', _) => {
                out.push(c);
                while let Some(c) = chars.next() {
                    out.push(c);
                    match c {
                        '\\' => out.extend(chars.next()),
                        '"' => break,
                        _ => {}
                    }
                }
            }
            ('/', Some('/')) => while chars.next_if(|c| *c != '\n').is_some() {},
            ('/', Some('*')) => {
                chars.next();
                let mut star = false;
                for c in chars.by_ref() {
                    if star && c == '/' {
                        break;
                    }
                    star = c == '*';
                }
            }
            (']' | '}', _) => {
                let end = out.trim_end().len();
                if out[..end].ends_with(',') {
                    out.truncate(end - 1);
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// As VS Code's own editor leaves it: comments, a trailing comma, other vendors, and a key in every place one fits.
    const LIST: &str = r#"// mine
[
    { "vendor": "copilot", "name": "Not mine", "apiKey": "sk-1" },
    {
        "name": "Work // not a comment, ]",
        "vendor": "customendpoint",
        "apiKey": "sk-2", /* typed
        by hand */
        "apiType": "messages",
        "token": "sk-3",
        "models": [
            {
                "id": "m", "name": "M \" /* kept */", "url": "https://models.example/v1",
                "toolCalling": true, "vision": false, "maxOutputTokens": 8000, "contextWindow": 100000,
                "requestHeaders": { "x-key": "sk-4" }, "secret": "sk-5",
                "modelOptions": { "temperature": null, "key": "sk-6" },
            },
        ],
    },
    { "name": "Local", "vendor": "customendpoint", "models": [] },
]"#;

    #[test]
    fn a_group_goes_on_without_any_key() {
        let found = groups(LIST).unwrap();
        assert!(!format!("{found:?}").contains("sk-"), "{found:?}");
        let model = json!({
            "id": "m", "name": "M \" /* kept */", "url": "https://models.example/v1",
            "toolCalling": true, "vision": false, "maxOutputTokens": 8000, "contextWindow": 100_000,
            "modelOptions": { "temperature": null }
        });
        let expected = [
            Group {
                name: "Work // not a comment, ]".into(),
                configuration: json!({ "apiType": "messages", "models": [model] }),
                has_key: true,
                has_headers: true,
            },
            Group {
                name: "Local".into(),
                configuration: json!({ "models": [] }),
                has_key: false,
                has_headers: false,
            },
        ];
        assert_eq!(found, expected);
    }

    #[tokio::test]
    async fn a_file_that_is_missing_empty_or_broken() {
        let dir = tempfile::tempdir().unwrap();
        let file = file(dir.path());
        assert_eq!(read(&file).await.unwrap(), []);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, " // nothing yet\n").unwrap();
        assert_eq!(read(&file).await.unwrap(), []);
        for broken in [r#"[{ "apiKey": "sk-1" "#, r#"{ "apiKey": "sk-1" }"#] {
            std::fs::write(&file, broken).unwrap();
            let failed = read(&file).await.unwrap_err();
            assert!(!format!("{failed:?}").contains("sk-1"), "{failed:?}");
        }
    }
}
