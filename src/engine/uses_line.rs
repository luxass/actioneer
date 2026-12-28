//! Parse and rewrite `uses:` lines in workflow YAML source.

/// Quoting style used by a parsed `uses:` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteStyle {
    /// The `uses:` value is unquoted.
    None,
    /// The `uses:` value is wrapped in double quotes.
    Double,
    /// The `uses:` value is wrapped in single quotes.
    Single,
}

/// The `uses:` portion of one workflow source line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsesLine {
    /// Everything through the whitespace after `uses:` (indent, `- `, key).
    pub head: String,
    /// Unquoted `owner/repo@ref`.
    pub value: String,
    /// Quoting style preserved when rebuilding the source line.
    pub quote: QuoteStyle,
    /// Trailing `# comment` text, without the `#`.
    pub comment: Option<String>,
}

/// Split a standalone `uses:` or `- uses:` entry, not a mention inside other text.
pub fn split(line: &str) -> Option<UsesLine> {
    let value_start = uses_value_start(line)?;
    let rest = line[value_start..].trim_end_matches([' ', '\t', '\r', '\n']);
    let (quote, value, tail) = if let Some(inner) = rest.strip_prefix('"') {
        let (value, tail) = inner.split_once('"')?;
        (QuoteStyle::Double, value, tail)
    } else if let Some(inner) = rest.strip_prefix('\'') {
        let (value, tail) = inner.split_once('\'')?;
        (QuoteStyle::Single, value, tail)
    } else {
        let value = rest.split('#').next()?.trim_end_matches([' ', '\t']);
        (QuoteStyle::None, value, &rest[value.len()..])
    };
    if value.is_empty() {
        return None;
    }

    // Never discard unexpected text after a closing quote or treat an attached
    // `#` in the value as the start of a YAML comment.
    let comment = if tail.is_empty() {
        None
    } else {
        let text = after_yaml_space(tail)?.strip_prefix('#')?.trim();
        (!text.is_empty()).then(|| text.to_string())
    };
    Some(UsesLine {
        head: line[..value_start].to_string(),
        value: value.to_string(),
        quote,
        comment,
    })
}

/// Locate an edit in a complete source line. Unlike the public split/join pair,
/// the caller keeps the original line and replaces only the value and comment.
pub(crate) fn split_source_line(line: &str) -> Option<UsesLine> {
    split(line).or_else(|| split_inline_mapping(line))
}

/// Accept one complete step or job mapping, or a one-element steps sequence.
/// Let YAML identify the direct field so nested inputs never supply the span.
fn split_inline_mapping(line: &str) -> Option<UsesLine> {
    #[derive(serde::Deserialize)]
    struct Mapping<'a> {
        uses: &'a str,
    }

    if !line.contains("uses:") {
        return None;
    }
    let entry = line.trim_start_matches([' ', '\t']);
    let (key, body) = if let Some(item) = entry.strip_prefix('-') {
        ("", after_yaml_space(item)?)
    } else {
        let (key, rest) = entry.split_once(':')?;
        (key, after_yaml_space(rest)?)
    };
    let body = body.trim_end();
    if !body.starts_with(['{', '[']) {
        return None;
    }
    // Only a comment after the closing delimiter belongs to the pin. Parse
    // the complete prefix below so a delimiter inside quotes cannot match.
    let marker = body.match_indices('#').find(|(i, _)| {
        let prefix = &body[..*i];
        prefix.ends_with([' ', '\t']) && prefix.trim_end().ends_with(['}', ']'])
    });
    let (flow, comment) = match marker {
        Some((index, _)) => {
            let text = body[index + 1..].trim();
            (&body[..index], (!text.is_empty()).then(|| text.to_owned()))
        }
        None => (body, None),
    };
    if !flow.trim_end().ends_with(['}', ']']) {
        return None;
    }
    let field = if flow.starts_with('{') {
        serde_yaml::from_str::<Mapping<'_>>(flow).ok()?
    } else if key == "steps" {
        let [step] = serde_yaml::from_str::<[Mapping<'_>; 1]>(flow).ok()?;
        step
    } else {
        return None;
    };
    // A borrowed scalar identifies its exact offset even if a name or input
    // contains identical text. Reject aliases and nonliteral spellings.
    let start = field
        .uses
        .as_ptr()
        .addr()
        .checked_sub(line.as_ptr().addr())?;
    let prefix = line.get(..start)?;
    let (head, quote) = if let Some(head) = prefix.strip_suffix('\'') {
        (head, QuoteStyle::Single)
    } else if let Some(head) = prefix.strip_suffix('"') {
        (head, QuoteStyle::Double)
    } else {
        (prefix, QuoteStyle::None)
    };
    if !head.trim_end().ends_with("uses:") || field.uses.is_empty() {
        return None;
    }
    Some(UsesLine {
        head: head.to_owned(),
        value: field.uses.to_owned(),
        quote,
        comment,
    })
}

