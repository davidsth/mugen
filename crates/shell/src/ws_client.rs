//! WebSocket client: one thread per local app (Step 5).
//!
//! Each thread connects to `ws://<endpoint>/ws`, sends `Hello`, and
//! then loops: drain outbound JSON strings from the shell, write
//! them to the socket, read one server message, decode it, and
//! forward it to the shell over an mpsc channel. Every forward also
//! pokes the winit event loop with [`crate::UserEvent::WsWake`] so
//! the shell drains the channel promptly.
//!
//! The socket read timeout is 100 ms, so outbound messages are
//! never starved by a quiet server. On any failure the thread
//! reports `Reconnecting` with the error and retries with backoff
//! (1 s, 2 s, then 5 s cap); each reconnect starts fresh with
//! `Hello` and expects a full `Snapshot`. Protocol-level `Ping`
//! messages are answered with `Pong` here and not forwarded.
//!
//! Network data is untrusted: nothing in this module unwraps it.
//! Failures are logged with `eprintln!` and turned into status
//! changes. The thread exits when the shell drops its channels
//! (process shutdown) or the event loop goes away.
//!
//! Interim hot-reload behavior (P0-3): app servers are restarted
//! constantly during development, and a restarted server resets its
//! tree version counter. The shell therefore treats every
//! (re)connection as a fresh start: the first Snapshot after
//! connecting always replaces the tree (after validation), even
//! when its version is lower than the previous connection's, and
//! Patches are not applied until that Snapshot lands. Patches
//! still require an exact `base_version` match. This makes the
//! edit-restart-see-it loop work without restarting the shell;
//! bounded patch replay across reconnects is a later protocol
//! decision (see docs/protocol-v1.md). Every connection state
//! transition is logged: connecting, connected, snapshot applied
//! (in the shell), reconnecting in Ns, disconnected with reason.

use std::io;
use std::net::TcpStream;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::Duration;

use mugen_protocol::{ClientMessage, ServerMessage, PROTOCOL_VERSION};
use tungstenite::{client, Message};
use winit::event_loop::EventLoopProxy;

use crate::wire;
use crate::UserEvent;

/// How long one socket read may block before the loop goes back to
/// draining outbound messages.
const READ_TIMEOUT: Duration = Duration::from_millis(100);
/// Generous timeout for connect + handshake + writes.
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const BACKOFF_START: Duration = Duration::from_secs(1);
const BACKOFF_CAP: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq)]
pub enum ConnStatus {
    Connecting,
    Connected,
    Reconnecting { error: String },
    Disconnected,
}

/// One item from a WebSocket thread to the shell. `app_index` is the
/// app's position in the shell's joined-app list, assigned at spawn
/// time; the list never reorders, so the index stays valid.
#[derive(Debug, Clone)]
pub enum Inbound {
    Server {
        app_index: usize,
        message: ServerMessage,
    },
    Status {
        app_index: usize,
        status: ConnStatus,
    },
}

/// Spawn the client thread for one local app. Returns the outbound
/// sender: the shell pushes encoded client-message JSON strings
/// (see `wire::encode_client_message`) and the thread writes them
/// to the socket in order.
pub fn spawn(
    app_index: usize,
    endpoint: String,
    inbound: Sender<Inbound>,
    proxy: EventLoopProxy<UserEvent>,
) -> Sender<String> {
    let (outbound_tx, outbound_rx) = channel::<String>();
    let spawned = thread::Builder::new()
        .name(format!("mugen-ws-{app_index}"))
        .spawn(move || run(app_index, endpoint, inbound, outbound_rx, proxy));
    if let Err(err) = spawned {
        eprintln!("Mugen: failed to spawn WebSocket thread for app {app_index}: {err}");
    }
    outbound_tx
}

enum ServeEnd {
    /// Connection ended; reconnect after backoff with this error.
    Reconnect(String),
    /// The shell is gone; exit the thread.
    Exit,
}

fn run(
    app_index: usize,
    endpoint: String,
    inbound: Sender<Inbound>,
    outbound_rx: Receiver<String>,
    proxy: EventLoopProxy<UserEvent>,
) {
    let mut backoff = BACKOFF_START;
    loop {
        if !notify(
            &inbound,
            &proxy,
            Inbound::Status {
                app_index,
                status: ConnStatus::Connecting,
            },
        ) {
            return;
        }
        let mut was_connected = false;
        match connect_and_serve(
            app_index,
            &endpoint,
            &inbound,
            &outbound_rx,
            &proxy,
            &mut was_connected,
        ) {
            ServeEnd::Exit => {
                eprintln!("Mugen: ws {endpoint}: disconnected: shell closed its channels");
                // Best effort: the shell may already be gone.
                let _ = inbound.send(Inbound::Status {
                    app_index,
                    status: ConnStatus::Disconnected,
                });
                return;
            }
            ServeEnd::Reconnect(error) => {
                eprintln!("Mugen: ws {endpoint}: {error}");
                if !notify(
                    &inbound,
                    &proxy,
                    Inbound::Status {
                        app_index,
                        status: ConnStatus::Reconnecting { error },
                    },
                ) {
                    return;
                }
            }
        }
        if was_connected {
            backoff = BACKOFF_START;
        }
        eprintln!(
            "Mugen: ws {endpoint}: reconnecting in {}s",
            backoff.as_secs()
        );
        thread::sleep(backoff);
        backoff = next_backoff(backoff);
    }
}

