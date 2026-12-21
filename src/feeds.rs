//! External feeds: RSS/Atom parsing and announcement formatting, plus the
//! persisted dedupe state used by both RSS polling (`clyde run`) and Bluesky
//! account post announcements (`clyde jetstream`).

use crate::settings::Feed as FeedSubscription;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Maximum entries read from one feed response.
pub const MAX_ENTRIES: usize = 200;
/// Maximum seen item IDs remembered per feed subscription.
pub const SEEN_CAPACITY: usize = 500;
/// Maximum summary characters included in an announcement.
const SUMMARY_LIMIT: usize = 280;
/// Maximum Bluesky post characters included in an announcement.
const POST_LIMIT: usize = 500;

/// One item parsed from an RSS `<item>` or Atom `<entry>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Stable identifier used to avoid posting the same item twice.
    pub id: String,
    pub title: Option<String>,
    pub link: Option<String>,
    pub summary: Option<String>,
    pub published: Option<String>,
}

/// A parsed RSS or Atom document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedFeed {
    pub title: Option<String>,
    pub entries: Vec<Entry>,
}

struct OpenTag<'a> {
    attrs: &'a str,
    inner_start: usize,
    self_closing: bool,
}

/// Finds the next opening tag with the given local name (ignoring any XML
/// namespace prefix), skipping comments, CDATA sections, processing
/// instructions and closing tags.
fn find_open_tag<'a>(xml: &'a str, from: usize, local: &str) -> Option<OpenTag<'a>> {
    let bytes = xml.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        let rel = xml[i..].find('<')?;
        let lt = i + rel;
        let rest = &xml[lt..];
        if rest.starts_with("<!--") {
            let end = rest.find("-->")?;
            i = lt + end + 3;
            continue;
        }
        if rest.starts_with("<![CDATA[") {
            let end = rest.find("]]>")?;
            i = lt + end + 3;
            continue;
        }
        if rest.starts_with("<?") || rest.starts_with("<!") || rest.starts_with("</") {
            let end = rest.find('>')?;
            i = lt + end + 1;
            continue;
        }
        let name_start = lt + 1;
        let mut name_end = name_start;
        while name_end < bytes.len()
            && (bytes[name_end].is_ascii_alphanumeric()
                || matches!(bytes[name_end], b':' | b'_' | b'-' | b'.'))
        {
            name_end += 1;
        }
        if name_end == name_start {
            i = lt + 1;
            continue;
        }
        let name = &xml[name_start..name_end];
        let local_name = name.rsplit(':').next().unwrap_or(name);
        let gt_rel = xml[name_end..].find('>')?;
        let gt = name_end + gt_rel;
        let attrs = &xml[name_end..gt];
        let self_closing = attrs.trim_end().ends_with('/');
        if local_name.eq_ignore_ascii_case(local) {
            return Some(OpenTag {
                attrs,
                inner_start: gt + 1,
                self_closing,
            });
        }
        i = gt + 1;
    }
    None
}

/// Finds the closing tag matching `local` at or after `from`, returning the
/// start of the closing tag and the byte index just past it.
fn find_close_tag(xml: &str, from: usize, local: &str) -> Option<(usize, usize)> {
    let mut i = from;
    while i < xml.len() {
        let rel = xml[i..].find("</")?;
        let lt = i + rel;
        let rest = &xml[lt + 2..];
        let name_len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-' | '.')))
            .unwrap_or(rest.len());
        let candidate = &rest[..name_len];
        let gt_rel = rest.find('>')?;
        let after = lt + 2 + gt_rel + 1;
        if candidate == local || candidate.rsplit(':').next() == Some(local) {
            return Some((lt, after));
        }
        i = after;
    }
    None
}

fn blocks<'a>(xml: &'a str, local: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut pos = 0;
    while out.len() < MAX_ENTRIES {
        let Some(tag) = find_open_tag(xml, pos, local) else {
            break;
        };
        if tag.self_closing {
            pos = tag.inner_start;
            continue;
        }
        let Some((close_start, after)) = find_close_tag(xml, tag.inner_start, local) else {
            break;
        };
        out.push(&xml[tag.inner_start..close_start]);
        pos = after;
    }
    out
}

fn unescape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let entity_rest = &rest[pos..];
        let Some(end) = entity_rest.find(';').filter(|end| *end <= 12) else {
            out.push('&');
            rest = &rest[pos + 1..];
            continue;
        };
        let entity = &entity_rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &entity_rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &entity_rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Unwraps CDATA sections and unescapes XML entities outside them.
