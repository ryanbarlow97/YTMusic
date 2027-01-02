//! How messages go to a device and back: a length, then a protobuf with names, a topic and JSON.
//! The fields are those of `cast_channel.proto` in Chromium's Open Screen library.

use serde_json::Value;
use std::io;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_native_tls::TlsStream;
use ytmusic_core::CastDevice;

const CONNECT_WITHIN: Duration = Duration::from_secs(5);
/// Devices send 64 KB at most.
const LONGEST: usize = 1 << 20;
const US: &str = "sender-0";

pub struct Message {
    pub from: String,
    pub topic: String,
    pub says: Value,
}

/// A connection that is open.
pub struct Link<S> {
    write: WriteHalf<S>,
    /// Ends with the connection.
    pub heard: mpsc::Receiver<Message>,
    reads: JoinHandle<()>,
}

impl<S: AsyncRead + AsyncWrite + Send + 'static> Link<S> {
    pub fn new(stream: S) -> Self {
        let (mut read, write) = tokio::io::split(stream);
        let (tell, heard) = mpsc::channel(32);
        let reads = tokio::spawn(async move {
            loop {
                match receive(&mut read).await {
                    Ok(Some(message)) => {
                        if tell.send(message).await.is_err() {
                            break;
                        }
                    }
                    Ok(None) => {}
                    Err(why) => {
                        tracing::info!("the device hung up: {why}");
                        break;
                    }
                }
            }
        });
        Self {
            write,
            heard,
            reads,
        }
    }

    pub async fn send(&mut self, to: &str, topic: &str, says: &Value) -> io::Result<()> {
        self.write.write_all(&packed(US, to, topic, says)).await?;
        self.write.flush().await
    }
}

impl<S> Drop for Link<S> {
    fn drop(&mut self) {
        self.reads.abort();
    }
}

/// Devices sign their certificates themselves, so there is nothing to check.
pub async fn dial(device: &CastDevice) -> io::Result<TlsStream<TcpStream>> {
    let address = (device.address, device.port);
    let connect = async {
        let stream = TcpStream::connect(address).await?;
        stream.set_nodelay(true)?;
        let tls = native_tls::TlsConnector::builder()
            .danger_accept_invalid_certs(true)
            .danger_accept_invalid_hostnames(true)
            .use_sni(false)
            .build()
            .map_err(io::Error::other)?;
        let tls = tokio_native_tls::TlsConnector::from(tls);
        let name = device.address.to_string();
        tls.connect(&name, stream).await.map_err(io::Error::other)
    };
    let connected = tokio::time::timeout(CONNECT_WITHIN, connect).await;
    connected.unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

/// Nothing if it was no message with JSON in it.
pub async fn receive(read: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<Message>> {
    let length = read.read_u32().await? as usize;
    if length > LONGEST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; length];
    read.read_exact(&mut bytes).await?;
    Ok(unpacked(&bytes))
}

pub fn packed(from: &str, to: &str, topic: &str, says: &Value) -> Vec<u8> {
    let mut all = vec![0; 4];
    // The version of the protocol
    all.extend([1 << 3, 0]);
    for (field, text) in [(2, from), (3, to), (4, topic)] {
        put(&mut all, field, text);
    }
    // That it is text
    all.extend([5 << 3, 0]);
    put(&mut all, 6, &says.to_string());
    let length = (all.len() - 4) as u32;
    all[..4].copy_from_slice(&length.to_be_bytes());
    all
}

fn put(all: &mut Vec<u8>, field: u8, text: &str) {
    all.push(field << 3 | 2);
    let mut length = text.len();
    while length >= 0x80 {
        all.push(length as u8 | 0x80);
        length >>= 7;
    }
    all.push(length as u8);
    all.extend(text.as_bytes());
}

fn unpacked(mut bytes: &[u8]) -> Option<Message> {
    let (mut from, mut topic, mut says) = (None, None, None);
    while !bytes.is_empty() {
        let key = number(&mut bytes)?;
        let length = match key & 7 {
            0 => {
                number(&mut bytes)?;
                continue;
            }
            1 => 8,
            2 => usize::try_from(number(&mut bytes)?).ok()?,
            5 => 4,
            _ => return None,
        };
        let value;
        (value, bytes) = bytes.split_at_checked(length)?;
        let text = || String::from_utf8_lossy(value).into_owned();
        match key >> 3 {
            2 => from = Some(text()),
            4 => topic = Some(text()),
            6 => says = serde_json::from_slice(value).ok(),
            _ => {}
        }
    }
    Some(Message {
        from: from?,
        topic: topic?,
        says: says?,
    })
}

fn number(bytes: &mut &[u8]) -> Option<u64> {
    let mut number = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        number |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(number);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn a_message_arrives_as_it_was_sent() {
        let says = json!({ "type": "LOAD", "title": "ö".repeat(5_000) });
        let bytes = packed("sender-0", "receiver-0", "urn:x-cast:media", &says);
        let message = receive(&mut &bytes[..]).await.unwrap().unwrap();
        assert_eq!(message.from, "sender-0");
        assert_eq!(message.topic, "urn:x-cast:media");
        assert_eq!(message.says, says);
    }

    #[test]
    fn broken_messages_are_left_out() {
        let bytes = packed("a", "b", "c", &json!({}));
        for end in 4..bytes.len() {
            assert!(unpacked(&bytes[4..end]).is_none());
        }
        assert!(unpacked(&[0xff; 12]).is_none());
        assert!(unpacked(&[2 << 3 | 2, 0xff, 0xff, 0xff, 0xff, 0x0f]).is_none());
    }
}
