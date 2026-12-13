//! Minimal RFC 6455 WebSocket client over plain TCP for `lian watch`.
//! Replaces `tokio-tungstenite` + `futures-util` in the CLI binary to save size.

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

const MAX_FRAME_LEN: usize = 16 * 1024 * 1024;

pub struct WsClient {
    stream: BufReader<TcpStream>,
    frag_buf: Vec<u8>,
    in_text_frag: bool,
}

impl WsClient {
    pub async fn connect(ws_url: &str, bearer_token: Option<&str>) -> Result<Self> {
        let rest = if let Some(r) = ws_url.strip_prefix("ws://") {
            r
        } else if ws_url.starts_with("wss://") {
            bail!("TLS WebSocket (wss://) is not supported by `lian watch`");
        } else {
            bail!("Invalid WebSocket URL {ws_url}");
        };

        let (authority, path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, "/"),
        };
        if authority.is_empty() {
            bail!("Invalid WebSocket URL {ws_url}");
        }

        let connect_addr = if authority.starts_with('[') {
            if authority.contains("]:") {
                authority.to_string()
            } else {
                format!("{authority}:80")
            }
        } else if authority.contains(':') {
            authority.to_string()
        } else {
            format!("{authority}:80")
        };

        let tcp = TcpStream::connect(&connect_addr)
            .await
            .with_context(|| format!("Failed to connect WebSocket to {ws_url}"))?;
        let mut stream = BufReader::new(tcp);

        let key = make_ws_key();
        let mut req = format!(
            "GET {path} HTTP/1.1\r\n\
             Host: {authority}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {key}\r\n\
             Sec-WebSocket-Version: 13\r\n"
        );
        if let Some(token) = bearer_token {
            if !token.contains('\r') && !token.contains('\n') {
                req.push_str("Authorization: Bearer ");
                req.push_str(token);
                req.push_str("\r\n");
            }
        }
        req.push_str("\r\n");

        stream
            .get_mut()
            .write_all(req.as_bytes())
            .await
            .with_context(|| format!("Failed writing WebSocket handshake to {ws_url}"))?;

        let mut status_line = String::new();
        let n = stream.read_line(&mut status_line).await?;
        if n == 0 {
            bail!("WebSocket server closed connection before handshake response");
        }
        let status_code = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        if status_code != 101 {
            bail!(
                "WebSocket handshake failed (HTTP {}): {}",
                status_code,
                status_line.trim()
            );
        }

        // Drain response headers up to the blank line without consuming frame bytes.
        let mut line = String::new();
        loop {
            line.clear();
            let read = stream.read_line(&mut line).await?;
            if read == 0 || line == "\r\n" || line == "\n" {
                break;
            }
        }

        Ok(Self {
            stream,
            frag_buf: Vec::new(),
            in_text_frag: false,
        })
    }

    pub async fn next_text(&mut self) -> Result<Option<String>> {
        loop {
            let mut hdr = [0u8; 2];
            match self.stream.read_exact(&mut hdr).await {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
                Err(e) => return Err(e.into()),
            }

            let fin = (hdr[0] & 0x80) != 0;
            let opcode = hdr[0] & 0x0f;
            let masked = (hdr[1] & 0x80) != 0;
            let len7 = hdr[1] & 0x7f;

            let payload_len: usize = match len7 {
                0..=125 => len7 as usize,
                126 => {
                    let mut buf = [0u8; 2];
                    self.stream.read_exact(&mut buf).await?;
                    u16::from_be_bytes(buf) as usize
                }
                _ => {
                    let mut buf = [0u8; 8];
                    self.stream.read_exact(&mut buf).await?;
                    let len64 = u64::from_be_bytes(buf);
                    usize::try_from(len64).context("WebSocket frame length overflow")?
                }
            };

            if payload_len > MAX_FRAME_LEN {
                bail!("WebSocket frame exceeds maximum size ({payload_len} bytes)");
            }

            let mask_key = if masked {
                let mut m = [0u8; 4];
                self.stream.read_exact(&mut m).await?;
                Some(m)
            } else {
                None
            };

            let mut payload = vec![0u8; payload_len];
            if payload_len > 0 {
                self.stream.read_exact(&mut payload).await?;
            }
            if let Some(mask) = mask_key {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= mask[i & 3];
                }
            }

            match opcode {
                0x8 => return Ok(None), // Close
                0x9 => {
                    // Ping -> reply with masked Pong per RFC 6455 client rules
                    self.send_pong(&payload).await?;
                }
                0xA => {} // Pong
                0x1 => {
                    // Text frame
                    if fin {
                        self.in_text_frag = false;
                        self.frag_buf.clear();
                        return Ok(Some(String::from_utf8_lossy(&payload).into_owned()));
                    }
                    self.frag_buf.clear();
                    self.frag_buf.extend_from_slice(&payload);
                    self.in_text_frag = true;
                }
                0x0 => {
                    // Continuation frame
                    if self.in_text_frag {
                        if self.frag_buf.len() + payload.len() > MAX_FRAME_LEN {
                            bail!("Fragmented WebSocket message exceeds maximum size");
                        }
                        self.frag_buf.extend_from_slice(&payload);
                        if fin {
                            self.in_text_frag = false;
                            let bytes = std::mem::take(&mut self.frag_buf);
                            return Ok(Some(String::from_utf8_lossy(&bytes).into_owned()));
                        }
                    }
                }
                0x2 => {
                    // Binary frame ignored by `lian watch`
                    self.in_text_frag = false;
                    self.frag_buf.clear();
                }
                _ => {}
            }
        }
    }

    async fn send_pong(&mut self, payload: &[u8]) -> Result<()> {
        let len = payload.len().min(125);
        let mask: [u8; 4] = [0x4c, 0x69, 0x61, 0x6e];
        let mut frame = Vec::with_capacity(6 + len);
        frame.push(0x8a); // FIN + Pong
        frame.push(0x80 | (len as u8)); // Masked + 7-bit length
        frame.extend_from_slice(&mask);
        for (i, &b) in payload[..len].iter().enumerate() {
            frame.push(b ^ mask[i & 3]);
        }
        self.stream.get_mut().write_all(&frame).await?;
        Ok(())
    }
}

fn make_ws_key() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u128;
    let mixed = nanos ^ (pid.wrapping_shl(64)) ^ 0x4c69_616e_5753_4b65_7921_0000_0000_0001;
    B64.encode(mixed.to_be_bytes())
}
