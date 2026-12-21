//! Message purge planning: select the messages in a channel that match a
//! filter so the caller can hide them with a moderation label.

use crate::colibri::ChannelMessage;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    /// Only messages written by this DID.
    pub author: Option<String>,
    /// Only messages containing a link.
    pub links_only: bool,
}

impl Filter {
    pub fn matches(&self, message: &ChannelMessage) -> bool {
        if self
            .author
            .as_deref()
            .is_some_and(|author| author != message.author)
        {
            return false;
        }
        if self.links_only && !message.has_link {
            return false;
        }
        true
    }
}

/// The messages that match `filter`, in the order they were given.
pub fn select<'a>(messages: &'a [ChannelMessage], filter: &Filter) -> Vec<&'a ChannelMessage> {
    messages
        .iter()
        .filter(|message| filter.matches(message))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(rkey: &str, author: &str, has_link: bool) -> ChannelMessage {
        ChannelMessage {
            uri: format!(
                "at:space/did:plc:s/social.colibri.beta.channel.text/3n4c/{author}/social.colibri.beta.message/{rkey}"
            ),
            rkey: rkey.into(),
            author: author.into(),
            text: if has_link { "see https://example.test" } else { "hello" }.into(),
            created_at: "2026-12-19T20:00:00Z".into(),
            has_link,
        }
    }

    #[test]
    fn an_empty_filter_matches_every_message() {
        let messages = vec![
            message("3n4a", "did:plc:a", true),
            message("3n4b", "did:plc:b", false),
        ];
        assert_eq!(select(&messages, &Filter::default()).len(), 2);
    }

    #[test]
    fn filters_by_author_links_or_both() {
        let messages = vec![
            message("3n4a", "did:plc:a", true),
            message("3n4b", "did:plc:a", false),
            message("3n4c", "did:plc:b", true),
        ];
        let by_author = Filter {
            author: Some("did:plc:a".into()),
            links_only: false,
        };
        let keys: Vec<&str> = select(&messages, &by_author)
            .iter()
            .map(|m| m.rkey.as_str())
            .collect();
        assert_eq!(keys, vec!["3n4a", "3n4b"]);

        let links = Filter {
            author: None,
            links_only: true,
        };
        let keys: Vec<&str> = select(&messages, &links)
            .iter()
            .map(|m| m.rkey.as_str())
            .collect();
        assert_eq!(keys, vec!["3n4a", "3n4c"]);

        let both = Filter {
            author: Some("did:plc:a".into()),
            links_only: true,
        };
        let keys: Vec<&str> = select(&messages, &both)
            .iter()
            .map(|m| m.rkey.as_str())
            .collect();
        assert_eq!(keys, vec!["3n4a"]);

        let none = Filter {
            author: Some("did:plc:missing".into()),
            links_only: false,
        };
        assert!(select(&messages, &none).is_empty());
    }
}
