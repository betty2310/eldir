//! The connect dialog: the serial ports of this computer, the baud rate,
//! and a field for any other port or a TCP address. Each receiver opens in
//! its own tab. Owner: the connect slice.
//!
//! A u-blox USB port connects at once, because USB ignores the baud rate.
//! Another serial port is a UART behind an adapter: with the rate on Auto,
//! [`serial::detect_baud`] finds it on a thread of its own first. Each live
//! receiver polls MON-VER when it opens ([`identify`]), so the receiver
//! picker can show its module and firmware ([`identity`]).
//!
//! While the dialog is open, it scans the ports again each
//! [`WATCH_EVERY`], so a receiver that is plugged in or out shows at once.

use std::collections::HashMap;
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use gnss_link::source::serial::{self, BAUD_RATES, PortInfo, Probe};
use gnss_link::tasks::identify::Identify;
use gnss_link::{Command, SourceSpec};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::receiver::Receiver;
use crate::widgets::layout::{chip, heading, mono, placeholder};

/// The rate for a u-blox USB port, which ignores it.
const USB_BAUD: u32 = 115_200;

/// How often the open dialog scans the ports. A scan runs on a thread, and
/// the dialog draws again only when the list changed.
const WATCH_EVERY: Duration = Duration::from_millis(1500);

/// The shortest time the Refresh button spins. A scan can take less than
/// one frame, and a shorter spin looks like a flash.
const SHORTEST_SPIN: Duration = Duration::from_millis(300);

