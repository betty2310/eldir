//! The views of one receiver. Each panel has its own file, and one feature
//! slice owns it.
//!
//! A panel is an entity that keeps its own UI state, such as a selected row
//! or a zoom. It reads the receiver's newest snapshot when it draws, so it
//! shows live data and a replay in the same way. Only the panel on screen
//! draws.
//!
//! The sidebar lists every panel by [`Group`], and a click opens it in a
//! tab. To add a panel: add a file, a [`PanelId`], and a line in each
//! `match`.

pub mod charts;
pub mod console;
pub mod health;
pub mod messages;
pub mod motion;
pub mod pvt;
pub mod raw;
pub mod runs;
pub mod security;
pub mod signals;
pub mod sky;
pub mod spectrum;
pub mod timeline;

use gpui_kit::*;

use crate::app::receiver::Receiver;

/// The headings of the sidebar. The messages group lists each message type
/// that arrived, as a [`PanelId::Message`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Views,
    Charts,
    Messages,
    Tools,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PanelId {
    Pvt,
    /// Whether the position is static or moves, and how.
    Motion,
    Sky,
    Signals,
    /// The RXM-RAWX measurements, one row for each signal.
    Raw,
    Security,
    Spectrum,
    /// Each cold, warm, or hot start and its time to first fix.
    Runs,
    /// One row of the sidebar's Charts group.
    Chart(charts::ChartKind),
    Messages,
    Console,
    Health,
    /// The decoded fields of one message type, by its name, such as
    /// "NAV-PVT".
    Message(SharedString),
}

impl PanelId {
    /// The panels with a fixed place in the sidebar.
    pub const ALL: [Self; 18] = [
        Self::Pvt,
        Self::Motion,
        Self::Sky,
        Self::Signals,
        Self::Raw,
        Self::Security,
        Self::Spectrum,
        Self::Runs,
        Self::Chart(charts::ChartKind::All),
        Self::Chart(charts::ChartKind::HAcc),
        Self::Chart(charts::ChartKind::ClockBias),
        Self::Chart(charts::ChartKind::ClockDrift),
        Self::Chart(charts::ChartKind::Cn0),
        Self::Chart(charts::ChartKind::Agc),
        Self::Chart(charts::ChartKind::Jamming),
        Self::Messages,
        Self::Console,
        Self::Health,
    ];

    pub fn title(&self) -> SharedString {
        match self {
            Self::Pvt => "Position (PVT)".into(),
            Self::Motion => "Motion".into(),
            Self::Sky => "Sky plot".into(),
            Self::Signals => "Signals".into(),
            Self::Raw => "Raw measurements".into(),
            Self::Security => "Security".into(),
            Self::Spectrum => "Spectrum".into(),
            Self::Runs => "Restarts and TTFF".into(),
            Self::Chart(kind) => kind.title().into(),
            Self::Messages => "Message monitor".into(),
            Self::Console => "Console".into(),
            Self::Health => "Health".into(),
            Self::Message(name) => name.clone(),
        }
    }

    pub fn group(&self) -> Group {
        match self {
            Self::Pvt
            | Self::Motion
            | Self::Sky
            | Self::Signals
            | Self::Raw
            | Self::Security
            | Self::Spectrum
            | Self::Runs => Group::Views,
            Self::Health => Group::Views,
            Self::Chart(_) => Group::Charts,
            Self::Message(_) => Group::Messages,
            Self::Messages | Self::Console => Group::Tools,
        }
    }

    /// The name on the command line and in screenshot file names.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Pvt => "pvt",
            Self::Motion => "motion",
            Self::Sky => "sky",
            Self::Signals => "signals",
            Self::Raw => "raw",
            Self::Security => "security",
            Self::Spectrum => "spectrum",
            Self::Runs => "runs",
            Self::Chart(kind) => kind.key(),
            Self::Messages => "messages",
            Self::Console => "console",
            Self::Health => "health",
            Self::Message(_) => "message",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|panel| panel.key() == key)
    }

    pub fn build(&self, receiver: Entity<Receiver>, cx: &mut App) -> AnyView {
        match self {
            Self::Pvt => cx.new(|cx| pvt::PvtPanel::new(receiver, cx)).into(),
            Self::Motion => cx.new(|cx| motion::MotionPanel::new(receiver, cx)).into(),
            Self::Sky => cx.new(|cx| sky::SkyPanel::new(receiver, cx)).into(),
            Self::Signals => cx.new(|cx| signals::SignalsPanel::new(receiver, cx)).into(),
            Self::Raw => cx.new(|cx| raw::RawPanel::new(receiver, cx)).into(),
            Self::Security => cx
                .new(|cx| security::SecurityPanel::new(receiver, cx))
                .into(),
            Self::Spectrum => cx
                .new(|cx| spectrum::SpectrumPanel::new(receiver, cx))
                .into(),
            Self::Runs => cx.new(|cx| runs::RunsPanel::new(receiver, cx)).into(),
            Self::Chart(kind) => cx
                .new(|cx| charts::ChartsPanel::with_kind(receiver, *kind, cx))
                .into(),
            Self::Messages => cx
                .new(|cx| messages::MessagesPanel::new(receiver, cx))
                .into(),
            Self::Console => cx.new(|cx| console::ConsolePanel::new(receiver, cx)).into(),
            Self::Health => cx.new(|cx| health::HealthPanel::new(receiver, cx)).into(),
            Self::Message(name) => cx
                .new(|cx| messages::MessagesPanel::single(receiver, name.clone(), cx))
                .into(),
        }
    }
}

/// Makes a view draw again when its receiver has a new snapshot. The view
/// keeps the returned subscription.
pub fn redraw_on_snapshot<T: 'static>(
    receiver: &Entity<Receiver>,
    cx: &mut Context<T>,
) -> Subscription {
    cx.observe(receiver, |_, _, cx| cx.notify())
}
