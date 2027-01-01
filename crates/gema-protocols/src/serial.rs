//! Native Serial / UART port enumeration and async-bridged session I/O.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::io::{ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use gema_core::{GemaError, SessionEvent};
use serialport::{DataBits, FlowControl, Parity, SerialPortType, StopBits};
use tokio::sync::mpsc;

const DEFAULT_CHANNEL_CAPACITY: usize = 256;
const DEFAULT_BAUD_RATE: u32 = 115_200;
const READ_CHUNK_SIZE: usize = 4 * 1024;
const PORT_READ_TIMEOUT: Duration = Duration::from_millis(50);

/// Serial frame data bits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SerialDataBits {
    Five,
    Six,
    Seven,
    #[default]
    Eight,
}

impl SerialDataBits {
    pub const ALL: [Self; 4] = [Self::Five, Self::Six, Self::Seven, Self::Eight];

    pub fn as_u8(self) -> u8 {
        match self {
            Self::Five => 5,
            Self::Six => 6,
            Self::Seven => 7,
            Self::Eight => 8,
        }
    }

    fn to_serialport(self) -> DataBits {
        match self {
            Self::Five => DataBits::Five,
            Self::Six => DataBits::Six,
            Self::Seven => DataBits::Seven,
            Self::Eight => DataBits::Eight,
        }
    }
}

impl fmt::Display for SerialDataBits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} bits", self.as_u8())
    }
}

/// Serial frame stop bits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SerialStopBits {
    #[default]
    One,
    Two,
}

impl SerialStopBits {
    pub const ALL: [Self; 2] = [Self::One, Self::Two];

    pub fn as_u8(self) -> u8 {
        match self {
            Self::One => 1,
            Self::Two => 2,
        }
    }

    fn to_serialport(self) -> StopBits {
        match self {
            Self::One => StopBits::One,
            Self::Two => StopBits::Two,
        }
    }
}

impl fmt::Display for SerialStopBits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} stop bit", self.as_u8())?;
        if matches!(self, Self::Two) {
            f.write_str("s")?;
        }
        Ok(())
    }
}

/// Serial frame parity bit configuration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SerialParity {
    #[default]
    None,
    Even,
    Odd,
}

impl SerialParity {
    pub const ALL: [Self; 3] = [Self::None, Self::Even, Self::Odd];

    fn to_serialport(self) -> Parity {
        match self {
            Self::None => Parity::None,
            Self::Even => Parity::Even,
            Self::Odd => Parity::Odd,
        }
    }
}

impl fmt::Display for SerialParity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Even => f.write_str("Even"),
            Self::Odd => f.write_str("Odd"),
        }
    }
}

/// Serial line flow control mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SerialFlowControl {
    #[default]
    None,
    Software,
    Hardware,
}

impl SerialFlowControl {
    pub const ALL: [Self; 3] = [Self::None, Self::Software, Self::Hardware];

    fn to_serialport(self) -> FlowControl {
        match self {
            Self::None => FlowControl::None,
            Self::Software => FlowControl::Software,
            Self::Hardware => FlowControl::Hardware,
        }
    }
}

impl fmt::Display for SerialFlowControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Software => f.write_str("XON / XOFF"),
            Self::Hardware => f.write_str("RTS / CTS"),
        }
    }
}

/// Enumerated serial device entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialPortInfo {
    pub path: String,
    pub label: String,
}

impl fmt::Display for SerialPortInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

/// Configuration for opening a [`SerialSession`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SerialConfig {
    pub path: String,
    pub baud_rate: u32,
    pub data_bits: SerialDataBits,
    pub stop_bits: SerialStopBits,
    pub parity: SerialParity,
    pub flow_control: SerialFlowControl,
    pub channel_capacity: usize,
}

impl Default for SerialConfig {
    fn default() -> Self {
        Self {
            path: String::new(),
            baud_rate: DEFAULT_BAUD_RATE,
            data_bits: SerialDataBits::Eight,
            stop_bits: SerialStopBits::One,
            parity: SerialParity::None,
            flow_control: SerialFlowControl::None,
            channel_capacity: DEFAULT_CHANNEL_CAPACITY,
        }
    }
}

