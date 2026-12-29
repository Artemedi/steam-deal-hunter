//! Native Steam Desktop Client integration via Chrome DevTools Protocol (CDP).
//!
//! Connects directly to Steam's local CEF debugger (`127.0.0.1:8080`, enabled via
//! `.cef-enable-remote-debugging` in the Steam directory), creates an isolated
//! JavaScript execution world (`Page.createIsolatedWorld`) on `store.steampowered.com`
//! tabs, binds an in-process RPC channel (`Runtime.addBinding`), and renders the
//! shared Shadow DOM price card (`extension/shared.js` + `extension/content.js`).
//!
//! Security properties:
//! - Hardcoded loopback (`127.0.0.1`) CDP endpoint; remote/non-loopback WebSocket URLs are rejected.
//! - Runs strictly inside an isolated world (`grantUniveralAccess: false`), so page scripts on
//!   `store.steampowered.com` can neither access `__sdh_cdp_send` nor observe responses.
//! - Zero Bearer tokens are ever injected into any JavaScript context.
//! - External links opened via `SDH_OPEN_EXTERNAL` enforce strict `http`/`https` URL validation
//!   and invoke OS handlers without `cmd.exe` shell interpolation.

use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::net::{SocketAddr, TcpListener as StdTcpListener, TcpStream as StdTcpStream};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch, Notify, RwLock};
use url::Url;

use crate::api::{err_resp, AppState};
use crate::api_ext::{core_ext_add_wishlist, core_ext_lookup, core_ext_search};
use crate::db::settings::{clamp_cdp_port, DEFAULT_STEAM_CDP_PORT};
use crate::db::Database;
use crate::logging::{log_msg, LogLevel};
use crate::service::DealHunterService;

/// Official file checked by `steamui.so` / `steam.exe` to enable CEF remote debugging.
pub const CEF_DEBUG_FLAG_FILE: &str = ".cef-enable-remote-debugging";
/// Marker header placed in `~/.local/share/applications/steam.desktop` when created by SDH.
pub const SDH_DESKTOP_MARKER: &str = "# X-SDH-Managed-Launcher=true";
/// Isolated execution world name created inside Steam Store frames.
pub const ISOLATED_WORLD_NAME: &str = "sdh_steam_companion";
/// CDP binding function exposed exclusively inside [`ISOLATED_WORLD_NAME`].
pub const CDP_BINDING_NAME: &str = "__sdh_cdp_send";
/// Maximum incoming WebSocket frame or reassembled message size (4 MB).
const MAX_WS_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
/// Poll interval while Steam Client integration is enabled.
const CDP_POLL_INTERVAL_MS: u64 = 1800;

const SHARED_JS: &str = include_str!("../extension/shared.js");
const CONTENT_JS: &str = include_str!("../extension/content.js");

const STEAM_CDP_SHIM_JS: &str = r#"
(function () {
  'use strict';
  if (globalThis.__SDH_STEAM_SHIM_INSTALLED__) return;
  globalThis.__SDH_STEAM_SHIM_INSTALLED__ = true;
  globalThis.__SDH_IS_STEAM_CLIENT__ = true;

  let seq = 0;
  const pending = new Map();

  globalThis.__sdh_cdp_recv = function (reqId, payload) {
    const entry = pending.get(reqId);
    if (!entry) return;
    pending.delete(reqId);
    clearTimeout(entry.timer);
    entry.resolve(payload);
  };

  function sendMessage(msg) {
    return new Promise((resolve) => {
      const sendFn = globalThis.__sdh_cdp_send;
      if (typeof sendFn !== 'function') {
        resolve({ ok: false, code: 'OFFLINE', error: 'Мост SDH CEF не инициализирован.' });
        return;
      }
      seq += 1;
      const reqId = 'sdh_' + Date.now() + '_' + seq;
      const timeoutMs = msg && msg.type === 'SDH_SEARCH' ? 50000 : 10000;
      const timer = setTimeout(() => {
        pending.delete(reqId);
        resolve({ ok: false, code: 'TIMEOUT', error: 'Таймаут ответа локального SDH.' });
      }, timeoutMs);
      pending.set(reqId, { resolve, timer });
      try {
        sendFn(JSON.stringify({ reqId, msg }));
      } catch (err) {
        pending.delete(reqId);
        clearTimeout(timer);
        resolve({ ok: false, code: 'ERROR', error: String((err && err.message) || err) });
      }
    });
  }

  globalThis.browser = {
    runtime: { sendMessage },
  };
})();
"#;

/// Build the full JavaScript payload evaluated inside Steam's isolated world.
pub fn build_steam_inject_bundle() -> String {
    let mut out =
        String::with_capacity(STEAM_CDP_SHIM_JS.len() + SHARED_JS.len() + CONTENT_JS.len() + 16);
    out.push_str(STEAM_CDP_SHIM_JS);
    out.push('\n');
    out.push_str(SHARED_JS);
    out.push('\n');
    out.push_str(CONTENT_JS);
    out
}

// ============================================================================
// Pure-Rust SHA-1 + Base64 + RFC 6455 WebSocket Client (zero external deps)
// ============================================================================

/// Compute a 160-bit FIPS 180-4 SHA-1 digest (used strictly for RFC 6455 `Sec-WebSocket-Accept`).
pub fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, &word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