/// Opens the dialog. `open` lists the sources that already have a tab.
/// `on_connect` opens a tab for one source; the dialog calls it once for
/// each receiver the user connects.
pub fn open(
    open: Vec<SourceSpec>,
    on_connect: impl Fn(SourceSpec, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| ConnectView::new(open, Rc::new(on_connect), window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Connect receiver")
            .w(px(600.))
            .entrance(DialogEntrance::None)
            // Enter in the address field connects; it must not close the
            // dialog.
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
}

/// Polls MON-VER. Run it on each live receiver when it opens.
pub fn identify(receiver: &Receiver) {
    receiver.send(Command::Run(Box::new(Identify)));
}

/// The module and firmware, such as "ZED-F9P HPG 1.51", once the receiver
/// answered MON-VER.
pub fn identity(receiver: &Receiver) -> Option<SharedString> {
    receiver.state().device.identity().map(Into::into)
}

/// Only the module, such as "ZED-F9P", for places too narrow for
/// [`identity`], such as the sidebar.
pub fn module(receiver: &Receiver) -> Option<SharedString> {
    receiver
        .state()
        .device
        .module()
        .map(|module| module.to_owned().into())
}

/// Opens a tab for one source.
type OnConnect = Rc<dyn Fn(SourceSpec, &mut App)>;

/// What a port or address is doing since the user clicked Connect.
#[derive(Clone, Debug, PartialEq)]
enum Progress {
    Detecting,
    Connected(String),
    Failed(String),
}

struct ConnectView {
    /// None until the first scan ends. A later scan keeps the old list on
    /// screen until it ends, so the dialog does not change its height.
    ports: Option<Result<Vec<PortInfo>, String>>,
    /// True while a scan runs. Only one scan runs at a time.
    scanning: bool,
    /// When the user clicked Refresh. The button spins until the scan ends.
    clicked: Option<Instant>,
    open: Vec<SourceSpec>,
    /// None is Auto.
    baud: Option<u32>,
    address: Entity<InputState>,
    /// By port name or address.
    progress: HashMap<String, Progress>,
    on_connect: OnConnect,
    _watch: Task<()>,
    _enter: Subscription,
}

impl ConnectView {
    fn new(
        open: Vec<SourceSpec>,
        on_connect: OnConnect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let address = cx.new(|cx| {
            InputState::new(window, cx).placeholder("/dev/ttyUSB0, COM7, or 192.168.1.20:2101")
        });
        let enter = cx.subscribe(&address, |this, _, event: &InputEvent, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.connect_typed(cx);
            }
        });
        // The task stops when the dialog closes and drops this view.
        let watch = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(WATCH_EVERY).await;
                if this.update(cx, |this, cx| this.scan(cx)).is_err() {
                    break;
                }
            }
        });
        let mut this = Self {
            ports: None,
            scanning: false,
            clicked: None,
            open,
            baud: None,
            address,
            progress: HashMap::new(),
            on_connect,
            _watch: watch,
            _enter: enter,
        };
        this.scan(cx);
        this
    }

    /// The Refresh button. A click while a scan runs waits for that scan,
    /// so fast clicks do not start a scan each.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.clicked.get_or_insert_with(Instant::now);
        self.scan(cx);
        cx.notify();
    }

    /// Lists the ports on a thread: on Windows the list can take tens of
    /// milliseconds, and the dialog must open at once. Does nothing while a
    /// scan runs.
    fn scan(&mut self, cx: &mut Context<Self>) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        let found = off_thread(|| serial::list_ports().map_err(|error| error.to_string()));
        cx.spawn(async move |this, cx| {
            let ports = found
                .recv()
                .await
                .unwrap_or_else(|_| Err("The port scan stopped".into()));
            let spin_left = this
                .read_with(cx, |this, _| this.clicked)
                .ok()
                .flatten()
                .map(|clicked| SHORTEST_SPIN.saturating_sub(clicked.elapsed()));
            if let Some(left) = spin_left {
                cx.background_executor().timer(left).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.scanning = false;
                let spun = this.clicked.take().is_some();
                // Most scans find the same ports. Then only the button
                // changes, or nothing.
                if spun || this.ports.as_ref() != Some(&ports) {
                    this.ports = Some(ports);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn is_open(&self, port: &str) -> bool {
        self.open.iter().any(|source| match source {
            SourceSpec::Serial { port: open, .. } => open == port,
            SourceSpec::Tcp { address } => address == port,
            SourceSpec::File { .. } => false,
        })
    }

    fn connect(&mut self, source: SourceSpec, detail: String, key: String, cx: &mut Context<Self>) {
        (self.on_connect)(source.clone(), cx);
        self.open.push(source);
        self.progress.insert(key, Progress::Connected(detail));
        cx.notify();
    }

    fn connect_port(&mut self, port: String, usb: bool, cx: &mut Context<Self>) {
        if self.is_open(&port) || self.progress.get(&port) == Some(&Progress::Detecting) {
            return;
        }
        match (usb, self.baud) {
            (true, _) => {
                let baud = self.baud.unwrap_or(USB_BAUD);
                self.connect(
                    SourceSpec::Serial {
                        port: port.clone(),
                        baud,
                    },
                    "Connected".into(),
                    port,
                    cx,
                );
            }
            (false, Some(baud)) => {
                let detail = format!("Connected at {baud} baud");
                self.connect(
                    SourceSpec::Serial {
                        port: port.clone(),
                        baud,
                    },
                    detail,
                    port,
                    cx,
                );
            }
            (false, None) => self.detect(port, cx),
        }
    }

    /// Finds the baud rate on a thread, then connects. The tab opens even
    /// when the user closed the dialog in the meantime.
    fn detect(&mut self, port: String, cx: &mut Context<Self>) {
        self.progress.insert(port.clone(), Progress::Detecting);
        let probing = port.clone();
        let result = off_thread(move || serial::detect_baud(&probing, &BAUD_RATES));
        let on_connect = self.on_connect.clone();
        cx.spawn(async move |this, cx| {
            let Ok(result) = result.recv().await else {
                return;
            };
            let progress = match result {
                Ok(Probe { baud, version }) => {
                    let source = SourceSpec::Serial {
                        port: port.clone(),
                        baud,
                    };
                    cx.update(|cx| on_connect(source.clone(), cx));
                    let _ = this.update(cx, |this, _| this.open.push(source));
                    Progress::Connected(match version {
                        Some(version) => format!("{} at {baud} baud", version.identity()),
                        None => format!("Connected at {baud} baud, no MON-VER answer"),
                    })
                }
                Err(error) => Progress::Failed(error.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.progress.insert(port, progress);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn connect_typed(&mut self, cx: &mut Context<Self>) {
        let text = self.address.read(cx).value().trim().to_owned();
        match parse_target(&text) {
            None => {}
            Some(Target::Tcp(address)) if !self.is_open(&address) => {
                let source = SourceSpec::Tcp {
                    address: address.clone(),
                };
                self.connect(source, "Connected".into(), address, cx);
            }
            Some(Target::Tcp(_)) => {}
            Some(Target::Serial(port)) => {
                // A typed name can be the USB port of a receiver too. The
                // list knows.
                let usb = self
                    .ports
                    .as_ref()
                    .and_then(|ports| ports.as_ref().ok())
                    .is_some_and(|ports| {
                        ports
                            .iter()
                            .any(|known| known.name == port && known.is_ublox())
                    });
                self.connect_port(port, usb, cx);
            }
        }
    }

    fn connect_all_ublox(&mut self, cx: &mut Context<Self>) {
        for port in self.waiting_ublox() {
            self.connect_port(port, true, cx);
        }
    }

    /// The u-blox USB ports without a tab.
    fn waiting_ublox(&self) -> Vec<String> {
        let Some(Ok(ports)) = &self.ports else {
            return Vec::new();
        };
        ports
            .iter()
            .filter(|port| port.is_ublox() && !self.is_open(&port.name))
            .map(|port| port.name.clone())
            .collect()
    }

    fn status(&self, key: &str, cx: &App) -> Option<Div> {
        let theme = cx.theme();
        Some(match self.progress.get(key)? {
            Progress::Detecting => placeholder("Finding the baud rate…", cx),
            Progress::Connected(detail) => div()
                .text_sm()
                .text_color(theme.success)
                .child(detail.clone()),
            Progress::Failed(why) => div().text_sm().text_color(theme.danger).child(why.clone()),
        })
    }

    fn port_row(&self, port: &PortInfo, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, line) = (theme.muted_foreground, theme.table_row_border);
        let about = match &port.product {
            Some(product) => format!("{} · {product}", port.kind.label()),
            None => port.kind.label().to_owned(),
        };
        let action = if self.is_open(&port.name) && !self.progress.contains_key(&port.name) {
            chip("Open", theme.success).into_any_element()
        } else if matches!(
            self.progress.get(&port.name),
            Some(Progress::Connected(_) | Progress::Detecting)
        ) {
            div().into_any_element()
        } else {
            let (name, usb) = (port.name.clone(), port.is_ublox());
            // Named by the port, not by its row: when a scan adds or
            // removes a port, a press on a button stays on its port.
            Button::new(SharedString::from(format!("connect {}", port.name)))
                .small()
                .when_else(usb, |b| b.primary(), |b| b.outline())
                .label("Connect")
                .on_click(
                    cx.listener(move |this, _, _, cx| this.connect_port(name.clone(), usb, cx)),
                )
                .into_any_element()
        };
        h_flex()
            .gap_3()
            .py_2()
            .border_b_1()
            .border_color(line)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(mono(port.name.clone(), cx))
                    .child(div().text_xs().text_color(muted).truncate().child(about))
                    .children(self.status(&port.name, cx)),
            )
            .child(action)
    }

    fn baud_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let label = match self.baud {
            Some(baud) => format!("{baud} baud"),
            None => "Auto".to_owned(),
        };
        let current = self.baud;
        let view = cx.entity().downgrade();
        Button::new("baud")
            .outline()
            .small()
            .label(label)
            .dropdown_menu(move |menu: PopupMenu, _, _| {
                let mut rates = vec![None];
                let mut sorted = BAUD_RATES;
                sorted.sort_unstable();
                rates.extend(sorted.map(Some));
                rates.into_iter().fold(menu, |menu, rate| {
                    let view = view.clone();
                    let text = rate.map_or_else(|| "Auto".to_owned(), |baud| baud.to_string());
                    menu.item(PopupMenuItem::new(text).checked(rate == current).on_click(
                        move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.baud = rate;
                                cx.notify();
                            });
                        },
                    ))
                })
            })
    }
}

impl Render for ConnectView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let list = match &self.ports {
            None => vec![placeholder("Looking for serial ports…", cx)],
            Some(Err(error)) => vec![placeholder(
                format!("Cannot list the serial ports: {error}"),
                cx,
            )],
            Some(Ok(ports)) if ports.is_empty() => vec![placeholder(
                "No serial port found. Plug in a receiver, and it shows here.",
                cx,
            )],
            Some(Ok(ports)) => {
                let ports = ports.clone();
                ports.iter().map(|port| self.port_row(port, cx)).collect()
            }
        };
        let typed = self.address.read(cx).value().trim().to_owned();
        let typed_status = self.status(&typed, cx);
        let waiting = self.waiting_ublox().len();

        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(heading("Serial ports", cx))
                            .child(
                                Button::new("refresh")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Redo)
                                    .label("Refresh")
                                    .loading(self.clicked.is_some())
                                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                            ),
                    )
                    .child(
                        div()
                            .id("ports")
                            .max_h(px(260.))
                            .overflow_y_scroll()
                            .children(list),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .child(div().text_sm().child("Baud rate"))
                    .child(self.baud_menu(cx))
                    .child(div().flex_1().text_xs().text_color(muted).child(
                        "Auto tries 38400 first, then the other rates. USB ignores the rate.",
                    )),
            )
            .child(
                v_flex()
                    .gap_1p5()
                    .child(heading("Other port or TCP address", cx))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.address).small()))
                            .child(
                                Button::new("connect-typed")
                                    .small()
                                    .outline()
                                    .label("Connect")
                                    .on_click(cx.listener(|this, _, _, cx| this.connect_typed(cx))),
                            ),
                    )
                    .children(typed_status),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("done")
                            .small()
                            .outline()
                            .label("Done")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .when(waiting > 0, |row| {
                        row.child(
                            Button::new("connect-all")
                                .small()
                                .primary()
                                .label(format!("Connect all u-blox USB ({waiting})"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.connect_all_ublox(cx);
                                    window.close_dialog(cx);
                                })),
                        )
                    }),
            )
    }
}

