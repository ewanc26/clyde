//! Optional Markdown-like formatting for custom command and trigger replies,
//! emitted as Colibri rich-text facets (`social.colibri.beta.richtext.facet`).
//!
//! Supported blocks: `# `, `## `, `### ` headings, `> ` quotes, `- ` / `* `
//! bullet lists, `1. ` ordered list items, and triple-backtick fenced code.
//! Supported inline spans: `**bold**`, `*italic*`, `` `code` ``,
//! `~~strikethrough~~`, `||spoiler||` and `[label](https://...)` links.
//! Unrecognised or unclosed markers stay in the text unchanged.

use serde_json::{json, Value};
use std::collections::BTreeMap;

const FACET_BASE: &str = "social.colibri.beta.richtext.facet";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Feature {
    Bold,
    Italic,
    Strikethrough,
    Code,
    CodeBlock { lang: Option<String> },
    Quote,
    Heading(u8),
    List { ordered: bool, indent: u8 },
    Spoiler,
    Link(String),
}

impl Feature {
    fn to_json(&self) -> Value {
        match self {
            Self::Bold => json!({ "$type": format!("{FACET_BASE}#bold") }),
            Self::Italic => json!({ "$type": format!("{FACET_BASE}#italic") }),
            Self::Strikethrough => json!({ "$type": format!("{FACET_BASE}#strikethrough") }),
            Self::Code => json!({ "$type": format!("{FACET_BASE}#code") }),
            Self::CodeBlock { lang } => {
                let mut value = json!({ "$type": format!("{FACET_BASE}#codeblock") });
                if let Some(lang) = lang.as_deref().filter(|l| !l.is_empty()) {
                    value["lang"] = json!(lang);
                }
                value
            }
            Self::Quote => json!({ "$type": format!("{FACET_BASE}#quote") }),
            Self::Heading(level) => {
                json!({ "$type": format!("{FACET_BASE}#heading"), "level": (*level).clamp(1, 3) })
            }
            Self::List { ordered, indent } => {
                json!({ "$type": format!("{FACET_BASE}#list"), "ordered": ordered, "indent": (*indent).clamp(0, 10) })
            }
            Self::Spoiler => json!({ "$type": format!("{FACET_BASE}#spoiler") }),
            Self::Link(uri) => json!({ "$type": format!("{FACET_BASE}#link"), "uri": uri }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facet {
    /// Byte offset into [`RichText::text`], inclusive.
    pub start: usize,
    /// Byte offset into [`RichText::text`], exclusive.
    pub end: usize,
    pub features: Vec<Feature>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RichText {
    pub text: String,
    pub facets: Vec<Facet>,
}

impl RichText {
    /// The facets in the JSON shape a Colibri message record takes.
    pub fn facets_json(&self) -> Vec<Value> {
        self.facets
            .iter()
            .map(|facet| {
                json!({
                    "index": { "byteStart": facet.start, "byteEnd": facet.end },
                    "features": facet.features.iter().map(Feature::to_json).collect::<Vec<_>>(),
                })
            })
            .collect()
    }
}

struct Span {
    start: usize,
    end: usize,
    feature: Feature,
}

/// Parses simple Markdown-like markup into plain text plus Colibri facets.
/// With no recognised markers the text is returned unchanged.
pub fn parse(markdown: &str) -> RichText {
    let lines: Vec<&str> = markdown.split('\n').collect();
    let mut out = String::new();
    let mut spans: Vec<Span> = Vec::new();
    let mut first_line = true;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();
        if let Some(fence) = trimmed.strip_prefix("```") {
            let lang: Option<String> = {
                let word = fence.split_whitespace().next().unwrap_or("");
                if word.is_empty() {
                    None
                } else {
                    Some(word.chars().take(32).collect())
                }
            };
            let mut code_lines: Vec<&str> = Vec::new();
            i += 1;
            while i < lines.len() {
                if lines[i].trim_start().starts_with("```") {
                    i += 1;
                    break;
                }
                code_lines.push(lines[i]);
                i += 1;
            }
            push_break(&mut out, &mut first_line);
            let start = out.len();
            let content = code_lines.join("\n");
            out.push_str(&content);
            if !content.is_empty() {
                spans.push(Span {
                    start,
                    end: out.len(),
                    feature: Feature::CodeBlock { lang },
                });
            }
            continue;
        }
        push_break(&mut out, &mut first_line);
        let (content, block) = strip_block_prefix(line);
        let start = out.len();
        parse_inline(content, &mut out, &mut spans, 0);
        let end = out.len();
        if let Some(feature) = block {
            if end > start {
                spans.push(Span {
                    start,
                    end,
                    feature,
                });
            }
        }
        i += 1;
    }
    RichText {
        text: out,
        facets: group_spans(spans),
    }
}

fn push_break(out: &mut String, first_line: &mut bool) {
    if !*first_line {
        out.push('\n');
    }
    *first_line = false;
}

fn strip_block_prefix(line: &str) -> (&str, Option<Feature>) {
    let trimmed = line.trim_start();
    let leading = &line[..line.len() - trimmed.len()];
    let indent = ((leading.chars().filter(|c| *c == ' ').count() / 2) as u8).min(10);
    if let Some(rest) = trimmed.strip_prefix("### ") {
        return (rest, Some(Feature::Heading(3)));
    }
    if let Some(rest) = trimmed.strip_prefix("## ") {
        return (rest, Some(Feature::Heading(2)));
    }
    if let Some(rest) = trimmed.strip_prefix("# ") {
        return (rest, Some(Feature::Heading(1)));
    }
    if let Some(rest) = trimmed.strip_prefix("> ") {
        return (rest, Some(Feature::Quote));
    }
    if trimmed == ">" {
        return ("", Some(Feature::Quote));
    }
    if let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
    {
        return (
            rest,
            Some(Feature::List {
                ordered: false,
                indent,
            }),
        );
    }
    if let Some((number, rest)) = trimmed.split_once(". ") {
        if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) {
            return (
                rest,
                Some(Feature::List {
                    ordered: true,
                    indent,
                }),
            );
        }
    }
    (line, None)
}

fn parse_inline(s: &str, out: &mut String, spans: &mut Vec<Span>, depth: usize) {
    if depth > 8 {
        out.push_str(s);
        return;
    }
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        if let Some(escaped) = rest.strip_prefix('\\') {
            if let Some(ch) = escaped.chars().next() {
                out.push(ch);
                i += 1 + ch.len_utf8();
                continue;
            }
        }
        if let Some(stripped) = rest.strip_prefix("**") {
            if let Some(end) = stripped.find("**") {
                let inner = &stripped[..end];
                if !inner.is_empty() {
                    let start = out.len();
                    parse_inline(inner, out, spans, depth + 1);
                    let finish = out.len();
                    if finish > start {
                        spans.push(Span {
                            start,
                            end: finish,
                            feature: Feature::Bold,
                        });
                    }
                    i += 2 + end + 2;
                    continue;
                }
            }
            // An unmatched `**` is literal; consume both so the second star is
            // not mistaken for an italic opener.
            out.push_str("**");
            i += 2;
            continue;
        }
        if let Some(stripped) = rest.strip_prefix('*') {
            if let Some(end) = stripped.find('*') {
                let inner = &stripped[..end];
                if !inner.is_empty() {
                    let start = out.len();
                    parse_inline(inner, out, spans, depth + 1);
                    let finish = out.len();
                    if finish > start {
                        spans.push(Span {
                            start,
                            end: finish,
                            feature: Feature::Italic,
                        });
                    }
                    i += 1 + end + 1;
                    continue;
                }
            }
        }
        if let Some(stripped) = rest.strip_prefix('`') {
            if let Some(end) = stripped.find('`') {
                let inner = &stripped[..end];
                if !inner.is_empty() {
                    let start = out.len();
                    out.push_str(inner);
                    spans.push(Span {
                        start,
                        end: out.len(),
                        feature: Feature::Code,
                    });
                    i += 1 + end + 1;
                    continue;
                }
            }
        }
        if let Some(stripped) = rest.strip_prefix("~~") {
            if let Some(end) = stripped.find("~~") {
                let inner = &stripped[..end];
                if !inner.is_empty() {
                    let start = out.len();
                    parse_inline(inner, out, spans, depth + 1);
                    let finish = out.len();
                    if finish > start {
                        spans.push(Span {
                            start,
                            end: finish,
                            feature: Feature::Strikethrough,
                        });
                    }
                    i += 2 + end + 2;
                    continue;
                }
            }
        }
        if let Some(stripped) = rest.strip_prefix("||") {
            if let Some(end) = stripped.find("||") {
                let inner = &stripped[..end];
                if !inner.is_empty() {
                    let start = out.len();
                    parse_inline(inner, out, spans, depth + 1);
                    let finish = out.len();
                    if finish > start {
                        spans.push(Span {
                            start,
                            end: finish,
                            feature: Feature::Spoiler,
                        });
                    }
                    i += 2 + end + 2;
                    continue;
                }
            }
        }
        if rest.starts_with('[') {
            if let Some(mid) = rest.find("](") {
                let label = &rest[1..mid];
                let after = &rest[mid + 2..];
                if let Some(end) = after.find(')') {
                    let url = &after[..end];
                    if !label.is_empty()
                        && (url.starts_with("http://") || url.starts_with("https://"))
                    {
                        let start = out.len();
                        parse_inline(label, out, spans, depth + 1);
                        let finish = out.len();
                        if finish > start {
                            spans.push(Span {
                                start,
                                end: finish,
                                feature: Feature::Link(url.to_string()),
                            });
                        }
                        i += mid + 3 + end;
                        continue;
                    }
                }
            }
        }
        let ch = rest.chars().next().expect("non-empty rest");
        out.push(ch);
        i += ch.len_utf8();
    }
}

fn group_spans(spans: Vec<Span>) -> Vec<Facet> {
    let mut grouped: BTreeMap<(usize, usize), Vec<Feature>> = BTreeMap::new();
    for span in spans {
        if span.start < span.end {
            grouped
                .entry((span.start, span.end))
                .or_default()
                .push(span.feature);
        }
    }
    grouped
        .into_iter()
        .map(|((start, end), features)| Facet {
            start,
            end,
            features,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_unchanged_without_facets() {
        let rich = parse("Hello there\nSecond line");
        assert_eq!(rich.text, "Hello there\nSecond line");
        assert!(rich.facets.is_empty());
    }

    #[test]
    fn headings_quotes_and_lists_become_block_facets() {
        let rich = parse("# Title\n> quoted\n- one\n* two\n  - nested\n1. first\n**bold**");
        assert_eq!(rich.text, "Title\nquoted\none\ntwo\nnested\nfirst\nbold");
        let json = rich.facets_json();
        assert_eq!(
            json[0],
            json!({
                "index": { "byteStart": 0, "byteEnd": 5 },
                "features": [{ "$type": "social.colibri.beta.richtext.facet#heading", "level": 1 }]
            })
        );
        let quote = json
            .iter()
            .find(|f| f["features"][0]["$type"] == "social.colibri.beta.richtext.facet#quote")
            .unwrap();
        assert_eq!(quote["index"]["byteStart"], 6);
        assert_eq!(quote["index"]["byteEnd"], 12);
        let nested = json.iter().find(|f| f["index"]["byteStart"] == 21).unwrap();
        assert_eq!(nested["features"][0]["indent"], 1);
        assert_eq!(nested["features"][0]["ordered"], false);
        let ordered = json
            .iter()
            .find(|f| {
                f["features"][0]["$type"] == "social.colibri.beta.richtext.facet#list"
                    && f["features"][0]["ordered"] == true
            })
            .unwrap();
        assert_eq!(ordered["index"]["byteStart"], 28);
        assert_eq!(ordered["features"][0]["indent"], 0);
        let bold = json
            .iter()
            .find(|f| f["features"][0]["$type"] == "social.colibri.beta.richtext.facet#bold")
            .unwrap();
        assert_eq!(bold["index"]["byteStart"], 34);
        assert_eq!(bold["index"]["byteEnd"], 38);
    }

    #[test]
    fn inline_markers_are_stripped_and_use_byte_offsets() {
        let rich =
            parse("*italic* **bold** `code` ~~gone~~ ||secret|| [site](https://example.test)");
        assert_eq!(rich.text, "italic bold code gone secret site");
        let json = rich.facets_json();
        let find = |kind: &str| {
            json.iter()
                .find(|f| {
                    f["features"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|x| x["$type"] == format!("{FACET_BASE}#{kind}"))
                })
                .unwrap()
        };
        let italic = find("italic");
        assert_eq!(
            (
                italic["index"]["byteStart"].as_u64(),
                italic["index"]["byteEnd"].as_u64()
            ),
            (Some(0), Some(6))
        );
        let code = find("code");
        assert_eq!(
            (
                code["index"]["byteStart"].as_u64(),
                code["index"]["byteEnd"].as_u64()
            ),
            (Some(12), Some(16))
        );
        let link = find("link");
        assert_eq!(link["features"][0]["uri"], "https://example.test");
        assert_eq!(
            (
                link["index"]["byteStart"].as_u64(),
                link["index"]["byteEnd"].as_u64()
            ),
            (Some(29), Some(33))
        );
    }

    #[test]
    fn unicode_offsets_are_measured_in_bytes() {
        let rich = parse("**héllo**");
        assert_eq!(rich.text, "héllo");
        assert_eq!(rich.facets[0].start, 0);
        assert_eq!(rich.facets[0].end, 6);
    }

    #[test]
    fn code_blocks_strip_fences_and_keep_language() {
        let rich = parse("before\n```rust\nfn main() {}\n```\nafter");
        assert_eq!(rich.text, "before\nfn main() {}\nafter");
        let block = rich
            .facets
            .iter()
            .find(|f| matches!(f.features[0], Feature::CodeBlock { .. }))
            .unwrap();
        assert_eq!(block.start, 7);
        assert_eq!(block.end, 19);
        assert_eq!(
            block.features,
            vec![Feature::CodeBlock {
                lang: Some("rust".into())
            }]
        );
    }

    #[test]
    fn unknown_or_unclosed_markers_stay_literal() {
        let rich = parse("**unclosed and [link](ftp://nope) and *star");
        assert_eq!(rich.text, "**unclosed and [link](ftp://nope) and *star");
        assert!(rich.facets.is_empty());
    }
}