/// Encode bytes as standard padded RFC 4648 Base64.
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Compute the expected RFC 6455 `Sec-WebSocket-Accept` value for `sec_key`.
///
/// ```
/// assert_eq!(
///     steam_deal_hunter::steam_client::compute_ws_accept("dGhlIHNhbXBsZSBub25jZQ=="),
///     "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
/// );
/// ```
pub fn compute_ws_accept(sec_key: &str) -> String {
    let mut raw = String::with_capacity(sec_key.len() + 36);
    raw.push_str(sec_key.trim());
    raw.push_str("258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    base64_encode(&sha1_digest(raw.as_bytes()))
}

/// Encode a single client-to-server masked WebSocket frame (`FIN = 1`).
pub fn encode_masked_ws_frame(opcode: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let len = payload.len();
    let hdr_len = if len <= 125 {
        6
    } else if len <= 65535 {
        8
    } else {
        14
    };
    let mut frame = Vec::with_capacity(hdr_len + len);
    frame.push(0x80 | (opcode & 0x0F));
    if len <= 125 {
        frame.push(0x80 | (len as u8));
    } else if len <= 65535 {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    for (i, &b) in payload.iter().enumerate() {
        frame.push(b ^ mask[i & 3]);
    }
    frame
}

fn find_crlf_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

#[derive(Clone)]
struct WsWriterHandle {
    inner: Arc<tokio::sync::Mutex<OwnedWriteHalf>>,
}

impl WsWriterHandle {
    async fn send_masked_frame(&self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mut mask = [0u8; 4];
        getrandom::fill(&mut mask).map_err(|e| format!("CSPRNG error: {e}"))?;
        let raw = encode_masked_ws_frame(opcode, payload, mask);
        let mut guard = self.inner.lock().await;
        guard
            .write_all(&raw)
            .await
            .map_err(|e| format!("WS write error: {e}"))?;
        guard
            .flush()
            .await
            .map_err(|e| format!("WS flush error: {e}"))?;
        Ok(())
    }

    async fn send_text(&self, text: &str) -> Result<(), String> {
        self.send_masked_frame(0x1, text.as_bytes()).await
    }

    async fn send_pong(&self, payload: &[u8]) -> Result<(), String> {
        let trimmed = if payload.len() > 125 {
            &payload[..125]
        } else {
            payload
        };
        self.send_masked_frame(0xA, trimmed).await
    }

    async fn send_close(&self) {
        let _ = self.send_masked_frame(0x8, &[]).await;
    }
}

struct WsReader {
    rd: OwnedReadHalf,
    buf: Vec<u8>,
    pos: usize,
}

impl WsReader {
    async fn read_exact_bytes(&mut self, n: usize) -> Result<Vec<u8>, String> {
        while self.buf.len().saturating_sub(self.pos) < n {
            if self.pos > 16384 {
                self.buf.drain(0..self.pos);
                self.pos = 0;
            }
            let mut tmp = [0u8; 8192];
            let got = self
                .rd
                .read(&mut tmp)
                .await
                .map_err(|e| format!("WS read error: {e}"))?;
            if got == 0 {
                return Err("WS EOF".to_string());
            }
            self.buf.extend_from_slice(&tmp[..got]);
        }
        let end = self.pos + n;
        let out = self.buf[self.pos..end].to_vec();
        self.pos = end;
        if self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        }
        Ok(out)
    }

    async fn next_frame(&mut self) -> Result<(bool, u8, Vec<u8>), String> {
        let hdr = self.read_exact_bytes(2).await?;
        let fin = (hdr[0] & 0x80) != 0;
        let opcode = hdr[0] & 0x0F;
        let masked = (hdr[1] & 0x80) != 0;
        let len7 = (hdr[1] & 0x7F) as usize;

        let len = if len7 == 126 {
            let ext = self.read_exact_bytes(2).await?;
            u16::from_be_bytes([ext[0], ext[1]]) as usize
        } else if len7 == 127 {
            let ext = self.read_exact_bytes(8).await?;
            let raw_u64 = u64::from_be_bytes([
                ext[0], ext[1], ext[2], ext[3], ext[4], ext[5], ext[6], ext[7],
            ]);
            if raw_u64 > (MAX_WS_MESSAGE_BYTES as u64) {
                return Err(format!("WS frame exceeds safety limit ({raw_u64} bytes)"));
            }
            raw_u64 as usize
        } else {
            len7
        };

        if len > MAX_WS_MESSAGE_BYTES {
            return Err(format!("WS frame exceeds safety limit ({len} bytes)"));
        }

        let mask = if masked {
            let m = self.read_exact_bytes(4).await?;
            Some([m[0], m[1], m[2], m[3]])
        } else {
            None
        };

        let mut payload = self.read_exact_bytes(len).await?;
        if let Some(m) = mask {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i & 3];
            }
        }
        Ok((fin, opcode, payload))
    }

    async fn next_text_message(
        &mut self,
        writer: &WsWriterHandle,
    ) -> Result<Option<String>, String> {
        let mut msg_buf: Vec<u8> = Vec::new();
        let mut in_fragment = false;

        loop {
            let (fin, opcode, payload) = self.next_frame().await?;
            match opcode {
                0x8 => return Ok(None), // Close
                0x9 => {
                    // Ping -> Pong
                    let _ = writer.send_pong(&payload).await;
                }
                0xA => {} // Pong
                0x1 | 0x2 => {
                    if in_fragment {
                        return Err("Unexpected new WS data frame during fragmentation".into());
                    }
                    if fin {
                        return String::from_utf8(payload)
                            .map(Some)
                            .map_err(|e| format!("Invalid UTF-8 in WS frame: {e}"));
                    }
                    msg_buf.extend_from_slice(&payload);
                    in_fragment = true;
                }
                0x0 => {
                    if !in_fragment {
                        return Err("Unexpected WS continuation frame".into());
                    }
                    if msg_buf.len().saturating_add(payload.len()) > MAX_WS_MESSAGE_BYTES {
                        return Err("Fragmented WS message exceeds 4 MB safety limit".into());
                    }
                    msg_buf.extend_from_slice(&payload);
                    if fin {
                        return String::from_utf8(msg_buf)
                            .map(Some)
                            .map_err(|e| format!("Invalid UTF-8 in fragmented WS message: {e}"));
                    }
                }
                other => return Err(format!("Unsupported WS opcode {other}")),
            }
        }
    }
}

async fn connect_loopback_ws(
    port: u16,
    path_and_query: &str,
) -> Result<(WsReader, WsWriterHandle), String> {
    let stream = tokio::time::timeout(
        Duration::from_secs(3),
        TcpStream::connect(("127.0.0.1", port)),
    )
    .await
    .map_err(|_| format!("Таймаут подключения к 127.0.0.1:{port}"))?
    .map_err(|e| format!("Ошибка подключения к 127.0.0.1:{port}: {e}"))?;
    let _ = stream.set_nodelay(true);
    let (mut rd, mut wr) = stream.into_split();

    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|e| format!("CSPRNG error: {e}"))?;
    let sec_key = base64_encode(&nonce);
    let expected_accept = compute_ws_accept(&sec_key);

    let req = format!(
        "GET {path_and_query} HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {sec_key}\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    wr.write_all(req.as_bytes())
        .await
        .map_err(|e| format!("WS handshake write failed: {e}"))?;
    wr.flush()
        .await
        .map_err(|e| format!("WS handshake flush failed: {e}"))?;

    let mut raw_hdr = Vec::with_capacity(512);
    let hdr_end = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(idx) = find_crlf_crlf(&raw_hdr) {
                return Ok::<usize, String>(idx);
            }
            if raw_hdr.len() > 16384 {
                return Err("WS handshake headers exceeded 16 KB".to_string());
            }
            let mut chunk = [0u8; 2048];
            let n = rd
                .read(&mut chunk)
                .await
                .map_err(|e| format!("WS handshake read failed: {e}"))?;
            if n == 0 {
                return Err("WS handshake closed prematurely".to_string());
            }
            raw_hdr.extend_from_slice(&chunk[..n]);
        }
    })
    .await
    .map_err(|_| "WS handshake timed out".to_string())??;

    let hdr_text = String::from_utf8_lossy(&raw_hdr[..hdr_end]);
    let mut lines = hdr_text.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    if !status_line.starts_with("HTTP/1.1 101") {
        return Err(format!("WS upgrade rejected: {status_line}"));
    }

    let mut accept_ok = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("sec-websocket-accept") && v.trim() == expected_accept
            {
                accept_ok = true;
            }
        }
    }
    if !accept_ok {
        return Err("Invalid or missing Sec-WebSocket-Accept in WS handshake".to_string());
    }

    let leftover = raw_hdr[hdr_end + 4..].to_vec();
    let reader = WsReader {
        rd,
        buf: leftover,
        pos: 0,
    };
    let writer = WsWriterHandle {
        inner: Arc::new(tokio::sync::Mutex::new(wr)),
    };
    Ok((reader, writer))
}

// ============================================================================
// Free Port Allocator, Steam Logs Diagnostics & Desktop Launcher Management
// ============================================================================

/// Return `true` when `127.0.0.1:{port}` has NO active listener (including `0.0.0.0` / `[::]`)
/// and can be bound immediately by Steam's `steamwebhelper`.
pub fn is_loopback_port_free(port: u16) -> bool {
    if port < 1024 {
        return false;
    }
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    if StdTcpStream::connect_timeout(&addr, Duration::from_millis(60)).is_ok() {
        return false;
    }
    StdTcpListener::bind(addr).is_ok()
}

/// Pick a guaranteed-free loopback TCP port for Steam CEF (`-devtools-port`),
/// preferring `preferred` (if `!= 8080` and free) or scanning `28765..=28825`.
pub fn find_free_loopback_port(preferred: u16) -> u16 {
    if preferred >= 1024 && preferred != 8080 && is_loopback_port_free(preferred) {
        return preferred;
    }
    for candidate in DEFAULT_STEAM_CDP_PORT..=DEFAULT_STEAM_CDP_PORT.saturating_add(60) {
        if is_loopback_port_free(candidate) {
            return candidate;
        }
    }
    StdTcpListener::bind(("127.0.0.1", 0))
        .ok()
        .and_then(|l| l.local_addr().ok().map(|a| a.port()))
        .unwrap_or(DEFAULT_STEAM_CDP_PORT)
}

/// Diagnostic snapshot parsed from Steam's `logs/webhelper.txt` and `logs/cef_log.txt`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SteamCefLogDiag {
    pub webhelper_pid: Option<u32>,
    pub launched_debug_port: Option<u16>,
    pub port_conflict_in_log: bool,
}