/// Runs blocking work, such as opening a serial port, on a thread of its
/// own, and hands back its result.
pub(super) fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> async_channel::Receiver<T> {
    let (done, result) = async_channel::bounded(1);
    thread::spawn(move || {
        let _ = done.send_blocking(work());
    });
    result
}

#[derive(Debug, PartialEq, Eq)]
enum Target {
    Serial(String),
    Tcp(String),
}

/// A typed port name or TCP address. `host:port` with a number after the
/// last colon is TCP. A path, a `COM` name, or a Windows device path such
/// as `\\.\COM12` is a serial port.
fn parse_target(text: &str) -> Option<Target> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let is_path = text.contains(['/', '\\']);
    let tcp = text
        .rsplit_once(':')
        .is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok());
    Some(if tcp && !is_path {
        Target::Tcp(text.to_owned())
    } else {
        Target::Serial(text.to_owned())
    })
}

#[cfg(test)]
mod tests {
    // Not `use super::*`: it brings in GPUI's `test` macro, which then
    // shadows `#[test]`.
    use super::{Target, parse_target};

    #[test]
    fn tells_a_tcp_address_from_a_serial_port() {
        let tcp = |text: &str| Some(Target::Tcp(text.to_owned()));
        let serial = |text: &str| Some(Target::Serial(text.to_owned()));
        assert_eq!(
            parse_target(" 192.168.1.20:2101 "),
            tcp("192.168.1.20:2101")
        );
        assert_eq!(
            parse_target("rx-bridge.local:23"),
            tcp("rx-bridge.local:23")
        );
        assert_eq!(parse_target("[::1]:2101"), tcp("[::1]:2101"));
        assert_eq!(parse_target("/dev/ttyUSB0"), serial("/dev/ttyUSB0"));
        assert_eq!(parse_target("COM7"), serial("COM7"));
        assert_eq!(parse_target(r"\\.\COM12"), serial(r"\\.\COM12"));
        // A path with a colon is still a path.
        assert_eq!(
            parse_target("/dev/serial/by-id/usb-u-blox:1"),
            serial("/dev/serial/by-id/usb-u-blox:1")
        );
        assert_eq!(parse_target("host:port"), serial("host:port"));
        assert_eq!(parse_target("  "), None);
    }
}
