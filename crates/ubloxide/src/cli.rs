//! Command line options.

use std::path::PathBuf;

use gnss_link::SourceSpec;

use crate::harness::BenchOptions;
use crate::panels::PanelId;

pub const USAGE: &str = "\
Usage: ubloxide [FILE.ubx ...] [options]
       ubloxide mcp

`ubloxide mcp` opens no window. It is an MCP server on stdin and stdout
that lets an agent inspect the receivers that are open in the running app.
Settings has the line that adds it to an agent.

Each source opens in its own tab.
  FILE.ubx              Replay a recording
  --speed N             Replay N times faster than recorded (default 1)
  --loop                Start each replay again at its end
  --tcp HOST:PORT       Connect to a receiver behind a TCP socket
  --serial PORT[@BAUD]  Connect to a serial port (default 115200 baud)
  --record DIR          Record all live receivers into a new folder in DIR
  --panel NAME          Show this panel first: pvt, sky, signals, raw,
                        security, spectrum, charts, messages, console, or
                        health
  --compare             Show the first panel of all receivers side by side

Measurement, used by `cargo xtask proof`:
  --bench SECONDS       Measure frames, memory, and CPU, then quit
  --bench-out FILE      Write the measurement to FILE as JSON
  --bench-idle          Do not ask for a frame each refresh; measure the idle app";

const DEFAULT_BAUD: u32 = 115_200;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    pub sources: Vec<SourceSpec>,
    pub record_dir: Option<PathBuf>,
    pub panel: Option<PanelId>,
    /// Start with one pane for each receiver, as Compare does.
    pub compare: bool,
    pub bench: Option<BenchOptions>,
}

pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut options = Options::default();
    let mut files = Vec::new();
    let (mut speed, mut looping) = (1.0, false);
    let (mut bench_seconds, mut bench_out, mut bench_idle) = (None, None, false);

    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value."));
        match arg.as_str() {
            "--help" | "-h" => return Err("ubloxide: a viewer for u-blox receivers.".to_owned()),
            "--speed" => speed = number(&arg, &value()?)?,
            "--loop" => looping = true,
            "--compare" => options.compare = true,
            "--tcp" => options.sources.push(SourceSpec::Tcp { address: value()? }),
            "--serial" => {
                let value = value()?;
                let (port, baud) = match value.rsplit_once('@') {
                    Some((port, baud)) => (port, number(&arg, baud)? as u32),
                    None => (value.as_str(), DEFAULT_BAUD),
                };
                options.sources.push(SourceSpec::Serial {
                    port: port.to_owned(),
                    baud,
                });
            }
            "--record" => options.record_dir = Some(value()?.into()),
            "--panel" => {
                let name = value()?;
                let panel = PanelId::from_key(&name);
                options.panel =
                    Some(panel.ok_or_else(|| format!("No panel has the name {name}."))?);
            }
            "--bench" => bench_seconds = Some(number(&arg, &value()?)?),
            "--bench-out" => bench_out = Some(PathBuf::from(value()?)),
            "--bench-idle" => bench_idle = true,
            flag if flag.starts_with("--") => return Err(format!("{flag} is not an option.")),
            _ => files.push(PathBuf::from(arg)),
        }
    }

    let replays = files.into_iter().map(|path| SourceSpec::File {
        path,
        speed,
        looping,
    });
    options.sources.splice(0..0, replays);
    options.bench = bench_seconds.map(|seconds| BenchOptions {
        seconds,
        out: bench_out,
        idle: bench_idle,
    });
    Ok(options)
}

fn number(flag: &str, text: &str) -> Result<f64, String> {
    match text.parse::<f64>() {
        Ok(number) if number.is_finite() && number >= 0.0 => Ok(number),
        _ => Err(format!(
            "{flag} needs a number that is not negative, not {text}."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_line(line: &str) -> Result<Options, String> {
        parse(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn reads_sources_in_tab_order_with_files_first() {
        let options = parse_line(
            "a.ubx --tcp 10.0.0.2:2101 --speed 10 b.ubx --loop --serial COM5@460800 \
             --serial /dev/cu.usbmodem1 --panel sky --compare --record out",
        )
        .unwrap();
        let file = |path: &str| SourceSpec::File {
            path: path.into(),
            speed: 10.0,
            looping: true,
        };
        assert_eq!(
            options.sources,
            [
                file("a.ubx"),
                file("b.ubx"),
                SourceSpec::Tcp {
                    address: "10.0.0.2:2101".into()
                },
                SourceSpec::Serial {
                    port: "COM5".into(),
                    baud: 460_800
                },
                SourceSpec::Serial {
                    port: "/dev/cu.usbmodem1".into(),
                    baud: 115_200
                },
            ]
        );
        assert_eq!(options.panel, Some(PanelId::Sky));
        assert!(options.compare);
        assert_eq!(options.record_dir, Some("out".into()));
        assert_eq!(options.bench, None);
    }

    #[test]
    fn reads_the_bench_options_and_rejects_bad_input() {
        let options = parse_line("--bench 20 --bench-out r.json --bench-idle").unwrap();
        let bench = BenchOptions {
            seconds: 20.0,
            out: Some("r.json".into()),
            idle: true,
        };
        assert_eq!(options.bench, Some(bench));

        assert!(parse_line("--speed fast").unwrap_err().contains("--speed"));
        assert!(parse_line("--tcp").unwrap_err().contains("needs a value"));
        assert!(parse_line("--panel map").unwrap_err().contains("map"));
        assert!(
            parse_line("--frobnicate")
                .unwrap_err()
                .contains("--frobnicate")
        );
    }
}
