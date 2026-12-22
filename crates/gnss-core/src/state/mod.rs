//! The state of one receiver, built from its frames.
//!
//! The state is a set of stores. Each store holds what one feature shows and
//! has its own file. Live input and file replay both update the stores
//! through [`ReceiverState::apply`], so a view never knows which one it shows.
//!
//! The receiver thread copies the whole state for the UI about 20 times per
//! second. A store must be cheap to copy: keep a history in a
//! [`Ring`](crate::ring::Ring) and a large latest value in an `Arc`.

pub mod device;
pub mod events;
pub mod health;
pub mod messages;
pub mod motion;
pub mod packets;
pub mod pvt;
pub mod raw;
pub mod security;
pub mod series;
pub mod signals;
pub mod sky;
pub mod spectrum;

use crate::frame::Frame;
use crate::msg::Message;
use crate::time::StreamTime;

/// One frame on its way into the stores.
#[derive(Clone, Copy, Debug)]
pub struct FrameCx<'a> {
    /// When the frame arrived, on the stream clock.
    pub time: StreamTime,
    pub frame: &'a Frame,
    /// The frame, decoded once for all stores.
    pub msg: &'a Message,
}

/// What the views show for one receiver.
#[derive(Clone, Debug, Default)]
pub struct ReceiverState {
    pub device: device::DeviceStore,
    pub health: health::HealthStore,
    pub messages: messages::MessageStore,
    pub packets: packets::PacketStore,
    pub pvt: pvt::PvtStore,
    pub motion: motion::MotionStore,
    pub sky: sky::SkyStore,
    pub signals: signals::SignalStore,
    pub raw: raw::RawStore,
    pub security: security::SecurityStore,
    pub spectrum: spectrum::SpectrumStore,
    pub series: series::SeriesStore,
    pub events: events::EventStore,
}

impl ReceiverState {
    pub fn apply(&mut self, cx: &FrameCx) {
        self.device.apply(cx);
        self.health.apply(cx);
        self.messages.apply(cx);
        self.packets.apply(cx);
        self.pvt.apply(cx);
        self.motion.apply(cx);
        self.sky.apply(cx);
        self.signals.apply(cx);
        self.raw.apply(cx);
        self.security.apply(cx);
        self.spectrum.apply(cx);
        self.series.apply(cx);
        self.events.apply(cx);
    }
}
