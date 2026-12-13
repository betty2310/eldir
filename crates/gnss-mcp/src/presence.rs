//! Which agents are connected to the app now.
//!
//! An agent starts `ubloxide mcp` and keeps it while the agent runs. The
//! command tells the app who the agent is and holds one connection of the
//! link open ([`crate::link::Session`]). The app reports the agent as
//! connected until that connection closes, so it needs no timer to know
//! that an agent left.

use std::sync::Arc;

use serde_json::{Value, json};

/// The most characters of a name or a version that the app keeps.
const MAX_TEXT: usize = 40;

/// Who an agent says it is. The agent gives this text itself and nothing
/// checks it, so it is only for the user to read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentInfo {
    /// None when the agent gave no name.
    pub name: Option<String>,
    pub version: Option<String>,
}

impl AgentInfo {
    /// From the `clientInfo` of MCP, or from the line of the link. `title`
    /// is the name for a person; `name` stands in when there is none.
    pub fn from_json(info: &Value) -> Self {
        let text = |key: &str| clean(info[key].as_str()?);
        Self {
            name: text("title").or_else(|| text("name")),
            version: text("version"),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({"name": self.name, "version": self.version})
    }

    /// The name to show.
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or("An agent")
    }
}

/// `text` as one short line. It has no control characters and no
/// characters that change the direction of the text around it.
fn clean(text: &str) -> Option<String> {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
    };
    let text: String = text
        .trim()
        .chars()
        .filter(|c| !hidden(*c))
        .take(MAX_TEXT)
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// An agent came or went. `id` is the same in both events of one agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Presence {
    Joined { id: u64, agent: AgentInfo },
    Left { id: u64 },
}

/// Where the link reports each [`Presence`]. It runs on a thread of the
/// link, so it must only hand the event to the app.
pub type Watch = Arc<dyn Fn(Presence) + Send + Sync>;

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::AgentInfo;

    #[test]
    fn the_text_of_an_agent_becomes_one_short_line() {
        let info = AgentInfo::from_json(&json!({
            "name": "claude-code",
            "title": "  Claude\u{202E} Code\n\u{7}",
            "version": "9".repeat(60),
        }));
        assert_eq!(info.name.as_deref(), Some("Claude Code"));
        assert_eq!(info.version, Some("9".repeat(40)));

        // `name` stands in for a title that is empty after the cleaning.
        let info = AgentInfo::from_json(&json!({"name": "amp", "title": "\n"}));
        assert_eq!((info.label(), &info.version), ("amp", &None));
        assert_eq!(AgentInfo::from_json(&json!("amp")).label(), "An agent");
    }
}
