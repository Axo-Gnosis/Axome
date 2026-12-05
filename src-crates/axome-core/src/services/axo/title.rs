//! Generated chat titles and icons: one side request on the session's own model.

const PROMPT: &str = "Name this conversation for a sidebar list.\n\n\
Reply with JSON only: {\"title\": string, \"icons\": string[]}.\n\n\
- title: 2 to 6 words naming the task or topic, in the language the user writes in. No quotes, no trailing punctuation, no \"Chat about\".\n\
- icons: 4 or 5 icon names from the Hugeicons set that picture the topic, most specific first, ending with a common one. \
Use lowercase kebab-case names of concrete objects or symbols, such as bug, wrench, git-branch, database, rocket, shield, terminal, palette, book, search, sparkles, test-tube, code, package, cloud, globe, lock, key, chart, calendar, image, music, mail, folder, cpu, server. \
Do not add numbers or style suffixes.";

/// How many icon candidates are kept.
const MAX_ICONS: usize = 5;

/// The side request: live model (prompt cache), usage recorded as `side:title`, no `side` entry.
pub(super) fn request() -> axo::SideRequest {
    axo::SideRequest {
        prompt: PROMPT.to_owned(),
        label: Some("title".to_owned()),
        record: false,
        output: Some(serde_json::json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["title", "icons"],
            "properties": {
                "title": { "type": "string", "minLength": 1, "maxLength": 80 },
                "icons": { "type": "array", "items": { "type": "string" }, "maxItems": 8 }
            }
        })),
        ..Default::default()
    }
}

/// The title and the comma-joined icon candidates of a checked answer.
pub(super) fn parse(value: Option<serde_json::Value>) -> Option<(String, Option<String>)> {
    let value = value?;
    let title = value.get("title")?.as_str()?.trim();
    if title.is_empty() {
        return None;
    }
    let mut icons: Vec<String> = Vec::new();
    for name in value
        .get("icons")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
    {
        let slug: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c == ' ' || c == '_' { '-' } else { c })
            .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
            .collect();
        let slug = slug.trim_matches('-');
        if !slug.is_empty() && !icons.iter().any(|kept| kept == slug) {
            icons.push(slug.to_owned());
        }
    }
    icons.truncate(MAX_ICONS);
    Some((
        title.to_owned(),
        (!icons.is_empty()).then(|| icons.join(",")),
    ))
}

#[cfg(test)]
mod tests {
    use super::parse;
    use serde_json::json;

    #[test]
    fn parse_trims_the_title_and_normalizes_icon_names() {
        let answer = json!({
            "title": "  Fix login  ",
            "icons": ["Bug", "git branch", "bug", "???", "test_tube"]
        });
        assert_eq!(
            parse(Some(answer)),
            Some((
                "Fix login".to_owned(),
                Some("bug,git-branch,test-tube".to_owned())
            ))
        );
        assert_eq!(parse(Some(json!({ "title": " ", "icons": ["bug"] }))), None);
    }
}