fn read_file_tail_lossy(path: &Path, max_bytes: u64) -> Option<String> {
    let mut f = fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(max_bytes);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::with_capacity((len - start) as usize);
    f.read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Parse `webhelper.txt` and `cef_log.txt` strings for the latest `steamwebhelper` PID,
/// `--remote-debugging-port=<N>`, and `bind() failed: Address already in use`.
pub fn parse_steam_cef_log_tails(webhelper_tail: &str, cef_log_tail: &str) -> SteamCefLogDiag {
    let mut diag = SteamCefLogDiag::default();
    for line in webhelper_tail.lines().rev() {
        if let Some(rest) = line.split("Startup - webhelper launched pid:").nth(1) {
            let trimmed = rest.trim_start();
            let pid_str: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
            diag.webhelper_pid = pid_str.parse::<u32>().ok();
            if let Some(port_part) = line.split("--remote-debugging-port=").nth(1) {
                let p_str: String = port_part
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                diag.launched_debug_port = p_str.parse::<u16>().ok();
            }
            break;
        }
    }

    if let Some(pid) = diag.webhelper_pid {
        let prefix = format!("[{pid}:");
        diag.port_conflict_in_log =
            cef_log_tail.lines().rev().take(120).any(|l| {
                l.contains(&prefix) && l.contains("bind() failed: Address already in use")
            });
    }
    diag
}

/// Inspect Steam's `logs/webhelper.txt` and `logs/cef_log.txt` across detected Steam roots.
pub fn inspect_steam_cef_logs(dirs: &[PathBuf]) -> SteamCefLogDiag {
    for dir in dirs {
        let wh = read_file_tail_lossy(&dir.join("logs/webhelper.txt"), 32 * 1024);
        let cef = read_file_tail_lossy(&dir.join("logs/cef_log.txt"), 24 * 1024);
        if wh.is_some() || cef.is_some() {
            return parse_steam_cef_log_tails(
                wh.as_deref().unwrap_or(""),
                cef.as_deref().unwrap_or(""),
            );
        }
    }
    SteamCefLogDiag::default()
}

fn strip_sdh_flags_from_exec_args(cmd: &str) -> Vec<String> {
    let tokens: Vec<&str> = cmd.split_whitespace().collect();
    let mut clean = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i];
        if t == "-cef-enable-debugging" {
            i += 1;
            continue;
        }
        if t == "-devtools-port" {
            i += 1;
            if i < tokens.len() && tokens[i].chars().all(|c| c.is_ascii_digit()) {
                i += 1;
            }
            continue;
        }
        if t.starts_with("-devtools-port=") {
            i += 1;
            continue;
        }
        clean.push(t.to_string());
        i += 1;
    }
    clean
}

fn patch_exec_command(cmd: &str, port: u16) -> String {
    let tokens = strip_sdh_flags_from_exec_args(cmd);
    if tokens.is_empty() {
        return cmd.to_string();
    }
    // Find insertion index right after the target executable (or flatpak app ID)
    let mut insert_after = 0;
    let first_base = tokens[0].rsplit('/').next().unwrap_or(&tokens[0]);
    if first_base == "env" {
        insert_after = 1;
        while insert_after < tokens.len() && tokens[insert_after].contains('=') {
            insert_after += 1;
        }
        if insert_after >= tokens.len() {
            insert_after = 0;
        }
    } else if first_base == "flatpak" {
        if let Some(pos) = tokens.iter().position(|t| t == "com.valvesoftware.Steam") {
            insert_after = pos;
        }
    }

    let mut out = Vec::with_capacity(tokens.len() + 3);
    for (idx, tok) in tokens.into_iter().enumerate() {
        out.push(tok);
        if idx == insert_after {
            out.push("-cef-enable-debugging".to_string());
            out.push("-devtools-port".to_string());
            out.push(port.to_string());
        }
    }
    out.join(" ")
}

/// Patch all `Exec=` lines in a `.desktop` file to pass `-cef-enable-debugging -devtools-port {port}`.
pub fn patch_desktop_entry_content(raw: &str, port: u16, mark_managed: bool) -> String {
    let mut lines_out = Vec::new();
    let already_marked = raw.lines().any(|l| l.trim() == SDH_DESKTOP_MARKER);
    if mark_managed && !already_marked {
        lines_out.push(SDH_DESKTOP_MARKER.to_string());
    }
    for line in raw.lines() {
        if let Some(cmd) = line.strip_prefix("Exec=") {
            lines_out.push(format!("Exec={}", patch_exec_command(cmd, port)));
        } else {
            lines_out.push(line.to_string());
        }
    }
    lines_out.push(String::new());
    lines_out.join("\n")
}

/// Remove `-cef-enable-debugging` and `-devtools-port <port>` from all `Exec=` lines in a `.desktop` file.
pub fn unpatch_desktop_entry_content(raw: &str) -> String {
    let mut lines_out = Vec::new();
    for line in raw.lines() {
        if line.trim() == SDH_DESKTOP_MARKER {
            continue;
        }
        if let Some(cmd) = line.strip_prefix("Exec=") {
            let clean = strip_sdh_flags_from_exec_args(cmd).join(" ");
            lines_out.push(format!("Exec={clean}"));
        } else {
            lines_out.push(line.to_string());
        }
    }
    lines_out.push(String::new());
    lines_out.join("\n")
}

