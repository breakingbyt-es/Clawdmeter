//! The board over USB serial (`usb_data = on`): the same payloads as
//! Bluetooth, one JSON object a line (docs/protocol.md "USB serial data").
//!
//! The port is opened for each exchange and closed again, so the window
//! process can probe and flash in between; [`port_lock`] keeps the two from
//! overlapping. Everything here blocks.

use std::fs;
use std::io;
use std::time::{Duration, Instant};

use clawdmeter_core::Paths;
use clawdmeter_flash::device::{self, FirmwareInfo};

/// How long a board gets to answer a line.
const REPLY_TIMEOUT: Duration = Duration::from_millis(1500);
/// A line sent just after the port opens is now and then lost (macOS,
/// ESP32-S3 USB-Serial-JTAG: a few in a hundred, never on a port held open),
/// so each exchange first pings until the board answers.
const PING_TIMEOUT: Duration = Duration::from_millis(400);
const PING_TRIES: usize = 4;
/// How long the window waits for the daemon to finish an exchange.
const LOCK_WAIT: Duration = Duration::from_secs(3);

fn lock_file(paths: &Paths) -> io::Result<fs::File> {
    fs::create_dir_all(&paths.state_dir)?;
    fs::OpenOptions::new().create(true).truncate(false).write(true).open(paths.state_dir.join("usb.lock"))
}

/// Hold the board's port while the returned file lives. `None` if someone
/// else kept it for [`LOCK_WAIT`], or the lock file can't be made: the caller
/// goes on, and opening the port says what's wrong.
pub fn port_lock(paths: &Paths) -> Option<fs::File> {
    let file = lock_file(paths).ok()?;
    let start = Instant::now();
    while start.elapsed() < LOCK_WAIT {
        if file.try_lock().is_ok() {
            return Some(file);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

/// Why an exchange didn't happen.
#[derive(Debug, PartialEq, Eq)]
pub enum UsbError {
    /// The window is using the port: try again later.
    Busy,
    /// The board is gone or didn't answer.
    Lost(String),
}

impl std::fmt::Display for UsbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UsbError::Busy => f.write_str("the USB port is in use"),
            UsbError::Lost(e) => f.write_str(e),
        }
    }
}

/// The first complete line of `text` that is a JSON object with `key`, among
/// the firmware's log lines.
fn find_reply(text: &str, key: &str) -> Option<serde_json::Value> {
    let complete = &text[..text.rfind('\n')?];
    complete
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok())
        .find(|v| v.get(key).is_some())
}

/// Send one line and wait up to `timeout` for the reply carrying `key`.
fn ask(
    sp: &mut dyn serialport::SerialPort,
    line: &[u8],
    key: &str,
    timeout: Duration,
) -> io::Result<Option<serde_json::Value>> {
    // The leading newline ends anything half-typed on the port.
    let mut out = vec![b'\n'];
    out.extend_from_slice(line);
    out.push(b'\n');
    sp.write_all(&out)?;
    sp.flush()?;
    let start = Instant::now();
    let mut acc = Vec::new();
    let mut buf = [0u8; 256];
    while start.elapsed() < timeout {
        match sp.read(&mut buf) {
            Ok(n) => {
                acc.extend_from_slice(&buf[..n]);
                if let Some(v) = find_reply(&String::from_utf8_lossy(&acc), key) {
                    return Ok(Some(v));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// Open the port and ping the board; then send `payload`, if any, once, and
/// wait for its `ack`. Returns the last reply.
fn exchange(paths: &Paths, port: &str, payload: Option<&[u8]>) -> Result<serde_json::Value, UsbError> {
    let file = lock_file(paths).map_err(|e| UsbError::Lost(e.to_string()))?;
    if file.try_lock().is_err() {
        return Err(UsbError::Busy);
    }
    let lost = |e: &dyn std::fmt::Display| UsbError::Lost(e.to_string());
    let silent = || UsbError::Lost("the board didn't answer".into());
    let mut sp = serialport::new(port, 115_200).timeout(Duration::from_millis(50)).open().map_err(|e| lost(&e))?;
    let _ = sp.clear(serialport::ClearBuffer::Input);
    let mut pong = None;
    for _ in 0..PING_TRIES {
        pong = ask(sp.as_mut(), b"ping", "pong", PING_TIMEOUT).map_err(|e| lost(&e))?;
        if pong.is_some() {
            break;
        }
    }
    let pong = pong.ok_or_else(silent)?;
    match payload {
        None => Ok(pong),
        Some(line) => ask(sp.as_mut(), line, "ack", REPLY_TIMEOUT).map_err(|e| lost(&e))?.ok_or_else(silent),
    }
}

/// A board that answered over USB.
#[derive(Debug, Clone)]
pub struct UsbLink {
    port: String,
    info: FirmwareInfo,
}

impl UsbLink {
    /// The first Espressif port whose firmware takes USB data.
    pub fn open(paths: &Paths) -> Result<UsbLink, UsbError> {
        let _guard = lock_file(paths).map_err(|e| UsbError::Lost(e.to_string()))?;
        if _guard.try_lock().is_err() {
            return Err(UsbError::Busy);
        }
        let found = device::list_ports().into_iter().find_map(|p| {
            let info = device::probe_info(&p.path, REPLY_TIMEOUT).ok().flatten()?;
            Some((p.path, info))
        });
        drop(_guard);
        let (port, info) = found.ok_or_else(|| UsbError::Lost("no Clawdmeter board on USB".into()))?;
        let link = UsbLink { port, info };
        link.ping(paths).map_err(|e| match e {
            UsbError::Lost(_) => {
                UsbError::Lost(format!("the board on {} runs firmware without USB data; flash a newer one", link.port))
            }
            busy => busy,
        })?;
        Ok(link)
    }

    /// Keep the board's side of the link up. True if it has shown a payload
    /// since it booted.
    pub fn ping(&self, paths: &Paths) -> Result<bool, UsbError> {
        let v = exchange(paths, &self.port, None)?;
        Ok(v.get("data").and_then(serde_json::Value::as_bool).unwrap_or(false))
    }

    /// Write one payload and wait for the board to take it.
    pub fn write(&self, paths: &Paths, payload: &[u8]) -> Result<(), UsbError> {
        let v = exchange(paths, &self.port, Some(payload))?;
        match v.get("ack").and_then(serde_json::Value::as_bool) {
            Some(true) => Ok(()),
            _ => Err(UsbError::Lost("the board couldn't read the payload".into())),
        }
    }

    /// The port it's on.
    pub fn port(&self) -> &str {
        &self.port
    }

    /// What the firmware said about itself.
    pub fn info(&self) -> &FirmwareInfo {
        &self.info
    }
}

#[cfg(test)]
mod tests {
    use super::find_reply;

    #[test]
    fn reply_is_found_among_log_lines() {
        let text = "{\"ready\":true}\r\nusage rate: group 0 -> 1\r\n{\"ack\":true}\r\n";
        assert_eq!(find_reply(text, "ack").unwrap()["ack"], true);
    }

    #[test]
    fn half_a_reply_waits_for_its_end() {
        assert!(find_reply("{\"pong\":true,\"data\":false}", "pong").is_none());
        assert!(find_reply("{\"pong\":true,\"data\":false}\n", "pong").is_some());
        assert!(find_reply("{\"ack\":true}\n", "pong").is_none());
    }
}
