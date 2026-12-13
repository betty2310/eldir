//! Saves the panes and their tabs when the app quits, and brings them back
//! when the same receivers open again.
//!
//! A tab names its receiver by its source: the file path, the serial port,
//! or the TCP address. Thus reopening the 4 files of one session gives the
//! same panes. The same source can be open twice, so the second receiver
//! of a source takes the tabs of the second saved receiver of that source.

use std::collections::HashMap;

use gnss_link::SourceSpec;
use gpui_kit::{Entity, SharedString};
use serde_json::{Value, json};

use super::panes::{Axis, Panes, Saved};
use super::receiver::Receiver;
use super::tab::OpenTab;
use crate::panels::PanelId;

/// A saved tab: the place of its receiver in the saved list, and its panel.
type SavedTab = (usize, String);

pub struct SavedLayout {
    /// The source of each receiver that was open, in order.
    receivers: Vec<String>,
    tree: Saved<SavedTab>,
    /// The place of the focused pane, from the top left.
    focus: usize,
}

/// The name of a source that stays the same from one run to the next. A
/// file's replay speed is not part of it.
pub fn source_key(source: &SourceSpec) -> String {
    match source {
        SourceSpec::Serial { port, .. } => format!("serial:{port}"),
        SourceSpec::Tcp { address } => format!("tcp:{address}"),
        SourceSpec::File { path, .. } => {
            let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
            format!("file:{}", path.display())
        }
    }
}

fn panel_key(panel: &PanelId) -> String {
    match panel {
        PanelId::Message(name) => format!("message:{name}"),
        panel => panel.key().to_owned(),
    }
}

fn panel_from_key(key: &str) -> Option<PanelId> {
    match key.strip_prefix("message:") {
        Some(name) => Some(PanelId::Message(SharedString::from(name.to_owned()))),
        None => PanelId::from_key(key),
    }
}

/// For each open receiver, the place of the saved receiver it takes over:
/// the n-th open receiver of a source takes the n-th saved one.
fn match_receivers(saved: &[String], open: &[String]) -> Vec<Option<usize>> {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    open.iter()
        .map(|key| {
            let nth = seen.entry(key).or_default();
            let found = saved
                .iter()
                .enumerate()
                .filter(|(_, saved)| *saved == key)
                .nth(*nth)
                .map(|(ix, _)| ix);
            *nth += 1;
            found
        })
        .collect()
}

impl SavedLayout {
    /// The layout now. `open` is each open receiver with its source key.
    pub fn capture(panes: &Panes<OpenTab>, open: &[(Entity<Receiver>, String)]) -> Self {
        let (tree, focus) = panes.save(|tab| {
            let receiver = open
                .iter()
                .position(|(receiver, _)| *receiver == tab.receiver);
            (receiver.unwrap_or(usize::MAX), panel_key(&tab.panel))
        });
        Self {
            receivers: open.iter().map(|(_, key)| key.clone()).collect(),
            tree,
            focus,
        }
    }

    /// The saved panes with the tabs of the open receivers, or None when no
    /// saved tab belongs to one of them.
    pub fn restore(&self, open: &[(Entity<Receiver>, String)]) -> Option<Panes<OpenTab>> {
        let keys: Vec<String> = open.iter().map(|(_, key)| key.clone()).collect();
        let matched = match_receivers(&self.receivers, &keys);
        let receiver_of = |saved: usize| {
            let ix = matched.iter().position(|m| *m == Some(saved))?;
            Some(open[ix].0.clone())
        };
        let panes = Panes::restore(&self.tree, self.focus, |(receiver, panel)| {
            Some(OpenTab {
                receiver: receiver_of(*receiver)?,
                panel: panel_from_key(panel)?,
            })
        });
        panes.active_tab().is_some().then_some(panes)
    }

    pub fn to_json(&self) -> Value {
        json!({
            "receivers": self.receivers,
            "focus": self.focus,
            "tree": tree_to_json(&self.tree),
        })
    }

    /// None when the value is not a layout, such as from an older version.
    pub fn from_json(value: &Value) -> Option<Self> {
        let receivers = value
            .get("receivers")?
            .as_array()?
            .iter()
            .map(|key| Some(key.as_str()?.to_owned()))
            .collect::<Option<_>>()?;
        Some(Self {
            receivers,
            focus: value.get("focus")?.as_u64()? as usize,
            tree: tree_from_json(value.get("tree")?)?,
        })
    }
}