/// Extract the configured `-devtools-port` from a `.desktop` file's `Exec=` line, if present.
pub fn extract_devtools_port_from_desktop(raw: &str) -> Option<u16> {
    for line in raw.lines() {
        let Some(cmd) = line.strip_prefix("Exec=") else {
            continue;
        };
        let tokens: Vec<&str> = cmd.split_whitespace().collect();
        for pair in tokens.windows(2) {
            if pair[0] == "-devtools-port" {
                if let Ok(p) = pair[1].parse::<u16>() {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn user_applications_dir() -> Option<PathBuf> {
    if let Ok(custom) = env::var("SDH_APPLICATIONS_DIR") {
        let t = custom.trim();
        if !t.is_empty() {
            return Some(PathBuf::from(t));
        }
    }
    if let Ok(xdg) = env::var("XDG_DATA_HOME") {
        let t = xdg.trim();
        if !t.is_empty() {
            return Some(PathBuf::from(t).join("applications"));
        }
    }
    env::var("HOME")
        .ok()
        .filter(|h| !h.trim().is_empty())
        .map(|h| PathBuf::from(h).join(".local/share/applications"))
}

fn system_steam_desktop_candidates() -> Vec<PathBuf> {
    let mut out = vec![
        PathBuf::from("/usr/share/applications/steam.desktop"),
        PathBuf::from("/usr/local/share/applications/steam.desktop"),
        PathBuf::from(
            "/var/lib/flatpak/exports/share/applications/com.valvesoftware.Steam.desktop",
        ),
    ];
    if let Ok(home) = env::var("HOME") {
        out.push(PathBuf::from(home).join(
            ".local/share/flatpak/exports/share/applications/com.valvesoftware.Steam.desktop",
        ));
    }
    out
}

fn inspect_desktop_launcher() -> (bool, Option<u16>, Option<String>) {
    let Some(app_dir) = user_applications_dir() else {
        return (false, None, None);
    };
    for fname in ["steam.desktop", "com.valvesoftware.Steam.desktop"] {
        let p = app_dir.join(fname);
        if let Ok(raw) = fs::read_to_string(&p) {
            if let Some(port) = extract_devtools_port_from_desktop(&raw) {
                return (true, Some(port), Some(p.to_string_lossy().into_owned()));
            }
        }
    }
    (false, None, None)
}

/// Configure `~/.local/share/applications/steam.desktop` (and existing `~/.config/autostart/steam.desktop`)
/// on Linux so launching Steam from the desktop menu always passes `-cef-enable-debugging -devtools-port {port}`.
pub fn configure_steam_desktop_launcher(port: u16) -> Result<Option<String>, String> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = port;
        return Ok(None);
    }
    #[cfg(target_os = "linux")]
    {
        let Some(app_dir) = user_applications_dir() else {
            return Ok(None);
        };
        let local_steam = app_dir.join("steam.desktop");
        let (source_raw, target_path, mark_managed) = if local_steam.is_file() {
            let raw = fs::read_to_string(&local_steam)
                .map_err(|e| format!("Не удалось прочитать {}: {e}", local_steam.display()))?;
            let managed = raw.lines().any(|l| l.trim() == SDH_DESKTOP_MARKER);
            (raw, local_steam, managed)
        } else if let Some(sys_path) = system_steam_desktop_candidates()
            .into_iter()
            .find(|p| p.is_file())
        {
            let fname = sys_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("steam.desktop");
            let raw = fs::read_to_string(&sys_path)
                .map_err(|e| format!("Не удалось прочитать {}: {e}", sys_path.display()))?;
            (raw, app_dir.join(fname), true)
        } else {
            return Ok(None);
        };

        fs::create_dir_all(&app_dir)
            .map_err(|e| format!("Не удалось создать {}: {e}", app_dir.display()))?;
        let patched = patch_desktop_entry_content(&source_raw, port, mark_managed);
        fs::write(&target_path, patched)
            .map_err(|e| format!("Не удалось записать {}: {e}", target_path.display()))?;

        // Also patch user autostart steam.desktop if the user already has Steam autostart enabled
        if let Ok(home) = env::var("HOME") {
            let autostart = PathBuf::from(home).join(".config/autostart/steam.desktop");
            if autostart.is_file() {
                if let Ok(raw_auto) = fs::read_to_string(&autostart) {
                    let _ = fs::write(
                        &autostart,
                        patch_desktop_entry_content(&raw_auto, port, false),
                    );
                }
            }
        }

        let _ = std::process::Command::new("update-desktop-database")
            .arg(&app_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();

        Ok(Some(target_path.to_string_lossy().into_owned()))
    }
}

/// Remove SDH's `-devtools-port` override from `~/.local/share/applications/steam.desktop`.
pub fn remove_steam_desktop_launcher() {
    let Some(app_dir) = user_applications_dir() else {
        return;
    };
    for fname in ["steam.desktop", "com.valvesoftware.Steam.desktop"] {
        let p = app_dir.join(fname);
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        if raw.lines().any(|l| l.trim() == SDH_DESKTOP_MARKER) {
            let _ = fs::remove_file(&p);
        } else if extract_devtools_port_from_desktop(&raw).is_some() {
            let _ = fs::write(&p, unpatch_desktop_entry_content(&raw));
        }
    }
    if let Ok(home) = env::var("HOME") {
        let autostart = PathBuf::from(home).join(".config/autostart/steam.desktop");
        if let Ok(raw) = fs::read_to_string(&autostart) {
            if extract_devtools_port_from_desktop(&raw).is_some() {
                let _ = fs::write(&autostart, unpatch_desktop_entry_content(&raw));
            }
        }
    }
}

/// Summary of local Steam installation directories, `.cef-enable-remote-debugging`, and desktop launcher state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CefFlagStatus {
    pub steam_detected: bool,
    pub cef_flag_present: bool,
    pub steam_dirs: Vec<String>,
    pub flag_paths: Vec<String>,
    pub launcher_configured: bool,
    pub launcher_port: Option<u16>,
    pub launcher_path: Option<String>,
}

fn looks_like_steam_root(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    const MARKERS: &[&str] = &[
        "steam.sh",
        "steam.exe",
        "steamapps",
        "ubuntu12_32",
        "linux64",
        "clientui",
        "package",
        "Steam.AppBundle",
    ];
    MARKERS.iter().any(|m| dir.join(m).exists())
}

/// Discover local Steam installation roots across Linux (native, symlinked, Flatpak, Snap),
/// Windows, macOS, and optional `SDH_STEAM_DIR` override.
pub fn detect_steam_dirs() -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(custom) = env::var("SDH_STEAM_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            candidates.push(PathBuf::from(trimmed));
        }
    }
    if let Ok(sp) = env::var("STEAM_PATH") {
        let trimmed = sp.trim();
        if !trimmed.is_empty() {
            candidates.push(PathBuf::from(trimmed));
        }
    }

    if let Ok(home) = env::var("HOME") {
        let h = PathBuf::from(home);
        candidates.push(h.join(".local/share/Steam"));
        candidates.push(h.join(".steam/steam"));
        candidates.push(h.join(".steam/debian-installation"));
        candidates.push(h.join(".steam/root"));
        // Flatpak Steam
        candidates.push(h.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"));
        candidates.push(h.join(".var/app/com.valvesoftware.Steam/.steam/steam"));
        // Snap Steam
        candidates.push(h.join("snap/steam/common/.local/share/Steam"));
        // macOS
        candidates.push(h.join("Library/Application Support/Steam"));
    }

    // Windows environment & common install drives
    for var in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
        if let Ok(val) = env::var(var) {
            if !val.trim().is_empty() {
                candidates.push(PathBuf::from(val).join("Steam"));
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        for literal in [r"C:\Program Files (x86)\Steam", r"C:\Steam", r"D:\Steam"] {
            candidates.push(PathBuf::from(literal));
        }
    }

    let mut seen_canonical = HashSet::new();
    let mut out = Vec::new();
    for dir in candidates {
        if !looks_like_steam_root(&dir) {
            continue;
        }
        let canon = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if seen_canonical.insert(canon) {
            out.push(dir);
        }
    }
    out
}

/// Inspect `.cef-enable-remote-debugging` state across the provided Steam directories.
pub fn inspect_cef_flag_in_dirs(dirs: &[PathBuf]) -> CefFlagStatus {
    let mut steam_dirs = Vec::with_capacity(dirs.len());
    let mut flag_paths = Vec::new();
    for dir in dirs {
        steam_dirs.push(dir.to_string_lossy().into_owned());
        let flag = dir.join(CEF_DEBUG_FLAG_FILE);
        if flag.is_file() {
            flag_paths.push(flag.to_string_lossy().into_owned());
        }
    }
    let (launcher_configured, launcher_port, launcher_path) = inspect_desktop_launcher();
    CefFlagStatus {
        steam_detected: !steam_dirs.is_empty(),
        cef_flag_present: !flag_paths.is_empty(),
        steam_dirs,
        flag_paths,
        launcher_configured,
        launcher_port,
        launcher_path,
    }
}

/// Create or remove `.cef-enable-remote-debugging` inside every detected Steam directory.
pub fn set_cef_flag_in_dirs(dirs: &[PathBuf], enable: bool) -> Result<CefFlagStatus, String> {
    if dirs.is_empty() {
        return Err(
            "Папка установки Steam не найдена автоматически. Создайте файл .cef-enable-remote-debugging в папке Steam вручную или задайте переменную SDH_STEAM_DIR.".to_string(),
        );
    }
    for dir in dirs {
        let flag = dir.join(CEF_DEBUG_FLAG_FILE);
        if enable {
            if !flag.exists() {
                fs::write(&flag, b"")
                    .map_err(|e| format!("Не удалось создать {}: {e}", flag.display()))?;
            }
        } else if flag.is_file() {
            fs::remove_file(&flag)
                .map_err(|e| format!("Не удалось удалить {}: {e}", flag.display()))?;
        }
    }
    Ok(inspect_cef_flag_in_dirs(dirs))
}

// ============================================================================
// Safe External URL Launcher (`SDH_OPEN_EXTERNAL`)
// ============================================================================

/// Validate that `raw_url` is a clean `http://` or `https://` URL safe to pass to the OS browser launcher.
pub fn validate_external_open_url(raw_url: &str) -> Result<String, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return Err("Некорректная длина URL.".to_string());
    }
    if trimmed.starts_with('-') || trimmed.chars().any(|c| c.is_control()) {
        return Err("URL содержит недопустимые управляющие символы.".to_string());
    }
    let parsed = Url::parse(trimmed).map_err(|_| "Некорректный синтаксис URL.".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("Разрешены только ссылки http:// и https://.".to_string());
    }
    if parsed.host_str().is_none_or(|h| h.is_empty()) {
        return Err("В URL отсутствует имя хоста.".to_string());
    }
    Ok(parsed.as_str().to_string())
}

fn spawn_external_browser(raw_url: &str) -> Result<(), String> {
    let safe_url = validate_external_open_url(raw_url)?;
    #[cfg(target_os = "windows")]
    {
        // Use rundll32 FileProtocolHandler rather than `cmd /C start` to avoid cmd.exe metacharacter parsing.
        std::process::Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", &safe_url])
            .spawn()
            .map_err(|e| format!("Не удалось открыть браузер: {e}"))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&safe_url)
            .spawn()
            .map_err(|e| format!("Не удалось открыть браузер: {e}"))?;
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&safe_url)
            .spawn()
            .map_err(|e| format!("Не удалось открыть браузер: {e}"))?;
    }
    Ok(())
}

// ============================================================================
// CDP Target Filtering & Session Multiplexer
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct CdpTargetInfo {
    pub id: String,
    #[serde(default, rename = "type")]
    pub target_type: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(default, rename = "webSocketDebuggerUrl")]
    pub ws_url: String,
}

