//! Serial ports (RS-232, USB adapters, console cables): a byte stream once
//! the line settings are applied.

use tokio_serial::{SerialPort, SerialPortBuilderExt, SerialPortType, SerialStream};

use crate::session::LineBreak;
use crate::{Error, Result, Session};

pub use tokio_serial::{DataBits, FlowControl, Parity, StopBits};

/// A device and its line settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SerialOptions {
    /// `/dev/ttyUSB0`, `/dev/cu.usbserial-1`, `COM3`, ...
    pub device: String,
    pub baud: u32,
    pub data_bits: DataBits,
    pub parity: Parity,
    pub stop_bits: StopBits,
    pub flow_control: FlowControl,
}

impl SerialOptions {
    /// `device` at `baud` with the usual 8 data bits, no parity, 1 stop bit
    /// ("8N1") and no flow control.
    pub fn new(device: impl Into<String>, baud: u32) -> Self {
        SerialOptions {
            device: device.into(),
            baud,
            data_bits: DataBits::Eight,
            parity: Parity::None,
            stop_bits: StopBits::One,
            flow_control: FlowControl::None,
        }
    }
}

/// Open the device and start a session over it.
pub async fn open(options: &SerialOptions) -> Result<Session> {
    let stream = tokio_serial::new(&options.device, options.baud)
        .data_bits(options.data_bits)
        .parity(options.parity)
        .stop_bits(options.stop_bits)
        .flow_control(options.flow_control)
        .open_native_async()
        .map_err(|e| serial_error(&options.device, &e))?;
    let line_break: LineBreak<SerialStream> = Box::new(|port, on| {
        let set = if on { port.set_break() } else { port.clear_break() };
        set.map_err(std::io::Error::other)
    });
    Ok(Session::from_stream_with_break(stream, Some(line_break)))
}

/// A serial port found on this machine. Ports order by name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PortInfo {
    /// The name to pass as `SerialOptions::device`.
    pub name: String,
    /// What is known about the hardware; may be empty.
    pub description: String,
}

/// The serial ports of this machine, sorted by name.
pub fn list_ports() -> Result<Vec<PortInfo>> {
    let ports = tokio_serial::available_ports().map_err(|e| serial_error("list", &e))?;
    let mut ports: Vec<PortInfo> = ports
        .into_iter()
        .map(|port| PortInfo { name: port.port_name, description: describe(&port.port_type) })
        .collect();
    ports.sort();
    Ok(ports)
}

fn describe(port_type: &SerialPortType) -> String {
    match port_type {
        SerialPortType::UsbPort(usb) => {
            let names = [usb.manufacturer.as_deref(), usb.product.as_deref()];
            let names: Vec<&str> = names.into_iter().flatten().collect();
            let text = format!("USB {:04x}:{:04x} {}", usb.vid, usb.pid, names.join(" "));
            text.trim_end().to_string()
        }
        SerialPortType::PciPort => "PCI".to_string(),
        SerialPortType::BluetoothPort => "Bluetooth".to_string(),
        SerialPortType::Unknown => String::new(),
    }
}

fn serial_error(device: &str, error: &tokio_serial::Error) -> Error {
    Error::Serial { device: device.to_string(), reason: error.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pty stands in for the cable: the test holds the "device" end.
    #[cfg(unix)]
    #[tokio::test]
    async fn talks_over_a_pty_pair() {
        use crate::{CloseReason, Event};
        use portable_pty::{PtySize, native_pty_system};

        let pair = native_pty_system().openpty(PtySize::default()).unwrap();
        let device = pair.master.tty_name().unwrap();
        let mut device_writer = pair.master.take_writer().unwrap();
        let mut device_reader = pair.master.try_clone_reader().unwrap();

        // macOS sets the speed with an ioctl that only real serial hardware
        // accepts (a pty answers ENOTTY); `serialport` skips it for baud 0.
        let baud = if cfg!(target_os = "macos") { 0 } else { 115_200 };
        let mut options = SerialOptions::new(device.to_str().unwrap(), baud);
        options.data_bits = DataBits::Seven;
        options.parity = Parity::Even;
        options.stop_bits = StopBits::Two;
        options.flow_control = FlowControl::Hardware;
        let mut session = open(&options).await.unwrap();

        // Raw line: no echo and no translation of line endings, either way.
        let sent = b"from the device\r\n";
        device_writer.write_all(sent).unwrap();
        let mut received = Vec::new();
        while received.len() < sent.len() {
            match session.next_event().await {
                Some(Event::Data(data)) => received.extend(data),
                other => panic!("unexpected event: {other:?}"),
            }
        }
        assert_eq!(received, sent);

        assert!(session.send("to the device\n").await);
        let read = move || {
            let mut buf = [0u8; 14];
            device_reader.read_exact(&mut buf).map(|()| (buf, device_reader))
        };
        let (buf, mut device_reader) = tokio::task::spawn_blocking(read).await.unwrap().unwrap();
        assert_eq!(&buf, b"to the device\n");

        // Linux ptys accept a break and do nothing; the port works after it.
        if cfg!(target_os = "linux") {
            assert!(session.send_break().await);
            assert!(session.send("more").await);
            let mut buf = [0u8; 4];
            let read = move || device_reader.read_exact(&mut buf).map(|()| buf);
            let buf = tokio::task::spawn_blocking(read).await.unwrap().unwrap();
            assert_eq!(&buf, b"more");
        }

        assert!(session.close().await);
        assert_eq!(session.next_event().await, Some(Event::Closed(CloseReason::Normal)));
    }

    #[tokio::test]
    async fn missing_device_is_an_error() {
        let options = SerialOptions::new("wharfterm-no-such-serial-device", 9600);
        let error = match open(&options).await {
            Ok(_) => panic!("the device does not exist"),
            Err(error) => error,
        };
        assert!(matches!(error, Error::Serial { .. }));
        assert!(error.to_string().contains("wharfterm-no-such-serial-device"), "{error}");
    }

    #[test]
    fn ports_are_listed_in_order() {
        // What is plugged in is not ours to know; the call must work.
        let ports = list_ports().unwrap();
        assert!(ports.is_sorted_by(|a, b| a.name <= b.name));
    }

    #[test]
    fn eight_n_one_by_default() {
        let options = SerialOptions::new("COM3", 9600);
        assert_eq!((options.device.as_str(), options.baud), ("COM3", 9600));
        assert_eq!(options.data_bits, DataBits::Eight);
        assert_eq!(options.parity, Parity::None);
        assert_eq!(options.stop_bits, StopBits::One);
        assert_eq!(options.flow_control, FlowControl::None);
    }
}
