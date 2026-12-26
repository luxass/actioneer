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