/// Return `true` when `raw_url` is an `http(s)://store.steampowered.com/...` URL.
pub fn is_steam_store_url(raw_url: &str) -> bool {
    let Ok(parsed) = Url::parse(raw_url.trim()) else {
        return false;
    };
    matches!(parsed.scheme(), "http" | "https")
        && parsed
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case("store.steampowered.com"))
}

/// Extract the validated `/devtools/...` path from a loopback `webSocketDebuggerUrl` matching `expected_port`.
pub fn extract_loopback_ws_path(ws_url: &str, expected_port: u16) -> Option<String> {
    let parsed = Url::parse(ws_url.trim()).ok()?;
    if parsed.scheme() != "ws" {
        return None;
    }
    let host = parsed.host_str()?;
    if !host.eq_ignore_ascii_case("127.0.0.1") && !host.eq_ignore_ascii_case("localhost") {
        return None;
    }
    if parsed.port_or_known_default() != Some(expected_port) {
        return None;
    }
    let path = parsed.path();
    if !path.starts_with("/devtools/") {
        return None;
    }
    match parsed.query() {
        Some(q) if !q.is_empty() => Some(format!("{path}?{q}")),
        _ => Some(path.to_string()),
    }
}

pub(crate) fn should_attach_target(t: &CdpTargetInfo, expected_port: u16) -> bool {
    if t.id.trim().is_empty() {
        return false;
    }
    if matches!(
        t.target_type.as_str(),
        "service_worker" | "worker" | "shared_worker" | "background_page" | "browser"
    ) {
        return false;
    }
    is_steam_store_url(&t.url) && extract_loopback_ws_path(&t.ws_url, expected_port).is_some()
}

type PendingRpcMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

#[derive(Clone)]
struct CdpRpcClient {
    next_id: Arc<AtomicU64>,
    pending: PendingRpcMap,
    writer: WsWriterHandle,
}

impl CdpRpcClient {
    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        if let Ok(mut map) = self.pending.lock() {
            map.insert(id, tx);
        }
        let payload = json!({
            "id": id,
            "method": method,
            "params": params,
        })
        .to_string();

        if let Err(e) = self.writer.send_text(&payload).await {
            if let Ok(mut map) = self.pending.lock() {
                map.remove(&id);
            }
            return Err(e);
        }

        match tokio::time::timeout(Duration::from_secs(6), rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err("CDP connection closed while awaiting response".to_string()),
            Err(_) => {
                if let Ok(mut map) = self.pending.lock() {
                    map.remove(&id);
                }
                Err(format!("CDP call {method} timed out"))
            }
        }
    }
}

/// Live runtime telemetry of the Steam Client CDP bridge.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SteamRuntimeStatus {
    pub cdp_reachable: bool,
    pub port_conflict: bool,
    pub steam_launched_port: Option<u16>,
    pub browser_version: Option<String>,
    pub attached_tabs: usize,
    pub last_injected_app: Option<String>,
    pub last_error: Option<String>,
}

/// Cloneable controller and background task manager for Steam Desktop Client integration.
#[derive(Clone)]
pub struct SteamClientBridge {
    db: Database,
    app_port: Arc<AtomicU16>,
    runtime: Arc<RwLock<SteamRuntimeStatus>>,
    active_targets: Arc<Mutex<HashSet<String>>>,
    wake_notify: Arc<Notify>,
    http_client: reqwest::Client,
}