impl UsesLine {
    /// Replace the parsed spans from right to left, leaving all other bytes intact.
    pub(crate) fn replace_in(&self, source: &str, value: &str, comment: Option<&str>) -> String {
        let mut line = source.to_owned();
        if let Some(text) = comment {
            let end = source.trim_end().len();
            if let Some(old) = &self.comment {
                line.replace_range(end - old.len()..end, text);
            } else if source[..end].ends_with('#') {
                line.insert_str(end, &format!(" {text}"));
            } else {
                line.insert_str(end, &format!(" # {text}"));
            }
        }
        let start = self.head.len() + usize::from(self.quote != QuoteStyle::None);
        line.replace_range(start..start + self.value.len(), value);
        line
    }
}

/// Rebuild a full source line with a new action value and comment.
pub fn join(line: &UsesLine, value: &str, comment: Option<&str>) -> String {
    format!(
        "{}{}",
        line.head,
        format_uses_value(value, line.quote, comment)
    )
}

/// Byte index in `line` where the `uses:` value begins.
pub fn uses_value_start(line: &str) -> Option<usize> {
    let mut key = line.trim_start_matches([' ', '\t']);
    if let Some(rest) = key.strip_prefix('-') {
        key = after_yaml_space(rest)?;
    }
    let value = after_yaml_space(key.strip_prefix("uses:")?)?;
    Some(line.len() - value.len())
}

fn after_yaml_space(text: &str) -> Option<&str> {
    let rest = text.strip_prefix([' ', '\t'])?;
    Some(rest.trim_start_matches([' ', '\t']))
}

fn format_uses_value(value: &str, quote: QuoteStyle, comment: Option<&str>) -> String {
    let quoted = match quote {
        QuoteStyle::None => value.to_string(),
        QuoteStyle::Double => format!("\"{value}\""),
        QuoteStyle::Single => format!("'{value}'"),
    };
    match comment.filter(|c| !c.is_empty()) {
        Some(text) => format!("{quoted} # {text}"),
        None => quoted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_requires_a_standalone_key_and_a_complete_value() {
        for line in [
            "   # - uses: actions/checkout@v4",
            "   - # uses: actions/checkout@v4",
            "   - run: echo uses: actions/checkout@v4",
            "   other-uses: actions/checkout@v4",
            "   -uses: actions/checkout@v4",
            "   uses:actions/checkout@v4",
            "   uses: 'actions/checkout@v4",
            "   uses: \"actions/checkout@v4\" extra # v4",
            "   uses: actions/checkout@v4# v4",
        ] {
            assert!(split(line).is_none(), "{line}");
        }
    }

    #[test]
    fn inline_edits_keep_quoted_hashes_and_the_outer_comment() {
        let line =
            r#"  - { name: 'Release #3', uses: "org/tool@v1", with: { id: 2 } }  #  v1 keep #4"#;
        let uses = split_source_line(line).unwrap();
        assert_eq!(uses.quote, QuoteStyle::Double);
        assert_eq!(uses.comment.as_deref(), Some("v1 keep #4"));
        assert_eq!(
            uses.replace_in(line, "org/tool@v2", Some("v2 keep #4")),
            line.replace("v1", "v2"),
        );
    }

    #[test]
    fn inline_edits_follow_the_step_field_not_matching_text() {
        let line = "  - { with: { uses: org/tool@v1 }, uses: org/tool@v1 }";
        let uses = split_source_line(line).unwrap();
        assert_eq!(
            uses.replace_in(line, "org/tool@v2", None),
            "  - { with: { uses: org/tool@v1 }, uses: org/tool@v2 }",
        );
        // An edit to an anchored value would also change every alias.
        assert!(split_source_line("  - { uses: &pin org/tool@v1, name: *pin }").is_none());
    }

    #[test]
    fn split_keeps_spacing_and_quoted_hashes() {
        let line = "  -   uses:  'owner/repo@ref#1'  #  tag  ";
        let parts = split(line).unwrap();
        assert_eq!(parts.head, "  -   uses:  ");
        assert_eq!(parts.value, "owner/repo@ref#1");
        assert_eq!(parts.comment.as_deref(), Some("tag"));
        assert_eq!(parts.quote, QuoteStyle::Single);
    }

    #[test]
    fn split_unquoted_with_comment() {
        let line = "        uses: actions/checkout@v4 # v4.2.0";
        let parts = split(line).unwrap();
        assert_eq!(parts.head, "        uses: ");
        assert_eq!(parts.value, "actions/checkout@v4");
        assert_eq!(parts.comment.as_deref(), Some("v4.2.0"));
        assert_eq!(parts.quote, QuoteStyle::None);
    }

    #[test]
    fn join_preserves_indent_and_comment() {
        let line = split("      - uses: actions/checkout@v4 # v4").unwrap();
        let rebuilt = join(&line, "actions/checkout@v4.2.0", Some("v4.2.0"));
        assert_eq!(rebuilt, "      - uses: actions/checkout@v4.2.0 # v4.2.0");
    }

    #[test]
    fn split_sha_with_tag_comment() {
        let line = "        uses: actions/checkout@aaaa # v6.0.3";
        let parts = split(line).unwrap();
        assert_eq!(parts.value, "actions/checkout@aaaa");
        assert_eq!(parts.comment.as_deref(), Some("v6.0.3"));
    }
}
