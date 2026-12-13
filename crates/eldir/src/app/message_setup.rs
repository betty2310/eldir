//! The receiver actions of the message setup: identify the receiver, turn on
//! all UBX and NMEA messages, and restore the saved output rates. The shell
//! puts the actions in its receiver menu and calls [`ReceiverSetup`] for the
//! active receiver.

use std::path::PathBuf;

use gnss_link::Command;
use gnss_link::tasks::identify::Identify;
use gnss_link::tasks::msgout::MessageSetup;
use gpui_kit::*;

use super::receiver::Receiver;

actions!(receiver, [IdentifyReceiver, AllMessagesOn, RestoreMessages]);

/// The message setup of one live receiver. Keep one for each receiver for as
/// long as it is open: it holds the saved output rates, starts a recording
/// after the setup, and restores the rates when the recording stops.
pub struct ReceiverSetup {
    receiver: Entity<Receiver>,
    setup: MessageSetup,
    _watch: Subscription,
}

impl ReceiverSetup {
    pub fn new(receiver: Entity<Receiver>, cx: &mut Context<Self>) -> Self {
        let setup = MessageSetup::new(receiver.read(cx).source());
        let watch = cx.observe(&receiver, |this: &mut Self, receiver, cx| {
            let receiver = receiver.read(cx);
            if let Some(command) = this.setup.on_link(receiver.link()) {
                receiver.send(command);
            }
        });
        Self {
            receiver,
            setup,
            _watch: watch,
        }
    }

    pub fn identify(&self, cx: &App) {
        self.send(Command::Run(Box::new(Identify)), cx);
    }

    /// Saves the output rates and turns on every UBX and NMEA message, in
    /// the RAM layer only.
    pub fn all_messages_on(&self, cx: &App) {
        self.send(self.setup.enable_all(), cx);
    }

    /// Turns on all messages, then starts the recording into `path` when the
    /// setup ended. The setup reads the configuration before the recording
    /// starts, so the recorder can copy it to the start of the file.
    pub fn all_messages_on_then_record(&mut self, path: PathBuf, cx: &App) {
        let command = self.setup.enable_all_then_record(path);
        self.send(command, cx);
    }

    /// Puts the saved output rates back.
    pub fn restore(&self, cx: &App) {
        self.send(self.setup.restore(), cx);
    }

    /// True while saved output rates wait to go back. Then the menu offers
    /// Restore.
    pub fn has_saved(&self) -> bool {
        self.setup.has_saved()
    }

    /// One line for the toast of the setup, such as "112 messages on (USB), saved
    /// 575 values".
    pub fn summary(&self) -> Option<String> {
        self.setup.summary()
    }

    fn send(&self, command: Command, cx: &App) {
        self.receiver.read(cx).send(command);
    }
}