impl SteamClientBridge {
    /// Construct a new bridge bound to `db` (default local SDH UI port `8765`).
    pub fn new(db: Database) -> Self {
        let http_client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(1500))
            .build()
            .unwrap_or_default();
        Self {
            db,
            app_port: Arc::new(AtomicU16::new(8765)),
            runtime: Arc::new(RwLock::new(SteamRuntimeStatus::default())),
            active_targets: Arc::new(Mutex::new(HashSet::new())),
            wake_notify: Arc::new(Notify::new()),
            http_client,
        }
    }

    /// Record the actual TCP port bound by the local SDH HTTP server (for deep links in the card).
    pub fn set_app_port(&self, port: u16) {
        self.app_port.store(port, Ordering::Relaxed);
    }

    /// Return the currently configured local SDH HTTP port.
    pub fn app_port(&self) -> u16 {
        self.app_port.load(Ordering::Relaxed)
    }

    /// Wake the background CDP polling loop immediately after a settings change.
    pub fn notify_config_changed(&self) {
        self.wake_notify.notify_one();
    }

    /// Read a snapshot of current runtime telemetry.
    pub async fn runtime_status(&self) -> SteamRuntimeStatus {
        let mut snap = self.runtime.read().await.clone();
        if let Ok(set) = self.active_targets.lock() {
            snap.attached_tabs = set.len();
        }
        snap
    }

    /// Probe `http://127.0.0.1:{cdp_port}/json/version` once to refresh `cdp_reachable`, `port_conflict` & `browser_version`.
    pub async fn probe_cdp_once(&self, cdp_port: u16) -> SteamRuntimeStatus {
        let port = clamp_cdp_port(cdp_port);
        let dirs = detect_steam_dirs();
        let log_diag = inspect_steam_cef_logs(&dirs);
        let url = format!("http://127.0.0.1:{port}/json/version");

        match self.http_client.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => {
                let parsed_ver = resp.json::<Value>().await.ok().and_then(|v| {
                    v.get("Browser")
                        .and_then(Value::as_str)
                        .filter(|b| !b.trim().is_empty())
                        .map(str::to_string)
                });
                let mut rt = self.runtime.write().await;
                rt.steam_launched_port = log_diag.launched_debug_port;
                if let Some(ver) = parsed_ver {
                    rt.cdp_reachable = true;
                    rt.port_conflict = false;
                    rt.browser_version = Some(ver);
                    rt.last_error = None;
                } else {
                    rt.cdp_reachable = false;
                    rt.port_conflict = true;
                    rt.last_error = Some(format!(
                        "Порт 127.0.0.1:{port} занят сторонним HTTP-сервисом (не Steam CEF)."
                    ));
                }
            }
            Ok(resp) => {
                let mut rt = self.runtime.write().await;
                rt.cdp_reachable = false;
                rt.port_conflict = true;
                rt.steam_launched_port = log_diag.launched_debug_port;
                rt.last_error = Some(format!(
                    "Порт 127.0.0.1:{port} занят другим процессом (HTTP {}).",
                    resp.status()
                ));
            }
            Err(_) => {
                let tcp_occupied = StdTcpStream::connect_timeout(
                    &SocketAddr::from(([127, 0, 0, 1], port)),
                    Duration::from_millis(50),
                )
                .is_ok();
                let log_conflict =
                    log_diag.port_conflict_in_log && log_diag.launched_debug_port == Some(port);
                let mut rt = self.runtime.write().await;
                rt.cdp_reachable = false;
                rt.port_conflict = tcp_occupied || log_conflict;
                rt.steam_launched_port = log_diag.launched_debug_port;
                rt.last_error = Some(if log_conflict || tcp_occupied {
                    format!("Порт {port} занят другой программой на ПК (Address already in use).")
                } else if let Some(lp) = log_diag.launched_debug_port.filter(|&p| p != port) {
                    format!(
                        "Сейчас Steam запущен с портом {lp}, а выбран свободный порт {port} — перезапустите Steam."
                    )
                } else {
                    format!("Ожидание запуска Steam с флагом -devtools-port {port}.")
                });
            }
        }
        self.runtime_status().await
    }

    /// Spawn the background CDP discovery and tab-injection supervisor task.
    pub fn spawn_background_loop(&self, service: DealHunterService) {
        let bridge = self.clone();
        tokio::spawn(async move {
            bridge.supervisor_loop(service).await;
        });
    }

    async fn supervisor_loop(&self, service: DealHunterService) {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        loop {
            let cfg = self.db.get_steam_client_settings();
            if !cfg.enabled {
                let _ = shutdown_tx.send(false);
                {
                    let mut rt = self.runtime.write().await;
                    rt.attached_tabs = 0;
                }
                self.wake_notify.notified().await;
                continue;
            }

            let _ = shutdown_tx.send(true);
            let mut port = clamp_cdp_port(cfg.cdp_port);
            // Auto-migrate off crowded port 8080 or any conflicting port if Steam CEF is not reachable there
            if port == 8080 {
                let probe = self.probe_cdp_once(port).await;
                if !probe.cdp_reachable {
                    let free_p = find_free_loopback_port(DEFAULT_STEAM_CDP_PORT);
                    if let Ok(upd) = self
                        .db
                        .update_steam_client_settings(None, Some(free_p), None)
                    {
                        port = upd.cdp_port;
                        let dirs = detect_steam_dirs();
                        if !dirs.is_empty() {
                            let _ = set_cef_flag_in_dirs(&dirs, true);
                            let _ = configure_steam_desktop_launcher(port);
                        }
                    }
                }
            }
            self.poll_and_attach_targets(&service, port, &shutdown_rx)
                .await;

            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(CDP_POLL_INTERVAL_MS)) => {}
                _ = self.wake_notify.notified() => {}
            }
        }
    }

    async fn poll_and_attach_targets(
        &self,
        service: &DealHunterService,
        port: u16,
        shutdown_rx: &watch::Receiver<bool>,
    ) {
        let list_url = format!("http://127.0.0.1:{port}/json/list");
        let resp = match self.http_client.get(&list_url).send().await {
            Ok(r) => r,
            Err(_) => {
                let mut rt = self.runtime.write().await;
                rt.cdp_reachable = false;
                rt.last_error = Some(format!(
                    "Ожидание Steam CEF на 127.0.0.1:{port} (убедитесь, что Steam запущен)."
                ));
                return;
            }
        };

        if !resp.status().is_success() {
            let mut rt = self.runtime.write().await;
            rt.cdp_reachable = false;
            rt.last_error = Some(format!(
                "Порт 127.0.0.1:{port} вернул HTTP {}.",
                resp.status()
            ));
            return;
        }

        let targets: Vec<CdpTargetInfo> = match resp.json().await {
            Ok(t) => t,
            Err(e) => {
                let mut rt = self.runtime.write().await;
                rt.cdp_reachable = false;
                rt.last_error = Some(format!("Некорректный JSON от CEF 127.0.0.1:{port}: {e}"));
                return;
            }
        };

        let need_version = {
            let mut rt = self.runtime.write().await;
            let was_unreachable = !rt.cdp_reachable;
            rt.cdp_reachable = true;
            rt.last_error = None;
            was_unreachable || rt.browser_version.is_none()
        };
        if need_version {
            let _ = self.probe_cdp_once(port).await;
        }

        for target in targets {
            if !should_attach_target(&target, port) {
                continue;
            }
            let Some(ws_path) = extract_loopback_ws_path(&target.ws_url, port) else {
                continue;
            };

            let already_active = {
                let Ok(mut set) = self.active_targets.lock() else {
                    continue;
                };
                if set.contains(&target.id) {
                    true
                } else {
                    set.insert(target.id.clone());
                    false
                }
            };
            if already_active {
                continue;
            }

            let bridge = self.clone();
            let svc = service.clone();
            let tab_shutdown = shutdown_rx.clone();
            let target_id = target.id.clone();
            let initial_title = target.title.clone();
            tokio::spawn(async move {
                log_msg(
                    LogLevel::Info,
                    "deal_hunter.steam_cef",
                    &format!("Attaching to Steam Store tab id={target_id} title={initial_title:?}"),
                );
                if let Err(e) = bridge
                    .run_target_session(svc, port, &ws_path, tab_shutdown)
                    .await
                {
                    log_msg(
                        LogLevel::Debug,
                        "deal_hunter.steam_cef",
                        &format!("Steam Store tab id={target_id} session ended: {e}"),
                    );
                }
                if let Ok(mut set) = bridge.active_targets.lock() {
                    set.remove(&target_id);
                }
            });
        }
    }

    async fn run_target_session(
        &self,
        service: DealHunterService,
        port: u16,
        ws_path: &str,
        mut shutdown_rx: watch::Receiver<bool>,
    ) -> Result<(), String> {
        let (mut reader, writer) = connect_loopback_ws(port, ws_path).await?;
        let pending: PendingRpcMap = Arc::new(Mutex::new(HashMap::new()));
        let (event_tx, mut event_rx) = mpsc::unbounded_channel::<Value>();

        struct AbortOnDrop(tokio::task::JoinHandle<()>);
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                self.0.abort();
            }
        }

        let reader_pending = pending.clone();
        let reader_writer = writer.clone();
        let _reader_guard = AbortOnDrop(tokio::spawn(async move {
            while let Ok(Some(raw)) = reader.next_text_message(&reader_writer).await {
                let Ok(val) = serde_json::from_str::<Value>(&raw) else {
                    continue;
                };
                if let Some(id) = val.get("id").and_then(Value::as_u64) {
                    let tx = reader_pending.lock().ok().and_then(|mut m| m.remove(&id));
                    if let Some(tx) = tx {
                        if let Some(err_obj) = val.get("error") {
                            let msg = err_obj
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("CDP error")
                                .to_string();
                            let _ = tx.send(Err(msg));
                        } else {
                            let _ = tx.send(Ok(val.get("result").cloned().unwrap_or(Value::Null)));
                        }
                    }
                } else if val.get("method").and_then(Value::as_str).is_some()
                    && event_tx.send(val).is_err()
                {
                    break;
                }
            }
            if let Ok(mut map) = reader_pending.lock() {
                map.clear();
            }
        }));

        let client = CdpRpcClient {
            next_id: Arc::new(AtomicU64::new(1)),
            pending,
            writer: writer.clone(),
        };

        client.call("Page.enable", json!({})).await?;
        client.call("Runtime.enable", json!({})).await?;

        let tree = client.call("Page.getFrameTree", json!({})).await?;
        let frame = &tree["frameTree"]["frame"];
        let mut main_frame_id = frame["id"].as_str().unwrap_or("").to_string();
        let mut current_loader_id = frame["loaderId"].as_str().unwrap_or("init").to_string();
        let mut current_url = frame["url"].as_str().unwrap_or("").to_string();
        let mut injected_loader_id: Option<String> = None;
        let mut active_ctx_id: Option<i64> = None;

        if !main_frame_id.is_empty() && is_steam_store_url(&current_url) {
            if let Ok(ctx_id) = inject_isolated_world(&client, &main_frame_id).await {
                injected_loader_id = Some(current_loader_id.clone());
                active_ctx_id = Some(ctx_id);
            }
        }

        loop {
            if !*shutdown_rx.borrow() {
                if let Some(ctx_id) = active_ctx_id {
                    let _ = client
                        .call(
                            "Runtime.evaluate",
                            json!({
                                "contextId": ctx_id,
                                "expression": "document.getElementById('sdh-steam-root')?.remove()",
                                "returnByValue": true,
                            }),
                        )
                        .await;
                }
                writer.send_close().await;
                return Ok(());
            }

            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || !*shutdown_rx.borrow() {
                        if let Some(ctx_id) = active_ctx_id {
                            let _ = client
                                .call(
                                    "Runtime.evaluate",
                                    json!({
                                        "contextId": ctx_id,
                                        "expression": "document.getElementById('sdh-steam-root')?.remove()",
                                        "returnByValue": true,
                                    }),
                                )
                                .await;
                        }
                        writer.send_close().await;
                        return Ok(());
                    }
                }
                maybe_ev = event_rx.recv() => {
                    let Some(ev) = maybe_ev else {
                        return Err("CDP event stream closed".to_string());
                    };
                    let method = ev.get("method").and_then(Value::as_str).unwrap_or("");
                    match method {
                        "Page.frameNavigated" => {
                            let f = &ev["params"]["frame"];
                            let is_main = f.get("parentId").is_none_or(Value::is_null);
                            if is_main {
                                main_frame_id = f["id"].as_str().unwrap_or(&main_frame_id).to_string();
                                current_loader_id = f["loaderId"].as_str().unwrap_or("").to_string();
                                current_url = f["url"].as_str().unwrap_or("").to_string();
                                active_ctx_id = None;

                                if !main_frame_id.is_empty()
                                    && is_steam_store_url(&current_url)
                                    && injected_loader_id.as_deref() != Some(current_loader_id.as_str())
                                {
                                    if let Ok(ctx_id) = inject_isolated_world(&client, &main_frame_id).await {
                                        injected_loader_id = Some(current_loader_id.clone());
                                        active_ctx_id = Some(ctx_id);
                                    }
                                }
                            }
                        }
                        "Page.domContentLoadedEventFired" | "Page.loadEventFired" => {
                            if !main_frame_id.is_empty() && is_steam_store_url(&current_url) {
                                if injected_loader_id.as_deref() != Some(current_loader_id.as_str()) {
                                    if let Ok(ctx_id) = inject_isolated_world(&client, &main_frame_id).await {
                                        injected_loader_id = Some(current_loader_id.clone());
                                        active_ctx_id = Some(ctx_id);
                                    }
                                } else if let Some(ctx_id) = active_ctx_id {
                                    let _ = client
                                        .call(
                                            "Runtime.evaluate",
                                            json!({
                                                "contextId": ctx_id,
                                                "expression": "globalThis.__sdh_on_navigate && globalThis.__sdh_on_navigate()",
                                                "returnByValue": true,
                                            }),
                                        )
                                        .await;
                                }
                            }
                        }
                        "Page.navigatedWithinDocument" => {
                            let fid = ev["params"]["frameId"].as_str().unwrap_or("");
                            if fid == main_frame_id {
                                current_url = ev["params"]["url"].as_str().unwrap_or(&current_url).to_string();
                                if let Some(ctx_id) = active_ctx_id {
                                    let _ = client
                                        .call(
                                            "Runtime.evaluate",
                                            json!({
                                                "contextId": ctx_id,
                                                "expression": "globalThis.__sdh_on_navigate && globalThis.__sdh_on_navigate()",
                                                "returnByValue": true,
                                            }),
                                        )
                                        .await;
                                }
                            }
                        }
                        "Runtime.bindingCalled" => {
                            let name = ev["params"]["name"].as_str().unwrap_or("");
                            if name == CDP_BINDING_NAME {
                                let payload = ev["params"]["payload"].as_str().unwrap_or("").to_string();
                                let ctx_id = ev["params"]["executionContextId"].as_i64().unwrap_or(0);
                                if ctx_id > 0 && !payload.is_empty() {
                                    let rpc = client.clone();
                                    let svc = service.clone();
                                    let br = self.clone();
                                    tokio::spawn(async move {
                                        handle_binding_message(rpc, svc, br, ctx_id, payload).await;
                                    });
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

async fn inject_isolated_world(client: &CdpRpcClient, frame_id: &str) -> Result<i64, String> {
    let world = client
        .call(
            "Page.createIsolatedWorld",
            json!({
                "frameId": frame_id,
                "worldName": ISOLATED_WORLD_NAME,
                "grantUniveralAccess": false,
            }),
        )
        .await?;
    let ctx_id = world
        .get("executionContextId")
        .and_then(Value::as_i64)
        .ok_or_else(|| "Missing executionContextId from Page.createIsolatedWorld".to_string())?;

    client
        .call(
            "Runtime.addBinding",
            json!({
                "name": CDP_BINDING_NAME,
                "executionContextId": ctx_id,
            }),
        )
        .await?;

    let bundle = build_steam_inject_bundle();
    client
        .call(
            "Runtime.evaluate",
            json!({
                "contextId": ctx_id,
                "expression": bundle,
                "returnByValue": true,
            }),
        )
        .await?;
    Ok(ctx_id)
}

#[derive(Deserialize)]
struct BindingEnvelope {
    #[serde(rename = "reqId")]
    req_id: String,
    msg: Value,
}

fn build_local_app_url(port: u16, query: &str) -> String {
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    format!("http://127.0.0.1:{port}/?q={encoded}")
}

async fn handle_binding_message(
    client: CdpRpcClient,
    service: DealHunterService,
    bridge: SteamClientBridge,
    ctx_id: i64,
    raw_payload: String,
) {
    let Ok(env) = serde_json::from_str::<BindingEnvelope>(&raw_payload) else {
        return;
    };
    let msg_type = env.msg.get("type").and_then(Value::as_str).unwrap_or("");
    let app_port = bridge.app_port();
    let cfg = bridge.db.get_steam_client_settings();

    let response = match msg_type {
        "SDH_LOOKUP" => {
            let app_id = env.msg.get("appId").and_then(Value::as_i64);
            let query = env
                .msg
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if !query.is_empty() {
                let label = match app_id {
                    Some(id) => format!("{query} (AppID {id})"),
                    None => query.to_string(),
                };
                bridge.runtime.write().await.last_injected_app = Some(label);
            }
            let data = core_ext_lookup(&service, app_id, Some(query)).await;
            json!({
                "ok": true,
                "port": app_port,
                "autoSearchFast": cfg.auto_search_fast,
                "hideWhenOffline": false,
                "appUrl": build_local_app_url(app_port, query),
                "cached": data.get("cached").and_then(Value::as_bool).unwrap_or(false),
                "in_wishlist": data.get("in_wishlist").and_then(Value::as_bool).unwrap_or(false),
                "wishlist_item": data.get("wishlist_item").cloned().unwrap_or(Value::Null),
                "summary": data.get("summary").cloned().unwrap_or(Value::Null),
                "active_account": data.get("active_account").cloned().unwrap_or(Value::Null),
            })
        }
        "SDH_SEARCH" => {
            let query = env
                .msg
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let fast = env
                .msg
                .get("fastDeterministic")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mode = if fast { Some("deterministic") } else { None };
            match core_ext_search(&service, query, mode).await {
                Ok(data) => json!({
                    "ok": true,
                    "port": app_port,
                    "appUrl": build_local_app_url(app_port, query),
                    "summary": data.get("summary").cloned().unwrap_or(Value::Null),
                    "active_account": data.get("active_account").cloned().unwrap_or(Value::Null),
                }),
                Err(e) => json!({ "ok": false, "code": "ERROR", "error": e }),
            }
        }
        "SDH_ADD_WISHLIST" => {
            let query = env
                .msg
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let app_id = env.msg.get("appId").and_then(Value::as_i64);
            match core_ext_add_wishlist(&service, query, app_id, None) {
                Ok(val) => val,
                Err(e) => json!({ "ok": false, "code": "ERROR", "error": e }),
            }
        }
        "SDH_OPEN_EXTERNAL" => {
            let url = env.msg.get("url").and_then(Value::as_str).unwrap_or("");
            match spawn_external_browser(url) {
                Ok(()) => json!({ "ok": true }),
                Err(e) => json!({ "ok": false, "code": "BAD_URL", "error": e }),
            }
        }
        _ => json!({ "ok": false, "code": "UNKNOWN", "error": "Unknown message type" }),
    };

    let Ok(req_id_js) = serde_json::to_string(&env.req_id) else {
        return;
    };
    let Ok(resp_js) = serde_json::to_string(&response) else {
        return;
    };
    let expr =
        format!("globalThis.__sdh_cdp_recv && globalThis.__sdh_cdp_recv({req_id_js}, {resp_js})");
    let _ = client
        .call(
            "Runtime.evaluate",
            json!({
                "contextId": ctx_id,
                "expression": expr,
                "returnByValue": true,
            }),
        )
        .await;
}

// ============================================================================
// Graceful Steam Restart & Local UI REST Endpoints (`/api/settings/steam-client`)
// ============================================================================

fn read_running_steam_pid_linux() -> Option<u32> {
    let home = env::var("HOME").ok()?;
    let pid_file = PathBuf::from(home).join(".steam/steam.pid");
    let raw = fs::read_to_string(pid_file).ok()?;
    let pid: u32 = raw.trim().parse().ok()?;
    if pid > 1 && Path::new(&format!("/proc/{pid}")).exists() {
        Some(pid)
    } else {
        None
    }
}

async fn restart_steam_on_port(dirs: &[PathBuf], port: u16) -> Result<String, String> {
    if !dirs.is_empty() {
        let _ = set_cef_flag_in_dirs(dirs, true);
    }
    let _ = configure_steam_desktop_launcher(port);
    let port_str = port.to_string();

    #[cfg(target_os = "linux")]
    {
        if let Some(old_pid) = read_running_steam_pid_linux() {
            let steam_bin = if Path::new("/usr/bin/steam").is_file() {
                "/usr/bin/steam"
            } else {
                "steam"
            };
            let _ = std::process::Command::new(steam_bin)
                .arg("-shutdown")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();

            let proc_path = PathBuf::from(format!("/proc/{old_pid}"));
            let deadline = tokio::time::Instant::now() + Duration::from_secs(14);
            while proc_path.exists() {
                if tokio::time::Instant::now() >= deadline {
                    return Err(
                        "Клиент Steam не завершился за 14 секунд (возможно, запущена игра). Закройте Steam вручную и нажмите снова.".to_string(),
                    );
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            tokio::time::sleep(Duration::from_millis(450)).await;
        }

        let launcher = if Path::new("/usr/bin/bazzite-steam").is_file() {
            "/usr/bin/bazzite-steam"
        } else if Path::new("/usr/bin/steam").is_file() {
            "/usr/bin/steam"
        } else {
            "steam"
        };
        std::process::Command::new(launcher)
            .args(["-cef-enable-debugging", "-devtools-port", &port_str])
            .env_remove("PYTHONHOME")
            .env_remove("PYTHONPATH")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Не удалось запустить {launcher}: {e}"))?;

        Ok(format!(
            "Steam запускается с мостом CEF на свободном порту {port} ({launcher})."
        ))
    }

    #[cfg(target_os = "windows")]
    {
        let steam_exe = dirs
            .iter()
            .map(|d| d.join("steam.exe"))
            .find(|p| p.is_file())
            .ok_or_else(|| "Не найден steam.exe в папке Steam.".to_string())?;
        let _ = std::process::Command::new(&steam_exe)
            .arg("-shutdown")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        tokio::time::sleep(Duration::from_secs(4)).await;
        std::process::Command::new(&steam_exe)
            .args(["-cef-enable-debugging", "-devtools-port", &port_str])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Не удалось запустить steam.exe: {e}"))?;
        Ok(format!(
            "Steam перезапускается с мостом CEF на свободном порту {port}."
        ))
    }

    #[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
    {
        Err(format!(
            "Автоперезапуск Steam не поддерживается на этой ОС. Запустите Steam с флагами: -cef-enable-debugging -devtools-port {port}"
        ))
    }
}

#[derive(Deserialize)]
pub(crate) struct SteamClientSettingsUpdateReq {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub cdp_port: Option<u16>,
    #[serde(default)]
    pub pick_free_port: bool,
    #[serde(default)]
    pub auto_search_fast: Option<bool>,
    /// Optional explicit action on `.cef-enable-remote-debugging` & desktop launcher:
    /// `Some(true)` configures them, `Some(false)` removes them.
    #[serde(default)]
    pub configure_cef_flag: Option<bool>,
}

async fn compose_steam_client_payload(st: &AppState, probe_now: bool) -> Value {
    let mut settings = st.service.db.get_steam_client_settings();
    let dirs = detect_steam_dirs();
    let mut runtime = if probe_now {
        st.steam_bridge.probe_cdp_once(settings.cdp_port).await
    } else {
        st.steam_bridge.runtime_status().await
    };

    // If enabled and sitting on a conflicting port (e.g. legacy 8080), auto-switch to a verified-free port
    if settings.enabled
        && probe_now
        && !runtime.cdp_reachable
        && (settings.cdp_port == 8080 || runtime.port_conflict)
    {
        let log_diag = inspect_steam_cef_logs(&dirs);
        let mut adopted_live = false;
        if let Some(live_p) = log_diag
            .launched_debug_port
            .filter(|&p| p != settings.cdp_port && !log_diag.port_conflict_in_log)
        {
            let live_rt = st.steam_bridge.probe_cdp_once(live_p).await;
            if live_rt.cdp_reachable {
                if let Ok(upd) =
                    st.service
                        .db
                        .update_steam_client_settings(None, Some(live_p), None)
                {
                    settings = upd;
                    runtime = live_rt;
                    adopted_live = true;
                }
            }
        }
        if !adopted_live {
            let free_p = find_free_loopback_port(DEFAULT_STEAM_CDP_PORT);
            if free_p != settings.cdp_port {
                if let Ok(upd) =
                    st.service
                        .db
                        .update_steam_client_settings(None, Some(free_p), None)
                {
                    settings = upd;
                    if !dirs.is_empty() {
                        let _ = configure_steam_desktop_launcher(settings.cdp_port);
                    }
                    runtime = st.steam_bridge.probe_cdp_once(settings.cdp_port).await;
                    st.steam_bridge.notify_config_changed();
                }
            }
        }
    }

    let cef = inspect_cef_flag_in_dirs(&dirs);
    json!({
        "enabled": settings.enabled,
        "cdp_port": settings.cdp_port,
        "auto_search_fast": settings.auto_search_fast,
        "cef_flag": cef,
        "runtime": runtime,
    })
}

/// `GET /api/settings/steam-client` — inspect Steam Client integration settings, launcher/flag status, and live CEF status.
pub(crate) async fn get_steam_client_settings(State(st): State<AppState>) -> Json<Value> {
    let cur = st.service.db.get_steam_client_settings();
    Json(compose_steam_client_payload(&st, cur.enabled).await)
}

/// `POST /api/settings/steam-client` — update Steam Client integration settings and/or manage `.cef-enable-remote-debugging` & launcher.
pub(crate) async fn update_steam_client_settings_api(
    State(st): State<AppState>,
    Json(body): Json<SteamClientSettingsUpdateReq>,
) -> Response {
    let cur = st.service.db.get_steam_client_settings();
    let target_port = if body.pick_free_port {
        Some(find_free_loopback_port(DEFAULT_STEAM_CDP_PORT))
    } else if let Some(p) = body.cdp_port {
        Some(clamp_cdp_port(p))
    } else if body.enabled == Some(true)
        && (cur.cdp_port == 8080 || !is_loopback_port_free(cur.cdp_port))
    {
        // Keep current port if Steam CEF is ALREADY reachable on it; otherwise pick a clean free port!
        let probe = st.steam_bridge.probe_cdp_once(cur.cdp_port).await;
        if probe.cdp_reachable {
            Some(cur.cdp_port)
        } else {
            Some(find_free_loopback_port(DEFAULT_STEAM_CDP_PORT))
        }
    } else {
        None
    };

    let updated = match st.service.db.update_steam_client_settings(
        body.enabled,
        target_port,
        body.auto_search_fast,
    ) {
        Ok(s) => s,
        Err(e) => return err_resp(StatusCode::BAD_REQUEST, e),
    };

    if let Some(flag_enable) = body.configure_cef_flag {
        let dirs = detect_steam_dirs();
        if let Err(e) = set_cef_flag_in_dirs(&dirs, flag_enable) {
            return err_resp(StatusCode::BAD_REQUEST, e);
        }
        if flag_enable {
            let _ = configure_steam_desktop_launcher(updated.cdp_port);
        } else {
            remove_steam_desktop_launcher();
        }
    } else if (body.cdp_port.is_some() || body.pick_free_port) && updated.enabled {
        // Keep desktop launcher port synced whenever user changes or auto-picks port
        let (launcher_cfg, _, _) = inspect_desktop_launcher();
        if launcher_cfg {
            let _ = configure_steam_desktop_launcher(updated.cdp_port);
        }
    }

    st.steam_bridge.notify_config_changed();
    let probe = updated.enabled || body.configure_cef_flag.is_some() || body.pick_free_port;
    Json(compose_steam_client_payload(&st, probe).await).into_response()
}

/// `POST /api/settings/steam-client/restart-steam` — pick/verify a free port, configure Steam launcher, and gracefully restart Steam.
pub(crate) async fn restart_steam_client_api(State(st): State<AppState>) -> Response {
    let cur = st.service.db.get_steam_client_settings();
    let port = if cur.cdp_port != 8080 && is_loopback_port_free(cur.cdp_port) {
        cur.cdp_port
    } else {
        find_free_loopback_port(DEFAULT_STEAM_CDP_PORT)
    };

    let updated = match st
        .service
        .db
        .update_steam_client_settings(Some(true), Some(port), None)
    {
        Ok(s) => s,
        Err(e) => return err_resp(StatusCode::BAD_REQUEST, e),
    };

    let dirs = detect_steam_dirs();
    let message = match restart_steam_on_port(&dirs, updated.cdp_port).await {
        Ok(msg) => msg,
        Err(e) => return err_resp(StatusCode::BAD_REQUEST, e),
    };

    st.steam_bridge.notify_config_changed();
    let mut payload = compose_steam_client_payload(&st, false).await;
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("message".to_string(), Value::String(message));
    }
    Json(payload).into_response()
}
