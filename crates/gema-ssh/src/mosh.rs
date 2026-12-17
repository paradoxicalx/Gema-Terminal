//! Remote `mosh-server` bootstrap over SSH `exec` (supporting multi-hop ProxyJump & proxies).

use std::fmt;
use std::sync::Arc;

use gema_core::GemaError;
use russh::{ChannelMsg, Disconnect};
use zeroize::Zeroizing;

use crate::interactive::{emit_progress, ConnectionStep, SshInteractiveConfig, SshPrompter};
use crate::{connect_handle_via_jumps, disconnect_jump_handles, SshHopConfig};

const MOSH_SERVER_CMD: &str = "mosh-server new -s -c 256 -l LANG=en_US.UTF-8";

/// Connection parameters returned by `mosh-server` to launch local `mosh-client`.
#[derive(Clone)]
pub struct MoshBootstrapInfo {
    pub host: String,
    pub udp_port: u16,
    pub key: Zeroizing<String>,
}

impl fmt::Debug for MoshBootstrapInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MoshBootstrapInfo")
            .field("host", &self.host)
            .field("udp_port", &self.udp_port)
            .field("key", &"[REDACTED]")
            .finish()
    }
}

/// Parses `MOSH CONNECT <port> <22-char-base64-key>` from remote `mosh-server` output.
pub fn parse_mosh_connect(output: &str) -> Option<(u16, Zeroizing<String>)> {
    let words: Vec<&str> = output.split_whitespace().collect();
    for pair in words.windows(4) {
        if pair[0].eq_ignore_ascii_case("MOSH") && pair[1].eq_ignore_ascii_case("CONNECT") {
            let Ok(port) = pair[2].parse::<u16>() else {
                continue;
            };
            if port == 0 {
                continue;
            }
            let key = pair[3];
            if key.len() == 22 && key.bytes().all(is_mosh_key_byte) {
                return Some((port, Zeroizing::new(key.to_string())));
            }
        }
    }
    None
}

fn is_mosh_key_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'/' || b == b'+'
}

/// Connects via SSH (optionally through `jumps`), starts `mosh-server` with `exec`,
/// extracts `MOSH CONNECT <port> <key>`, and tears down the bootstrap SSH connection.
pub async fn bootstrap_mosh_via_jumps(
    jumps: &[SshHopConfig],
    target: &SshInteractiveConfig,
    prompter: &Arc<dyn SshPrompter>,
) -> Result<MoshBootstrapInfo, GemaError> {
    let (handle, mut jump_handles, _remote_forwards) =
        connect_handle_via_jumps(jumps, target, prompter).await?;

    emit_progress(
        target.progress_tx.as_ref(),
        ConnectionStep::OpeningShell,
        "Launching remote mosh-server…",
    );

    let channel = match handle.channel_open_session().await {
        Ok(channel) => channel,
        Err(err) => {
            let _ = handle
                .disconnect(Disconnect::ByApplication, "Mosh exec open failed", "")
                .await;
            disconnect_jump_handles(&mut jump_handles).await;
            return Err(GemaError::Ssh(format!(
                "Failed to open SSH session channel for Mosh: {err}"
            )));
        }
    };

    if let Err(err) = channel.exec(true, MOSH_SERVER_CMD).await {
        let _ = channel.close().await;
        let _ = handle
            .disconnect(Disconnect::ByApplication, "Mosh exec failed", "")
            .await;
        disconnect_jump_handles(&mut jump_handles).await;
        return Err(GemaError::Ssh(format!(
            "Failed to execute remote mosh-server: {err}"
        )));
    }

    let (mut read_half, write_half) = channel.split();
    let mut combined = String::new();
    let mut stderr_only = String::new();
    let mut parsed = None;

    while let Some(msg) = read_half.wait().await {
        match msg {
            ChannelMsg::Data { data } => {
                let text = String::from_utf8_lossy(&data);
                combined.push_str(&text);
                if let Some((udp_port, key)) = parse_mosh_connect(&combined) {
                    parsed = Some((udp_port, key));
                    break;
                }
            }
            ChannelMsg::ExtendedData { data, ext: _ } => {
                let text = String::from_utf8_lossy(&data);
                stderr_only.push_str(&text);
                combined.push_str(&text);
                if let Some((udp_port, key)) = parse_mosh_connect(&combined) {
                    parsed = Some((udp_port, key));
                    break;
                }
            }
            ChannelMsg::Eof | ChannelMsg::Close => break,
            _ => {}
        }
    }

    let _ = write_half.close().await;
    let _ = handle
        .disconnect(Disconnect::ByApplication, "Mosh bootstrap complete", "")
        .await;
    disconnect_jump_handles(&mut jump_handles).await;

    match parsed {
        Some((udp_port, key)) => {
            emit_progress(
                target.progress_tx.as_ref(),
                ConnectionStep::Ready,
                format!("Mosh server ready on UDP port {udp_port}"),
            );
            Ok(MoshBootstrapInfo {
                host: target.connection.host.clone(),
                udp_port,
                key,
            })
        }
        None => {
            let detail = if !stderr_only.trim().is_empty() {
                stderr_only.trim().to_string()
            } else if !combined.trim().is_empty() {
                combined.trim().to_string()
            } else {
                "Remote mosh-server did not return a MOSH CONNECT session".to_string()
            };
            Err(GemaError::Ssh(format!(
                "Failed to start mosh-server on remote host: {detail}"
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mosh_connect_banner_and_redacts_key_debug() {
        let output = "Welcome banner\nMOSH CONNECT 60001 AbCdEfGhIjKlMnOpQrSt12\n";
        let (port, key) = parse_mosh_connect(output).expect("should parse valid connect banner");
        assert_eq!(port, 60001);
        assert_eq!(key.as_str(), "AbCdEfGhIjKlMnOpQrSt12");

        let info = MoshBootstrapInfo {
            host: "box.example".to_string(),
            udp_port: port,
            key,
        };
        let dbg = format!("{info:?}");
        assert!(!dbg.contains("AbCdEfGhIjKlMnOpQrSt12"));
        assert!(dbg.contains("[REDACTED]"));

        assert!(parse_mosh_connect("MOSH CONNECT 0 AbCdEfGhIjKlMnOpQrSt12").is_none());
        assert!(parse_mosh_connect("MOSH CONNECT 60001 tooshort").is_none());
        assert!(parse_mosh_connect("no connect here").is_none());
    }
}