fn tree_to_json(tree: &Saved<SavedTab>) -> Value {
    match tree {
        Saved::Pane { tabs, active } => json!({
            "pane": {
                "tabs": tabs
                    .iter()
                    .map(|(receiver, panel)| json!({ "receiver": receiver, "panel": panel }))
                    .collect::<Vec<_>>(),
                "active": active,
            }
        }),
        Saved::Split {
            axis,
            sizes,
            children,
        } => json!({
            "split": {
                "axis": if *axis == Axis::Row { "row" } else { "column" },
                "sizes": sizes,
                "children": children.iter().map(tree_to_json).collect::<Vec<_>>(),
            }
        }),
    }
}

fn tree_from_json(value: &Value) -> Option<Saved<SavedTab>> {
    if let Some(pane) = value.get("pane") {
        let tabs = pane
            .get("tabs")?
            .as_array()?
            .iter()
            .map(|tab| {
                let receiver = tab.get("receiver")?.as_u64()? as usize;
                Some((receiver, tab.get("panel")?.as_str()?.to_owned()))
            })
            .collect::<Option<_>>()?;
        let active = pane.get("active")?.as_u64()? as usize;
        return Some(Saved::Pane { tabs, active });
    }
    let split = value.get("split")?;
    let axis = match split.get("axis")?.as_str()? {
        "row" => Axis::Row,
        "column" => Axis::Column,
        _ => return None,
    };
    let sizes = split
        .get("sizes")?
        .as_array()?
        .iter()
        .map(|size| Some(size.as_f64()? as f32))
        .collect::<Option<_>>()?;
    let children = split
        .get("children")?
        .as_array()?
        .iter()
        .map(tree_from_json)
        .collect::<Option<_>>()?;
    Some(Saved::Split {
        axis,
        sizes,
        children,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        Axis, PanelId, Saved, SavedLayout, match_receivers, panel_from_key, panel_key,
        tree_from_json,
    };

    #[test]
    fn a_layout_reads_back_what_it_wrote() {
        let layout = SavedLayout {
            receivers: vec![
                "file:/data/rx1.ubx".into(),
                "serial:/dev/cu.usbmodem1".into(),
            ],
            focus: 1,
            tree: Saved::Split {
                axis: Axis::Column,
                sizes: vec![0.25, 0.75],
                children: vec![
                    Saved::Pane {
                        tabs: vec![(0, "sky".into()), (0, "message:NAV-PVT".into())],
                        active: 1,
                    },
                    Saved::Pane {
                        tabs: vec![(1, "chart-cn0".into())],
                        active: 0,
                    },
                ],
            },
        };
        let back = SavedLayout::from_json(&layout.to_json()).unwrap();
        assert_eq!(back.receivers, layout.receivers);
        assert_eq!(back.focus, 1);
        assert_eq!(back.tree, layout.tree);
        assert!(SavedLayout::from_json(&json!({ "receivers": [] })).is_none());
        assert!(tree_from_json(&json!({ "split": { "axis": "diagonal" } })).is_none());
    }

    #[test]
    fn a_message_tab_keeps_its_message_name() {
        let message = PanelId::Message("NAV-PVT".into());
        assert_eq!(panel_from_key(&panel_key(&message)), Some(message));
        for panel in PanelId::ALL {
            assert_eq!(panel_from_key(&panel_key(&panel)), Some(panel));
        }
        assert_eq!(panel_from_key("no-such-panel"), None);
    }

    #[test]
    fn the_nth_open_receiver_of_a_source_takes_the_nth_saved_one() {
        let saved = ["a", "b", "a"].map(String::from);
        // The second "a" opens before the first saved "b", and "c" was not
        // saved.
        let open = ["a", "a", "c", "b"].map(String::from);
        assert_eq!(
            match_receivers(&saved, &open),
            vec![Some(0), Some(2), None, Some(1)]
        );
        // A third "a" has no saved place.
        let open = ["a", "a", "a"].map(String::from);
        assert_eq!(match_receivers(&saved, &open), vec![Some(0), Some(2), None]);
    }
}