impl SerialConfig {
    /// Validates the target port path and serial baud rate bounds.
    pub fn validate(&self) -> Result<(), GemaError> {
        if self.path.trim().is_empty() {
            return Err(GemaError::Validation(
                "Serial port path is required.".to_string(),
            ));
        }
        if !(300..=4_000_000).contains(&self.baud_rate) {
            return Err(GemaError::Validation(
                "Baud rate must be between 300 and 4000000.".to_string(),
            ));
        }
        Ok(())
    }
}

/// Formats a human-friendly label for a detected serial port.
pub fn format_serial_port_label(port_name: &str, port_type: &SerialPortType) -> String {
    match port_type {
        SerialPortType::UsbPort(usb) => {
            let descriptor = usb
                .product
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    usb.manufacturer
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or("USB Serial");
            format!("{port_name} ({descriptor})")
        }
        SerialPortType::PciPort => format!("{port_name} (PCI Serial)"),
        SerialPortType::BluetoothPort => format!("{port_name} (Bluetooth Serial)"),
        SerialPortType::Unknown => format!("{port_name} (Serial Port)"),
    }
}

/// Enumerates locally available serial ports sorted by path.
pub fn list_serial_ports() -> Vec<SerialPortInfo> {
    let Ok(ports) = serialport::available_ports() else {
        return Vec::new();
    };
    let mut out: Vec<SerialPortInfo> = ports
        .into_iter()
        .map(|port| {
            let label = format_serial_port_label(&port.port_name, &port.port_type);
            SerialPortInfo {
                path: port.port_name,
                label,
            }
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Active local serial port session backed by a dedicated reader thread and bounded channel.
pub struct SerialSession {
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    stop: Arc<AtomicBool>,
    events_rx: Option<mpsc::Receiver<SessionEvent>>,
    reader_thread: Option<JoinHandle<()>>,
}

impl SerialSession {
    /// Opens a configured hardware/virtual serial port and begins streaming bytes.
    pub fn open(config: SerialConfig) -> Result<Self, GemaError> {
        config.validate()?;
        let path = config.path.trim().to_string();

        let port = serialport::new(&path, config.baud_rate)
            .data_bits(config.data_bits.to_serialport())
            .stop_bits(config.stop_bits.to_serialport())
            .parity(config.parity.to_serialport())
            .flow_control(config.flow_control.to_serialport())
            .timeout(PORT_READ_TIMEOUT)
            .open()
            .map_err(|err| {
                GemaError::Protocol(format!("Could not open serial port {path}: {err}"))
            })?;

        let writer = port.try_clone().map_err(|err| {
            GemaError::Protocol(format!(
                "Could not clone serial port {path} for writing: {err}"
            ))
        })?;

        Self::from_read_write(port, writer, config.channel_capacity)
    }

    /// Attaches a [`SerialSession`] over arbitrary blocking `Read`/`Write` endpoints.
    pub fn from_read_write<R, W>(
        mut reader: R,
        writer: W,
        channel_capacity: usize,
    ) -> Result<Self, GemaError>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        let capacity = channel_capacity.max(1);
        let (tx, rx) = mpsc::channel(capacity);
        let stop = Arc::new(AtomicBool::new(false));
        let reader_stop = Arc::clone(&stop);

        let reader_thread = std::thread::Builder::new()
            .name("gema-serial-reader".to_string())
            .spawn(move || {
                let mut buf = vec![0u8; READ_CHUNK_SIZE];
                while !reader_stop.load(Ordering::Relaxed) {
                    match reader.read(&mut buf) {
                        Ok(0) => {
                            let _ = tx.blocking_send(SessionEvent::Exited(Some(0)));
                            break;
                        }
                        Ok(n) => {
                            if tx
                                .blocking_send(SessionEvent::Output(buf[..n].to_vec()))
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(err)
                            if err.kind() == ErrorKind::TimedOut
                                || err.kind() == ErrorKind::Interrupted =>
                        {
                            continue;
                        }
                        Err(err) => {
                            if !reader_stop.load(Ordering::Relaxed) {
                                tracing::debug!(error = %err, "serial port reader failed");
                                let _ = tx.blocking_send(SessionEvent::Error(err.to_string()));
                                let _ = tx.blocking_send(SessionEvent::Exited(None));
                            }
                            break;
                        }
                    }
                }
            })
            .map_err(|err| {
                GemaError::Protocol(format!("failed to spawn serial reader thread: {err}"))
            })?;

        Ok(Self {
            writer: Mutex::new(Some(Box::new(writer))),
            stop,
            events_rx: Some(rx),
            reader_thread: Some(reader_thread),
        })
    }

    /// Writes outbound bytes to the serial port.
    pub fn write(&self, data: &[u8]) -> Result<(), GemaError> {
        let mut guard = self
            .writer
            .lock()
            .map_err(|_| GemaError::Protocol("serial writer lock poisoned".to_string()))?;
        let writer = guard.as_mut().ok_or(GemaError::ChannelClosed)?;
        writer
            .write_all(data)
            .map_err(|err| GemaError::Protocol(format!("failed to write to serial port: {err}")))?;
        writer
            .flush()
            .map_err(|err| GemaError::Protocol(format!("failed to flush serial port: {err}")))
    }

    /// Receives the next serial session event asynchronously.
    pub async fn recv_event(&mut self) -> Option<SessionEvent> {
        match self.events_rx.as_mut() {
            Some(rx) => rx.recv().await,
            None => None,
        }
    }

    /// Takes ownership of the bounded event receiver.
    pub fn take_receiver(&mut self) -> Option<mpsc::Receiver<SessionEvent>> {
        self.events_rx.take()
    }

    /// Stops the background reader thread and closes the serial session.
    pub fn close(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(mut guard) = self.writer.lock() {
            guard.take();
        }
        drop(self.events_rx.take());
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for SerialSession {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serialport::UsbPortInfo;
    #[cfg(unix)]
    use tokio::time::timeout;

    #[test]
    fn serial_config_validation_enforces_path_and_baud_bounds() {
        let empty = SerialConfig::default();
        assert!(matches!(empty.validate(), Err(GemaError::Validation(_))));

        let low_baud = SerialConfig {
            path: "/dev/ttyUSB0".to_string(),
            baud_rate: 150,
            ..SerialConfig::default()
        };
        assert!(matches!(low_baud.validate(), Err(GemaError::Validation(_))));

        let high_baud = SerialConfig {
            path: "/dev/ttyUSB0".to_string(),
            baud_rate: 5_000_000,
            ..SerialConfig::default()
        };
        assert!(matches!(
            high_baud.validate(),
            Err(GemaError::Validation(_))
        ));

        let valid = SerialConfig {
            path: " /dev/ttyACM0 ".to_string(),
            baud_rate: 115_200,
            ..SerialConfig::default()
        };
        assert!(valid.validate().is_ok());
    }

    #[test]
    fn serial_port_label_formats_usb_and_unknown_ports() {
        let usb = SerialPortType::UsbPort(UsbPortInfo {
            vid: 0x10c4,
            pid: 0xea60,
            serial_number: None,
            manufacturer: Some("Silicon Labs".to_string()),
            product: Some("CP2102 USB to UART".to_string()),
        });
        assert_eq!(
            format_serial_port_label("/dev/ttyUSB0", &usb),
            "/dev/ttyUSB0 (CP2102 USB to UART)"
        );

        assert_eq!(
            format_serial_port_label("/dev/ttyS0", &SerialPortType::Unknown),
            "/dev/ttyS0 (Serial Port)"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn serial_session_reads_writes_and_closes_cleanly() {
        use std::os::unix::net::UnixStream;

        let (local_sock, mut peer_sock) = UnixStream::pair().expect("create unix stream pair");
        local_sock
            .set_read_timeout(Some(PORT_READ_TIMEOUT))
            .expect("set read timeout");
        let writer = local_sock.try_clone().expect("clone writer end");

        let mut session =
            SerialSession::from_read_write(local_sock, writer, 16).expect("create serial session");

        session.write(b"AT\r\n").expect("write command");
        let mut peer_buf = [0u8; 16];
        let n = peer_sock.read(&mut peer_buf).expect("peer read");
        assert_eq!(&peer_buf[..n], b"AT\r\n");

        peer_sock.write_all(b"OK\r\n").expect("peer reply");
        let event = timeout(Duration::from_secs(2), session.recv_event())
            .await
            .expect("event before timeout")
            .expect("some session event");
        assert_eq!(event, SessionEvent::Output(b"OK\r\n".to_vec()));

        session.close();
    }
}