fn next_backoff(current: Duration) -> Duration {
    // 1s -> 2s -> 5s cap.
    if current < Duration::from_secs(2) {
        Duration::from_secs(2)
    } else {
        BACKOFF_CAP
    }
}

/// Forward one item to the shell and wake the event loop. Returns
/// false when the shell is gone and the thread should exit.
fn notify(inbound: &Sender<Inbound>, proxy: &EventLoopProxy<UserEvent>, item: Inbound) -> bool {
    if inbound.send(item).is_err() {
        return false;
    }
    proxy.send_event(UserEvent::WsWake).is_ok()
}

fn connect_and_serve(
    app_index: usize,
    endpoint: &str,
    inbound: &Sender<Inbound>,
    outbound_rx: &Receiver<String>,
    proxy: &EventLoopProxy<UserEvent>,
    was_connected: &mut bool,
) -> ServeEnd {
    let url = format!("ws://{endpoint}/ws");
    let stream = match TcpStream::connect(endpoint) {
        Ok(stream) => stream,
        Err(err) => return ServeEnd::Reconnect(format!("connect {endpoint}: {err}")),
    };
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let (mut socket, _response) = match client(url.as_str(), stream) {
        Ok(pair) => pair,
        Err(err) => return ServeEnd::Reconnect(format!("handshake {url}: {err}")),
    };
    // Handshake done: short reads from here so outbound traffic is
    // never starved. The stream is a plain TcpStream (ws:// only),
    // so get_ref() is the socket itself.
    let _ = socket.get_ref().set_read_timeout(Some(READ_TIMEOUT));

    let hello = ClientMessage::Hello {
        protocol_version: PROTOCOL_VERSION,
        app_id: endpoint.to_string(),
        shell_version: env!("CARGO_PKG_VERSION").to_string(),
    };
    let hello_text = match wire::encode_client_message(&hello) {
        Ok(text) => text,
        Err(err) => return ServeEnd::Reconnect(format!("encode Hello: {err}")),
    };
    if let Err(err) = socket.write(Message::Text(hello_text.into())) {
        return ServeEnd::Reconnect(format!("send Hello: {err}"));
    }
    if let Err(err) = socket.flush() {
        return ServeEnd::Reconnect(format!("flush Hello: {err}"));
    }
    *was_connected = true;
    if !notify(
        inbound,
        proxy,
        Inbound::Status {
            app_index,
            status: ConnStatus::Connected,
        },
    ) {
        return ServeEnd::Exit;
    }

    loop {
        // Drain outbound first: input events must not wait behind a
        // quiet socket read.
        loop {
            match outbound_rx.try_recv() {
                Ok(text) => {
                    if let Err(err) = socket.write(Message::Text(text.into())) {
                        return ServeEnd::Reconnect(format!("write: {err}"));
                    }
                    if let Err(err) = socket.flush() {
                        return ServeEnd::Reconnect(format!("flush: {err}"));
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return ServeEnd::Exit,
            }
        }

        match socket.read() {
            Ok(Message::Text(text)) => match wire::decode_server_message(text.as_str()) {
                Ok(ServerMessage::Ping { nonce }) => {
                    // Transport keepalive: answer here, do not forward.
                    match wire::encode_pong(nonce) {
                        Ok(pong) => {
                            if let Err(err) = socket.write(Message::Text(pong.into())) {
                                return ServeEnd::Reconnect(format!("write Pong: {err}"));
                            }
                            if let Err(err) = socket.flush() {
                                return ServeEnd::Reconnect(format!("flush Pong: {err}"));
                            }
                        }
                        Err(err) => {
                            eprintln!("Mugen: ws {endpoint}: encode Pong failed: {err}")
                        }
                    }
                }
                Ok(ServerMessage::Pong { .. }) => {
                    // Keepalive reply; nothing for the shell to do.
                }
                Ok(message) => {
                    if !notify(inbound, proxy, Inbound::Server { app_index, message }) {
                        return ServeEnd::Exit;
                    }
                }
                Err(err) => {
                    eprintln!("Mugen: ws {endpoint}: undecodable message: {err}");
                }
            },
            Ok(Message::Binary(bytes)) => {
                eprintln!(
                    "Mugen: ws {endpoint}: ignoring {}-byte binary message (JSON only)",
                    bytes.len()
                );
            }
            Ok(Message::Ping(data)) => {
                // WebSocket-level ping frame: answer with a pong frame.
                if let Err(err) = socket.write(Message::Pong(data)) {
                    return ServeEnd::Reconnect(format!("write pong frame: {err}"));
                }
                if let Err(err) = socket.flush() {
                    return ServeEnd::Reconnect(format!("flush pong frame: {err}"));
                }
            }
            Ok(Message::Pong(_)) => {}
            Ok(Message::Close(_)) => {
                return ServeEnd::Reconnect("server closed the connection".to_string());
            }
            Ok(Message::Frame(_)) => {}
            Err(tungstenite::Error::Io(err))
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::TimedOut =>
            {
                // Read timeout: loop back to drain outbound.
                continue;
            }
            Err(err) => return ServeEnd::Reconnect(format!("read: {err}")),
        }
    }
}