fn decode_xml_content(raw: &str) -> String {
    let mut out = String::new();
    let mut rest = raw;
    loop {
        let Some(start) = rest.find("<![CDATA[") else {
            out.push_str(&unescape_xml(rest));
            break;
        };
        out.push_str(&unescape_xml(&rest[..start]));
        let after = &rest[start + 9..];
        let Some(end) = after.find("]]>") else {
            out.push_str(&unescape_xml(&rest[start..]));
            break;
        };
        out.push_str(&after[..end]);
        rest = &after[end + 3..];
    }
    out
}

/// Removes HTML tags while leaving a non-tag `<` (such as `1 < 2`) alone.
fn strip_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '<' {
            let mut lookahead = chars.clone();
            let starts_tag = lookahead
                .peek()
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == '/' || *c == '!');
            if starts_tag {
                let mut closed = false;
                for next in chars.by_ref() {
                    if next == '>' {
                        closed = true;
                        break;
                    }
                }
                out.push(' ');
                if !closed {
                    break;
                }
                continue;
            }
        }
        out.push(ch);
    }
    out
}

fn clean_text(raw: &str) -> String {
    let decoded = decode_xml_content(raw);
    let stripped = strip_html(&decoded);
    let unescaped = unescape_xml(&stripped);
    unescaped.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn attr(attrs: &str, key: &str) -> Option<String> {
    let mut rest = attrs;
    loop {
        let idx = rest.find(key)?;
        let before_ok = idx == 0 || rest[..idx].chars().last().is_some_and(char::is_whitespace);
        let after_idx = idx + key.len();
        let after = &rest[after_idx..];
        let ws = after.trim_start();
        if before_ok && ws.starts_with('=') {
            let mut value_rest = ws[1..].trim_start();
            let quote = value_rest.chars().next()?;
            if quote == '"' || quote == '\'' {
                value_rest = &value_rest[1..];
                let end = value_rest.find(quote)?;
                return Some(unescape_xml(&value_rest[..end]));
            }
            let end = value_rest
                .find(|c: char| c.is_whitespace() || c == '/')
                .unwrap_or(value_rest.len());
            return Some(unescape_xml(&value_rest[..end]));
        }
        rest = &rest[after_idx..];
    }
}

fn child_text(block: &str, local: &str) -> Option<String> {
    let tag = find_open_tag(block, 0, local)?;
    if tag.self_closing {
        return None;
    }
    let (close_start, _) = find_close_tag(block, tag.inner_start, local)?;
    let text = clean_text(&block[tag.inner_start..close_start]);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// Reads the first link in a block: Atom `href` attributes (preferring
/// `rel="alternate"`) and RSS `<link>text</link>` elements.
fn entry_link(block: &str) -> Option<String> {
    let mut fallback = None;
    let mut pos = 0;
    while let Some(tag) = find_open_tag(block, pos, "link") {
        let rel = attr(tag.attrs, "rel")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let (value, next_pos) = if let Some(href) = attr(tag.attrs, "href") {
            let trimmed = href.trim().to_string();
            ((!trimmed.is_empty()).then_some(trimmed), tag.inner_start)
        } else if tag.self_closing {
            (None, tag.inner_start)
        } else if let Some((close_start, after)) = find_close_tag(block, tag.inner_start, "link") {
            let text = clean_text(&block[tag.inner_start..close_start]);
            ((!text.is_empty()).then_some(text), after)
        } else {
            (None, block.len())
        };
        if let Some(value) = value {
            if rel.is_empty() || rel == "alternate" {
                return Some(value);
            }
            if fallback.is_none() && rel != "self" && rel != "enclosure" {
                fallback = Some(value);
            }
        }
        pos = next_pos;
    }
    fallback
}

/// Parses an RSS 2.0 or Atom document into entries. XML parsing is deliberately
/// small: it covers the elements feeds use and leaves HTML inside descriptions
/// as plain text.
pub fn parse_feed(xml: &str) -> Result<ParsedFeed> {
    let xml = xml.strip_prefix('\u{feff}').unwrap_or(xml).trim();
    if xml.is_empty() {
        bail!("feed is empty");
    }
    let lower = xml.to_ascii_lowercase();
    if !lower.contains("<rss") && !lower.contains("<feed") && !lower.contains("<rdf") {
        bail!("not an RSS or Atom feed");
    }
    let items = blocks(xml, "item");
    let raw_entries = if !items.is_empty() {
        items
    } else {
        blocks(xml, "entry")
    };
    let mut entries = Vec::new();
    for raw in raw_entries {
        let title = child_text(raw, "title");
        let link = entry_link(raw);
        let published = child_text(raw, "pubDate")
            .or_else(|| child_text(raw, "published"))
            .or_else(|| child_text(raw, "updated"));
        let summary = child_text(raw, "description")
            .or_else(|| child_text(raw, "summary"))
            .or_else(|| child_text(raw, "content"));
        let id = child_text(raw, "guid")
            .or_else(|| child_text(raw, "id"))
            .or_else(|| link.clone())
            .or_else(|| match (&title, &published) {
                (Some(title), published) => {
                    Some(format!("{title}|{}", published.as_deref().unwrap_or("")))
                }
                _ => None,
            });
        let Some(id) = id else { continue };
        entries.push(Entry {
            id,
            title,
            link,
            summary,
            published,
        });
        if entries.len() >= MAX_ENTRIES {
            break;
        }
    }
    Ok(ParsedFeed {
        title: child_text(xml, "title"),
        entries,
    })
}

/// A stable announcement header from a subscription's optional mention and role.
pub fn mention_prefix(feed: &FeedSubscription) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(mention) = feed
        .mention
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        parts.push(mention.to_string());
    }
    if let Some(role) = feed
        .role
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
    {
        parts.push(format!("@{role}"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

pub fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Formats one RSS/Atom item for a channel.
pub fn format_entry(entry: &Entry, mention: Option<&str>) -> String {
    let mut lines = Vec::new();
    if let Some(mention) = mention.map(str::trim).filter(|m| !m.is_empty()) {
        lines.push(mention.to_string());
    }
    let title = entry
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("New feed item");
    lines.push(format!("📰 {title}"));
    if let Some(link) = entry
        .link
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
    {
        lines.push(link.to_string());
    }
    if let Some(summary) = entry
        .summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        lines.push(truncate_chars(summary, SUMMARY_LIMIT));
    }
    lines.join("\n")
}

/// Formats one Bluesky account post for a channel.
pub fn format_bluesky_post(did: &str, rkey: &str, text: &str, mention: Option<&str>) -> String {
    let mut lines = Vec::new();
    if let Some(mention) = mention.map(str::trim).filter(|m| !m.is_empty()) {
        lines.push(mention.to_string());
    }
    let body = text.trim();
    let body = if body.is_empty() {
        "New post".to_string()
    } else {
        truncate_chars(body, POST_LIMIT)
    };
    lines.push(format!("🦋 {body}"));
    lines.push(format!("https://bsky.app/profile/{did}/post/{rkey}"));
    lines.join("\n")
}

/// Persisted dedupe state for one feed subscription in one space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub space: String,
    pub name: String,
    /// Entry IDs already handled, oldest first.
    #[serde(default)]
    pub seen: Vec<String>,
}

/// Persisted map of feed dedupe state.
#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    entries: Vec<State>,
}

impl Store {
    /// Loads the state file; a missing or empty file is an empty store.
    pub fn load(path: &Path) -> Result<Self> {
        let entries = match std::fs::read_to_string(path) {
            Ok(text) if !text.trim().is_empty() => serde_json::from_str(&text)
                .with_context(|| format!("could not parse feed state file {}", path.display()))?,
            Ok(_) => Vec::new(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).with_context(|| format!("could not read {}", path.display())),
        };
        Ok(Self {
            path: path.to_path_buf(),
            entries,
        })
    }

    pub fn all(&self) -> &[State] {
        &self.entries
    }

    pub fn get(&self, space: &str, name: &str) -> Option<&State> {
        self.entries
            .iter()
            .find(|e| e.space == space && e.name == name)
    }

    pub fn is_seen(&self, space: &str, name: &str, id: &str) -> bool {
        self.get(space, name)
            .is_some_and(|state| state.seen.iter().any(|seen| seen == id))
    }

    /// Drops state for feed subscriptions that no longer exist in the space.
    /// Existing subscriptions keep their seen IDs. Writes only when `persist`
    /// is true (dry runs pass false).
    pub fn sync(&mut self, space: &str, feeds: &[FeedSubscription], persist: bool) -> Result<()> {
        let names: HashSet<&str> = feeds.iter().map(|f| f.name.as_str()).collect();
        let before = self.entries.len();
        self.entries
            .retain(|e| e.space != space || names.contains(e.name.as_str()));
        if self.entries.len() != before && persist {
            self.save()?;
        }
        Ok(())
    }

    /// Marks all IDs as seen without posting, used to seed a new subscription
    /// so existing feed items are not announced in a burst.
    pub fn seed(&mut self, space: &str, name: &str, ids: &[String], persist: bool) -> Result<()> {
        let entry = self.ensure(space, name);
        for id in ids {
            let id = id.trim();
            if id.is_empty() || entry.seen.iter().any(|seen| seen == id) {
                continue;
            }
            entry.seen.push(id.to_string());
        }
        trim_seen(&mut entry.seen);
        if persist {
            self.save()?;
        }
        Ok(())
    }

    /// Records one handled item. Returns `false` when the ID was already
    /// recorded. `persist` is false for dry runs so no state file is written.
    pub fn mark_seen(&mut self, space: &str, name: &str, id: &str, persist: bool) -> Result<bool> {
        let id = id.trim();
        if id.is_empty() {
            bail!("feed item id is empty");
        }
        let entry = self.ensure(space, name);
        if entry.seen.iter().any(|seen| seen == id) {
            return Ok(false);
        }
        entry.seen.push(id.to_string());
        trim_seen(&mut entry.seen);
        if persist {
            self.save()?;
        }
        Ok(true)
    }

    fn ensure(&mut self, space: &str, name: &str) -> &mut State {
        if let Some(idx) = self
            .entries
            .iter()
            .position(|e| e.space == space && e.name == name)
        {
            return &mut self.entries[idx];
        }
        self.entries.push(State {
            space: space.to_string(),
            name: name.to_string(),
            seen: Vec::new(),
        });
        self.entries.last_mut().expect("just pushed")
    }

    fn save(&self) -> Result<()> {
        if self.path.as_os_str().is_empty() {
            bail!("feed state path is empty");
        }
        let text = serde_json::to_string_pretty(&self.entries)?;
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, text).with_context(|| format!("could not write {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("could not replace {}", self.path.display()))?;
        Ok(())
    }
}

fn trim_seen(seen: &mut Vec<String>) {
    if seen.len() > SEEN_CAPACITY {
        let drop = seen.len() - SEEN_CAPACITY;
        seen.drain(0..drop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Feed as FeedSubscription, FeedKind};

    const CHANNEL: &str = "at:space/did:plc:s/social.colibri.beta.channel.text/3n4general";

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clyde-feeds-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("feeds.json")
    }

    fn subscription(name: &str) -> FeedSubscription {
        FeedSubscription {
            name: name.into(),
            kind: FeedKind::Rss,
            source: "https://example.test/feed.xml".into(),
            channel: CHANNEL.into(),
            mention: None,
            role: None,
            enabled: true,
        }
    }

    #[test]
    fn parses_rss_items_with_entities_cdata_and_guid_fallback() {
        let xml = r#"<?xml version="1.0"?>
<rss version="2.0"><channel>
  <title>Example &amp; Friends</title>
  <link>https://example.test/</link>
  <item>
    <title>First &amp; best</title>
    <link>https://example.test/1</link>
    <guid isPermaLink="false">post-1</guid>
    <pubDate>Mon, 01 Dec 2025 10:00:00 GMT</pubDate>
    <description><![CDATA[<p>Hello <b>world</b> &amp; friends</p>]]></description>
  </item>
  <item>
    <title>Second</title>
    <link>https://example.test/2</link>
    <pubDate>Tue, 02 Dec 2025 10:00:00 GMT</pubDate>
    <description>Plain summary</description>
  </item>
</channel></rss>"#;
        let feed = parse_feed(xml).unwrap();
        assert_eq!(feed.title.as_deref(), Some("Example & Friends"));
        assert_eq!(feed.entries.len(), 2);
        assert_eq!(feed.entries[0].id, "post-1");
        assert_eq!(feed.entries[0].title.as_deref(), Some("First & best"));
        assert_eq!(
            feed.entries[0].link.as_deref(),
            Some("https://example.test/1")
        );
        assert_eq!(
            feed.entries[0].summary.as_deref(),
            Some("Hello world & friends")
        );
        assert_eq!(
            feed.entries[0].published.as_deref(),
            Some("Mon, 01 Dec 2025 10:00:00 GMT")
        );
        assert_eq!(feed.entries[1].id, "https://example.test/2");
        assert_eq!(feed.entries[1].summary.as_deref(), Some("Plain summary"));
    }

    #[test]
    fn parses_atom_entries_and_prefers_alternate_links() {
        let xml = r#"<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Atom Example</title>
  <entry>
    <id>tag:example.test,2025:1</id>
    <title>Atom post</title>
    <link rel="self" href="https://example.test/self"/>
    <link rel="alternate" href="https://example.test/atom-1"/>
    <updated>2025-12-02T10:00:00Z</updated>
    <summary>Atom summary &lt;3 &amp; more</summary>
  </entry>
</feed>"#;
        let feed = parse_feed(xml).unwrap();
        assert_eq!(feed.title.as_deref(), Some("Atom Example"));
        assert_eq!(feed.entries.len(), 1);
        let entry = &feed.entries[0];
        assert_eq!(entry.id, "tag:example.test,2025:1");
        assert_eq!(entry.title.as_deref(), Some("Atom post"));
        assert_eq!(entry.link.as_deref(), Some("https://example.test/atom-1"));
        assert_eq!(entry.summary.as_deref(), Some("Atom summary <3 & more"));
        assert_eq!(entry.published.as_deref(), Some("2025-12-02T10:00:00Z"));
    }

    #[test]
    fn non_feed_input_is_rejected_and_empty_feeds_parse_with_no_entries() {
        assert!(parse_feed("not xml at all").is_err());
        assert!(parse_feed("").is_err());
        let empty = parse_feed("<rss><channel><title>Empty</title></channel></rss>").unwrap();
        assert_eq!(empty.title.as_deref(), Some("Empty"));
        assert!(empty.entries.is_empty());
    }

    #[test]
    fn announcement_formatting_includes_mentions_links_and_truncated_summaries() {
        let entry = Entry {
            id: "1".into(),
            title: Some("Release notes".into()),
            link: Some("https://example.test/release".into()),
            summary: Some("word ".repeat(100)),
            published: None,
        };
        let text = format_entry(&entry, Some("@updates"));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "@updates");
        assert_eq!(lines[1], "📰 Release notes");
        assert_eq!(lines[2], "https://example.test/release");
        assert!(lines[3].chars().count() <= SUMMARY_LIMIT);
        assert!(lines[3].ends_with('…'));

        let post = format_bluesky_post(
            "did:plc:alice",
            "3kpost",
            "Hello from Bluesky",
            Some("@team"),
        );
        assert_eq!(
            post,
            "@team\n🦋 Hello from Bluesky\nhttps://bsky.app/profile/did:plc:alice/post/3kpost"
        );
    }

    #[test]
    fn mention_prefix_combines_optional_mention_and_role() {
        let mut feed = subscription("news");
        assert_eq!(mention_prefix(&feed), None);
        feed.mention = Some(" @updates ".into());
        assert_eq!(mention_prefix(&feed).as_deref(), Some("@updates"));
        feed.role = Some("Supporter".into());
        assert_eq!(
            mention_prefix(&feed).as_deref(),
            Some("@updates @Supporter")
        );
        feed.mention = None;
        assert_eq!(mention_prefix(&feed).as_deref(), Some("@Supporter"));
    }

    #[test]
    fn store_seeds_records_and_reloads_duplicate_free_state() {
        let path = temp_path("store");
        let _ = std::fs::remove_file(&path);
        let mut store = Store::load(&path).unwrap();
        store
            .seed("did:plc:s", "news", &["a".into(), "b".into()], true)
            .unwrap();
        assert!(store.is_seen("did:plc:s", "news", "a"));
        assert!(!store.is_seen("did:plc:s", "news", "c"));
        assert!(store.mark_seen("did:plc:s", "news", "c", true).unwrap());
        assert!(!store.mark_seen("did:plc:s", "news", "c", true).unwrap());

        let mut loaded = Store::load(&path).unwrap();
        let state = loaded.get("did:plc:s", "news").unwrap();
        assert_eq!(state.seen, vec!["a".to_string(), "b".into(), "c".into()]);

        loaded.sync("did:plc:s", &[], true).unwrap();
        assert!(loaded.get("did:plc:s", "news").is_none());
        assert!(Store::load(&path).unwrap().all().is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn store_bounds_seen_ids_and_dry_runs_do_not_write_the_file() {
        let path = temp_path("bounded");
        let _ = std::fs::remove_file(&path);
        let mut store = Store::load(&path).unwrap();
        for i in 0..SEEN_CAPACITY + 2 {
            store
                .mark_seen("did:plc:s", "news", &format!("item-{i}"), true)
                .unwrap();
        }
        let state = store.get("did:plc:s", "news").unwrap();
        assert_eq!(state.seen.len(), SEEN_CAPACITY);
        assert!(!store.is_seen("did:plc:s", "news", "item-0"));
        assert!(store.is_seen("did:plc:s", "news", &format!("item-{}", SEEN_CAPACITY + 1)));

        let before = std::fs::read_to_string(&path).unwrap();
        assert!(store
            .mark_seen("did:plc:s", "news", "dry-run-item", false)
            .unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert!(store.is_seen("did:plc:s", "news", "dry-run-item"));
        let _ = std::fs::remove_file(&path);
    }
}
