//! High-level app integration engine.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions, create_dir_all};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::app::error::AppError;
use crate::app::packaging::{PreparedPayload, prepare_payload};
use crate::app::types::{
    AcceptDecision, BenchmarkEvent, BenchmarkIterationSummary, BenchmarkRequest, BenchmarkSummary,
    ConnectionState, CorePermissions, EventSink, LogLevel, PermissionKind, PlenumEvent,
    ReceiveUnifiedRequest, SelectedPath, SendUnifiedRequest, SessionControl, TransferDirection,
    TransferEvent, TransferMode, TransferSummary,
};
use crate::discovery::PairingToken;
use crate::flow::{ReceiverWindow, SenderWindow};
use crate::protocol::{Packet, PacketType, encode_packet, parse_packet};
use crate::rtc::RtcTransport;
use crate::signaling::IceServer;
use crate::stream::{ResumeCheckpoint, chunk_bytes};
use crate::transport::{
    MemoryTransport, MemoryTransportConfig, SecureTransport, TcpTransport, Transport,
    TransportError,
};
use rand::RngCore;

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(s, "{:02x}", b);
    }
    s
}

fn hex_decode(s: &str) -> Option<[u8; 32]> {
    let s = s.trim();
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0u8; 32];
    for i in 0..32 {
        bytes[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(bytes)
}

const APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);

const ACCEPT_WAIT_TIMEOUT: Duration = Duration::from_secs(150);

const CLOSE_REASON_DECLINED: &str = "declined";
const CLOSE_REASON_PIN_REJECTED: &str = "pin_rejected";
const CLOSE_REASON_CANCELLED: &str = "cancelled";

const SEND_STALL_TIMEOUT: Duration = Duration::from_secs(30);

const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(100);

const CHECKPOINT_SAVE_INTERVAL: Duration = Duration::from_secs(2);
const CHECKPOINT_SAVE_BYTES: u64 = 4 * 1024 * 1024;

const RECEIVE_STALL_TIMEOUT: Duration = Duration::from_secs(45);

const FINISH_RETRY_INTERVAL: Duration = Duration::from_secs(5);

const STREAM_MODE_MAGIC: &[u8] = b"PLENUM_STREAM_V1";

const STREAM_ACK_INTERVAL_BYTES: u64 = 2 * 1024 * 1024;
const STREAM_MAX_IN_FLIGHT_BYTES: u64 = 8 * 1024 * 1024;
const IDLE_POLL_INTERVAL: Duration = Duration::from_millis(1);

const RTC_MAX_CHUNK_SIZE: usize = 32 * 1024;

/// Delays before the single forced-TURN-relay retry after a dead path or
/// connect timeout. Staggered by role on purpose: the receiver (answerer)
/// rejoins the session first and is ready to answer by the time the sender
/// (offerer) rejoins and sends its offer. Both delays also give the relay
/// server time to process the previous connections' disconnects.
const RELAY_RETRY_DELAY_SEND: Duration = Duration::from_secs(5);
const RELAY_RETRY_DELAY_RECEIVE: Duration = Duration::from_secs(2);

type QrSecurity<'a> = (&'a [u8; 32], &'a str);

fn receive_rtc_security(
    mut transport: Box<dyn Transport + Send>,
    qr_security: QrSecurity<'_>,
    control: &SessionControl,
) -> Result<Box<dyn Transport + Send>, AppError> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let first = loop {
        if control.is_cancelled() {
            return Err(AppError::Cancelled);
        }
        if let Some(frame) = transport.recv()? {
            break frame;
        }
        if Instant::now() >= deadline {
            return Err(AppError::Transport(TransportError::Io {
                operation: "QR transport negotiation",
                kind: std::io::ErrorKind::TimedOut,
                message: "peer did not begin the transfer handshake".into(),
            }));
        }
        thread::sleep(Duration::from_millis(5));
    };
    let secure = crate::transport::secure::is_secure_hello(&first);
    if secure && !crate::transport::secure::is_qr_hello(&first) {
        return Err(AppError::Transport(TransportError::Io {
            operation: "secure handshake",
            kind: std::io::ErrorKind::InvalidData,
            message: "WebRTC secure layer requires QR authentication".into(),
        }));
    }
    let prefetched = crate::transport::prefetched::PrefetchedTransport {
        inner: transport,
        first: Some(first),
    };
    if secure {
        Ok(Box::new(SecureTransport::accept_with_qr(
            prefetched,
            None,
            Some(qr_security.0),
            Some(qr_security.1),
        )?))
    } else {
        Ok(Box::new(prefetched))
    }
}

#[derive(Debug, Default)]
pub struct PlenumCore {
    control: SessionControl,
}

impl PlenumCore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn control(&self) -> SessionControl {
        self.control.clone()
    }

    #[allow(clippy::too_many_arguments)]
    fn send_file_remote<S: EventSink>(
        &mut self,
        relay_server_url: String,
        session_id: String,
        my_peer_id: String,
        mut ice_servers: Vec<IceServer>,
        connect_timeout_secs: u64,
        device_name: Option<String>,
        options: &crate::app::types::TransferOptions,
        payload: &PreparedPayload,
        qr_security: Option<QrSecurity<'_>>,
        sink: &mut S,
    ) -> Result<TransferSummary, AppError> {
        let mut transfer_options = options.clone();
        transfer_options.chunk_size = transfer_options.chunk_size.min(RTC_MAX_CHUNK_SIZE);
        ensure_turn_server(&mut ice_servers, &relay_server_url, &my_peer_id, sink);

        let first = self.send_file_remote_attempt(
            &relay_server_url,
            &session_id,
            &my_peer_id,
            &ice_servers,
            connect_timeout_secs,
            device_name.as_deref(),
            &transfer_options,
            payload,
            qr_security,
            sink,
            false,
        );
        let Err(error) = &first else {
            return first;
        };
        if !should_retry_via_relay(error, &ice_servers) || self.control.is_cancelled() {
            return first;
        }
        sink.emit(PlenumEvent::Log {
            level: LogLevel::Warn,
            message: format!(
                "DIAG rtc: send failed on dead/timed-out path ({error}); retrying once via forced TURN relay"
            ),
        });
        thread::sleep(RELAY_RETRY_DELAY_SEND);
        if self.control.is_cancelled() {
            return first;
        }
        self.send_file_remote_attempt(
            &relay_server_url,
            &session_id,
            &my_peer_id,
            &ice_servers,
            connect_timeout_secs,
            device_name.as_deref(),
            &transfer_options,
            payload,
            qr_security,
            sink,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn send_file_remote_attempt<S: EventSink>(
        &mut self,
        relay_server_url: &str,
        session_id: &str,
        my_peer_id: &str,
        ice_servers: &[IceServer],
        connect_timeout_secs: u64,
        device_name: Option<&str>,
        options: &crate::app::types::TransferOptions,
        payload: &PreparedPayload,
        qr_security: Option<QrSecurity<'_>>,
        sink: &mut S,
        force_relay: bool,
    ) -> Result<TransferSummary, AppError> {
        let mut file = File::open(payload.file_path())?;
        let file_size = payload.file_size();
        let file_name = payload.file_name().to_string();

        sink.emit(PlenumEvent::Transfer(TransferEvent::StateChanged {
            direction: TransferDirection::Send,
            state: ConnectionState::SignalingConnected,
            peer: Some(session_id.to_string()),
        }));

        let transport = RtcTransport::connect_as_offerer_cancellable(
            relay_server_url,
            session_id,
            my_peer_id,
            ice_servers.to_vec(),
            Duration::from_secs(connect_timeout_secs),
            force_relay,
            self.control.cancel_flag(),
        )
        .map_err(|error| rtc_connect_error(error, TransferDirection::Send, sink))?;
        let mut transport: Box<dyn Transport + Send> =
            if let Some((public_key, token)) = qr_security {
                Box::new(SecureTransport::connect_with_qr(
                    transport,
                    None,
                    Some(public_key),
                    Some(token),
                )?)
            } else {
                Box::new(transport)
            };

        sink.emit(PlenumEvent::Transfer(TransferEvent::StateChanged {
            direction: TransferDirection::Send,
            state: ConnectionState::Connected,
            peer: Some(session_id.to_string()),
        }));

        run_send_transfer(
            &mut transport,
            sink,
            &mut file,
            file_size,
            &file_name,
            options,
            Some(session_id.to_string()),
            &self.control,
            device_name,
        )
    }

    pub fn send_file_unified<S: EventSink>(
        &mut self,
        request: SendUnifiedRequest,
        sink: &mut S,
    ) -> Result<TransferSummary, AppError> {
        validate_send_unified_request(&request)?;
        let paths = request.resolved_paths();
        let payload = prepare_payload(&paths, &self.control, sink)?;
        let mut file = File::open(payload.file_path())?;
        let file_size = payload.file_size();
        let file_name = payload.file_name().to_string();

        let pinned_key = request.payload.public_key.as_deref().and_then(hex_decode);
        let qr_security = pinned_key
            .as_ref()
            .zip(request.payload.qr_secret.as_deref());
        let mut lan_connected_transport: Option<(SecureTransport<TcpTransport>, String)> = None;

        // Check for LAN endpoints if available
        if request.payload.port > 0 && !request.payload.lan_ips.is_empty() {
            sink.emit(PlenumEvent::Transfer(TransferEvent::StateChanged {
                direction: TransferDirection::Send,
                state: ConnectionState::Connecting,
                peer: None,
            }));

            sink.emit(PlenumEvent::Log {
                level: LogLevel::Info,
                message: format!(
                    "DIAG unified send: probing {} LAN endpoint(s), port={}, pin_supplied={}, receiver_key_pinned={}",
                    request.payload.lan_ips.len(),
                    request.payload.port,
                    request.payload.pin.as_ref().is_some_and(|pin| !pin.trim().is_empty()),
                    pinned_key.is_some(),
                ),
            });

            for ip in &request.payload.lan_ips {
                if self.control.is_cancelled() {
                    return Err(AppError::Cancelled);
                }
                let addr_str = format!("{}:{}", ip, request.payload.port);
                let socket_addr = match addr_str.parse::<std::net::SocketAddr>() {
                    Ok(address) => address,
                    Err(error) => {
                        sink.emit(PlenumEvent::Log {
                            level: LogLevel::Warn,
                            message: format!(
                                "DIAG unified send: invalid LAN endpoint {addr_str}: {error}"
                            ),
                        });
                        continue;
                    }
                };
                let probe_started = Instant::now();
                let stream = match std::net::TcpStream::connect_timeout(
                    &socket_addr,
                    Duration::from_millis(600),
                ) {
                    Ok(stream) => stream,
                    Err(error) => {
                        sink.emit(PlenumEvent::Log {
                            level: LogLevel::Warn,
                            message: format!(
                                "DIAG unified send: LAN TCP connect failed endpoint={addr_str} elapsed_ms={} kind={:?} error={error}",
                                probe_started.elapsed().as_millis(), error.kind(),
                            ),
                        });
                        continue;
                    }
                };
                let _ = stream.set_nonblocking(false);
                let tcp = match TcpTransport::from_stream(stream) {
                    Ok(tcp) => tcp,
                    Err(error) => {
                        sink.emit(PlenumEvent::Log {
                            level: LogLevel::Warn,
                            message: format!("DIAG unified send: LAN TCP setup failed endpoint={addr_str} error={error}"),
                        });
                        continue;
                    }
                };
                match SecureTransport::connect_with_qr(
                    tcp,
                    request.payload.pin.as_deref().filter(|p| !p.trim().is_empty()),
                    pinned_key.as_ref(),
                    request.payload.qr_secret.as_deref(),
                ) {
                    Ok(secure) => {
                        sink.emit(PlenumEvent::Log {
                            level: LogLevel::Info,
                            message: format!(
                                "DIAG unified send: LAN secure connection established endpoint={addr_str} elapsed_ms={}",
                                probe_started.elapsed().as_millis(),
                            ),
                        });
                        lan_connected_transport = Some((secure, addr_str));
                        break;
                    }
                Err(error) if matches!(&error, TransportError::Io { operation: "secure handshake", kind: std::io::ErrorKind::InvalidData, .. }) => {
                        // Don't retry proof failure through a less-verified transport.
                        return Err(AppError::Transport(error));
                    }
                    Err(error) => sink.emit(PlenumEvent::Log {
                        level: LogLevel::Warn,
                        message: format!(
                            "DIAG unified send: LAN secure handshake failed endpoint={addr_str} elapsed_ms={} error={error}",
                            probe_started.elapsed().as_millis(),
                        ),
                    }),
                }
            }
            if lan_connected_transport.is_none() {
                sink.emit(PlenumEvent::Log {
                    level: LogLevel::Info,
                    message: "DIAG unified send: no LAN probe succeeded; starting WebRTC"
                        .to_string(),
                });
            }
        } else {
            sink.emit(PlenumEvent::Log {
                level: LogLevel::Info,
                message: format!(
                    "DIAG unified send: LAN probe skipped (endpoint_count={} port={}); starting WebRTC",
                    request.payload.lan_ips.len(), request.payload.port,
                ),
            });
        }

        // LAN probe success, transfer over LAN.
        if let Some((mut transport, peer_addr)) = lan_connected_transport {
            sink.emit(PlenumEvent::Transfer(TransferEvent::PathSelected {
                direction: TransferDirection::Send,
                path: SelectedPath::Local {
                    address: peer_addr.clone(),
                },
                description: format!("Local network direct connection ({})", peer_addr),
            }));
            sink.emit(PlenumEvent::Transfer(TransferEvent::StateChanged {
                direction: TransferDirection::Send,
                state: ConnectionState::Connected,
                peer: Some(peer_addr.clone()),
            }));

            if !transport.is_pairing_authenticated()
                && request.options.require_verification
                && let Some(sas) = transport.sas_code()
            {
                sink.emit(PlenumEvent::Transfer(TransferEvent::VerificationCode(sas)));
            }

            let send_result = run_send_transfer(
                &mut transport,
                sink,
                &mut file,
                file_size,
                &file_name,
                &request.options,
                Some(peer_addr),
                &self.control,
                request.device_name.as_deref(),
            );

            match send_result {
                Ok(summary) => return Ok(summary),
                Err(AppError::Cancelled) => return Err(AppError::Cancelled),
                Err(e)
                    if should_fallback_from_lan(&e)
                        && !self.control.is_cancelled()
                        && !request.payload.room_code.is_empty() =>
                {
                    sink.emit(PlenumEvent::Log {
                        level: LogLevel::Warn,
                        message: format!(
                            "Direct LAN connection dropped ({e}); failing over mid-flight to WebRTC room {}",
                            request.payload.room_code
                        ),
                    });
                    // Rewind file to beginning so WebRTC transfer can negotiate partial resume offset
                    let _ = file.rewind();
                }
                Err(e) => return Err(e),
            }
        }

        // Fallback to Internet (WebRTC) (Relay Server)
        sink.emit(PlenumEvent::Transfer(TransferEvent::PathSelected {
            direction: TransferDirection::Send,
            path: SelectedPath::Internet {
                room_code: request.payload.room_code.clone(),
                is_relayed: false,
            },
            description: "WebRTC selected; determining direct or relay connection".to_string(),
        }));

        self.send_file_remote(
            request.relay_server_url,
            request.payload.room_code,
            request.my_peer_id,
            request.ice_servers,
            request.connect_timeout_secs,
            request.device_name,
            &request.options,
            &payload,
            qr_security,
            sink,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn receive_file_remote<S: EventSink>(
        &mut self,
        output_dir: PathBuf,
        relay_server_url: String,
        session_id: String,
        my_peer_id: String,
        mut ice_servers: Vec<IceServer>,
        connect_timeout_secs: u64,
        device_name: Option<String>,
        auto_accept: bool,
        options: &crate::app::types::TransferOptions,
        qr_security: QrSecurity<'_>,
        sink: &mut S,
    ) -> Result<TransferSummary, AppError> {
        let mut transfer_options = options.clone();
        transfer_options.chunk_size = transfer_options.chunk_size.min(RTC_MAX_CHUNK_SIZE);
        ensure_turn_server(&mut ice_servers, &relay_server_url, &my_peer_id, sink);

        let first = self.receive_file_remote_attempt(
            &output_dir,
            &relay_server_url,
            &session_id,
            &my_peer_id,
            &ice_servers,
            connect_timeout_secs,
            device_name.as_deref(),
            auto_accept,
            &transfer_options,
            qr_security,
            sink,
            false,
        );
        let Err(error) = &first else {
            return first;
        };
        if !should_retry_via_relay(error, &ice_servers) || self.control.is_cancelled() {
            return first;
        }
        sink.emit(PlenumEvent::Log {
            level: LogLevel::Warn,
            message: format!(
                "DIAG rtc: receive failed on dead/timed-out path ({error}); retrying once via forced TURN relay"
            ),
        });
        thread::sleep(RELAY_RETRY_DELAY_RECEIVE);
        if self.control.is_cancelled() {
            return first;
        }
        self.receive_file_remote_attempt(
            &output_dir,
            &relay_server_url,
            &session_id,
            &my_peer_id,
            &ice_servers,
            connect_timeout_secs,
            device_name.as_deref(),
            auto_accept,
            &transfer_options,
            qr_security,
            sink,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn receive_file_remote_attempt<S: EventSink>(
        &mut self,
        output_dir: &Path,
        relay_server_url: &str,
        session_id: &str,
        my_peer_id: &str,
        ice_servers: &[IceServer],
        connect_timeout_secs: u64,
        device_name: Option<&str>,
        auto_accept: bool,
        options: &crate::app::types::TransferOptions,
        qr_security: QrSecurity<'_>,
        sink: &mut S,
        force_relay: bool,
    ) -> Result<TransferSummary, AppError> {
        create_dir_all(output_dir)?;
        let control = self.control.clone();
        control.reset_decision();

        sink.emit(PlenumEvent::Transfer(TransferEvent::StateChanged {
            direction: TransferDirection::Receive,
            state: ConnectionState::SignalingConnected,
            peer: Some(session_id.to_string()),
        }));

        let transport = RtcTransport::connect_as_answerer_cancellable(
            relay_server_url,
            session_id,
            my_peer_id,
            ice_servers.to_vec(),
            Duration::from_secs(connect_timeout_secs),
            force_relay,
            control.cancel_flag(),
        )
        .map_err(|error| rtc_connect_error(error, TransferDirection::Receive, sink))?;
        let mut transport = receive_rtc_security(Box::new(transport), qr_security, &control)?;

        sink.emit(PlenumEvent::Transfer(TransferEvent::StateChanged {
            direction: TransferDirection::Receive,
            state: ConnectionState::Connected,
            peer: Some(session_id.to_string()),
        }));

        run_receive_transfer(
            &mut transport,
            sink,
            output_dir,
            options,
            session_id.to_string(),
            &control,
            auto_accept,
            device_name,
        )
    }

    pub fn receive_file_unified<S: EventSink>(
        &mut self,
        mut request: ReceiveUnifiedRequest,
        sink: &mut S,
    ) -> Result<TransferSummary, AppError> {
        let startup_started = Instant::now();
        validate_receive_unified_request(&request)?;
        create_dir_all(&request.output_dir)?;
        let control = self.control.clone();
        control.reset_decision();

        let listener = TcpListener::bind(format!("0.0.0.0:{}", request.port))?;
        listener.set_nonblocking(true)?;
        let actual_port = listener.local_addr()?.port();

        let token = PairingToken::generate();
        let pin_code = token.code().to_string();

        let mut secret_bytes = [0_u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut secret_bytes);
        let secret = x25519_dalek::StaticSecret::from(secret_bytes);
        let public = x25519_dalek::PublicKey::from(&secret);
        let public_key_hex = hex_encode(public.as_bytes());
        let mut qr_bytes = [0_u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut qr_bytes);
        let qr_secret = hex_encode(&qr_bytes);

        let lan_cancel = Arc::new(AtomicBool::new(false));
        let rtc_cancel = Arc::new(AtomicBool::new(false));

        enum IncomingUnified {
            Local(Box<dyn Transport + Send>, String),
            Internet(Box<dyn Transport + Send>, String),
            Event(PlenumEvent),
        }

        let (tx, rx) = std::sync::mpsc::channel();

        // Spawn LAN acceptor
        let tx_lan = tx.clone();
        let lan_cancel_clone = lan_cancel.clone();
        let control_cancel_lan = control.cancel_flag();
        let require_pin = request.require_pin;
        let expected_pin = pin_code.clone();
        let identity_secret = secret_bytes;
        let lan_qr_secret = qr_secret.clone();

        let lan_thread = thread::spawn(move || {
            while !lan_cancel_clone.load(Ordering::Relaxed)
                && !control_cancel_lan.load(Ordering::Relaxed)
            {
                match listener.accept() {
                    Ok((stream, addr)) => {
                        let _ = stream.set_nonblocking(false);
                        let peer_str = addr.to_string();
                        if let Ok(tcp) = TcpTransport::from_stream(stream)
                            && let Ok(sec) = SecureTransport::accept_with_qr(
                                tcp,
                                require_pin.then_some(expected_pin.as_str()),
                                Some(&identity_secret),
                                Some(&lan_qr_secret),
                            )
                        {
                            let _ = tx_lan.send(IncomingUnified::Local(Box::new(sec), peer_str));
                            break;
                        }
                    }
                    Err(ref e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        thread::sleep(Duration::from_millis(25));
                    }
                    Err(_) => break,
                }
            }
        });

        sink.emit(PlenumEvent::Transfer(TransferEvent::Listening {
            port: actual_port,
            pin: Some(pin_code.clone()),
            public_key: Some(public_key_hex),
            qr_secret: Some(qr_secret.clone()),
        }));
        sink.emit(PlenumEvent::Transfer(TransferEvent::StateChanged {
            direction: TransferDirection::Receive,
            state: ConnectionState::Listening,
            peer: Some(format!("0.0.0.0:{}", actual_port)),
        }));
        sink.emit(PlenumEvent::Log {
            level: LogLevel::Info,
            message: format!(
                "DIAG unified receive: local QR ready elapsed_ms={}; internet setup runs independently",
                startup_started.elapsed().as_millis(),
            ),
        });

        // Spawn WebRTC answerer
        let tx_rtc = tx;
        let rtc_cancel_clone = rtc_cancel.clone();
        let control_cancel_rtc = control.cancel_flag();
        let relay_url = request.relay_server_url.clone();
        let session_id = request.session_id.clone();
        let my_peer_id = request.my_peer_id.clone();
        let mut ice_servers = request.ice_servers.clone();
        let connect_timeout = Duration::from_secs(request.connect_timeout_secs);

        let rtc_thread = thread::spawn(move || {
            let combined_cancel = Arc::new(AtomicBool::new(false));
            let cc = combined_cancel.clone();
            let rc = rtc_cancel_clone.clone();
            let ctrl = control_cancel_rtc.clone();

            let watcher = thread::spawn(move || {
                while !rc.load(Ordering::Relaxed)
                    && !ctrl.load(Ordering::Relaxed)
                    && !cc.load(Ordering::Relaxed)
                {
                    thread::sleep(Duration::from_millis(50));
                }
                cc.store(true, Ordering::Relaxed);
            });

            // Fetch TURN only in the internet worker. Its cancellation covers
            // credential lookup as well as signaling, so a fast LAN connection
            // (or page teardown) never joins an outstanding network timeout.
            ensure_turn_server_cancellable(
                &mut ice_servers,
                &relay_url,
                &my_peer_id,
                Some(combined_cancel.clone()),
                &mut |event| {
                    let _ = tx_rtc.send(IncomingUnified::Event(event));
                },
            );
            let outcome = if combined_cancel.load(Ordering::Relaxed) {
                None
            } else {
                RtcTransport::connect_as_answerer_cancellable(
                    &relay_url,
                    &session_id,
                    &my_peer_id,
                    ice_servers.clone(),
                    connect_timeout,
                    false,
                    combined_cancel.clone(),
                )
                .ok()
            };
            combined_cancel.store(true, Ordering::Relaxed);
            let _ = watcher.join();

            if let Some(transport) = outcome {
                let _ = tx_rtc.send(IncomingUnified::Internet(Box::new(transport), session_id));
            }
            ice_servers
        });

        // Main thread waits for whichever transport connects first
        let incoming = loop {
            if control.is_cancelled() {
                lan_cancel.store(true, Ordering::Relaxed);
                rtc_cancel.store(true, Ordering::Relaxed);
                let _ = lan_thread.join();
                let _ = rtc_thread.join();
                sink.emit(PlenumEvent::Transfer(TransferEvent::Cancelled {
                    direction: TransferDirection::Receive,
                }));
                return Err(AppError::Cancelled);
            }

            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(IncomingUnified::Event(event)) => sink.emit(event),
                Ok(conn) => break conn,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    lan_cancel.store(true, Ordering::Relaxed);
                    rtc_cancel.store(true, Ordering::Relaxed);
                    let _ = lan_thread.join();
                    let _ = rtc_thread.join();
                    // Listener shutdown can drop the last sender while this
                    // thread is waiting. Cancellation still wins that race.
                    if control.is_cancelled() {
                        sink.emit(PlenumEvent::Transfer(TransferEvent::Cancelled {
                            direction: TransferDirection::Receive,
                        }));
                        return Err(AppError::Cancelled);
                    }
                    return Err(AppError::Io(std::io::Error::new(
                        std::io::ErrorKind::ConnectionAborted,
                        "All connection listeners terminated without connection",
                    )));
                }
            }
        };

        // Disarm and clean up the inactive path
        lan_cancel.store(true, Ordering::Relaxed);
        rtc_cancel.store(true, Ordering::Relaxed);
        let _ = lan_thread.join();
        if let Ok(ice_servers) = rtc_thread.join() {
            // Reuse credentials already obtained if an established LAN path
            // later needs the authenticated WebRTC fallback.
            request.ice_servers = ice_servers;
        }

        match incoming {
            IncomingUnified::Local(mut transport, peer) => {
                sink.emit(PlenumEvent::Transfer(TransferEvent::PathSelected {
                    direction: TransferDirection::Receive,
                    path: SelectedPath::Local {
                        address: peer.clone(),
                    },
                    description: format!("Local network direct connection ({})", peer),
                }));
                sink.emit(PlenumEvent::Transfer(TransferEvent::StateChanged {
                    direction: TransferDirection::Receive,
                    state: ConnectionState::Connected,
                    peer: Some(peer.clone()),
                }));
                if !transport.is_pairing_authenticated()
                    && request.options.require_verification
                    && let Some(sas) = transport.sas_code()
                {
                    sink.emit(PlenumEvent::Transfer(TransferEvent::VerificationCode(sas)));
                }
                let res = run_receive_transfer(
                    &mut transport,
                    sink,
                    &request.output_dir,
                    &request.options,
                    peer,
                    &control,
                    request.auto_accept,
                    request.device_name.as_deref(),
                );

                match res {
                    Ok(summary) => Ok(summary),
                    Err(AppError::Cancelled) => Err(AppError::Cancelled),
                    Err(e) if should_fallback_from_lan(&e) && !control.is_cancelled() => {
                        sink.emit(PlenumEvent::Log {
                            level: LogLevel::Warn,
                            message: format!(
                                "Local direct connection interrupted ({e}); falling back to WebRTC room {}",
                                request.session_id
                            ),
                        });
                        sink.emit(PlenumEvent::Transfer(TransferEvent::PathSelected {
                            direction: TransferDirection::Receive,
                            path: SelectedPath::Internet {
                                room_code: request.session_id.clone(),
                                is_relayed: false,
                            },
                            description:
                                "Reconnecting over WebRTC; determining direct or relay connection"
                                    .to_string(),
                        }));
                        self.receive_file_remote(
                            request.output_dir,
                            request.relay_server_url,
                            request.session_id,
                            request.my_peer_id,
                            request.ice_servers,
                            request.connect_timeout_secs,
                            request.device_name,
                            request.auto_accept,
                            &request.options,
                            (&secret_bytes, &qr_secret),
                            sink,
                        )
                    }
                    Err(e) => Err(e),
                }
            }
            IncomingUnified::Event(_) => unreachable!("worker events are handled while waiting"),
            IncomingUnified::Internet(transport, room) => {
                let mut transport =
                    receive_rtc_security(transport, (&secret_bytes, &qr_secret), &control)?;
                let relayed = transport.is_relayed().unwrap_or(false);
                sink.emit(PlenumEvent::Transfer(TransferEvent::PathSelected {
                    direction: TransferDirection::Receive,
                    path: SelectedPath::Internet {
                        room_code: room.clone(),
                        is_relayed: relayed,
                    },
                    description: format!(
                        "WebRTC connection ({})",
                        if relayed { "relay" } else { "direct" }
                    ),
                }));
                sink.emit(PlenumEvent::Transfer(TransferEvent::StateChanged {
                    direction: TransferDirection::Receive,
                    state: ConnectionState::Connected,
                    peer: Some(room.clone()),
                }));
                let mut internet_options = request.options.clone();
                internet_options.chunk_size = internet_options.chunk_size.min(RTC_MAX_CHUNK_SIZE);
                run_receive_transfer(
                    &mut transport,
                    sink,
                    &request.output_dir,
                    &internet_options,
                    room,
                    &control,
                    request.auto_accept,
                    request.device_name.as_deref(),
                )
            }
        }
    }

    pub fn benchmark<S: EventSink>(
        &mut self,
        request: BenchmarkRequest,
        sink: &mut S,
    ) -> Result<BenchmarkSummary, AppError> {
        if request.size_mb == 0 {
            return Err(AppError::InvalidRequest(
                "benchmark size must be greater than zero".into(),
            ));
        }
        if request.iterations == 0 {
            return Err(AppError::InvalidRequest(
                "benchmark iterations must be greater than zero".into(),
            ));
        }
        if request.options.chunk_size == 0 || request.options.window_size == 0 {
            return Err(AppError::InvalidRequest(
                "transfer tuning values must be greater than zero".into(),
            ));
        }

        sink.emit(PlenumEvent::Benchmark(BenchmarkEvent::Started {
            size_mb: request.size_mb,
            iterations: request.iterations,
            latency_ticks: request.latency_ticks,
        }));

        let size_bytes = request.size_mb * 1024 * 1024;
        let payload: Vec<u8> = (0..size_bytes).map(|idx| (idx % 251) as u8).collect();
        let mut total_secs = 0.0;
        let mut iterations = Vec::with_capacity(request.iterations);

        for iteration in 0..request.iterations {
            let started = Instant::now();
            let packets = chunk_bytes(&payload, request.options.chunk_size)?;
            let mut sender =
                SenderWindow::new(request.options.window_size, request.options.timeout_ticks)?;
            for packet in packets {
                sender.enqueue(packet)?;
            }
            let mut receiver = ReceiverWindow::new();
            let mut data_transport = MemoryTransport::new(MemoryTransportConfig {
                latency_ticks: request.latency_ticks,
                reorder_every: Some(3),
                ..MemoryTransportConfig::default()
            });
            let mut control_transport = MemoryTransport::new(MemoryTransportConfig {
                latency_ticks: request.latency_ticks,
                ..MemoryTransportConfig::default()
            });
            let mut restored = Vec::with_capacity(payload.len());
            let mut peak_sender_buffered_bytes = 0usize;
            let mut peak_receiver_buffered_bytes = 0usize;

            for tick in 0..200_000_u64 {
                peak_sender_buffered_bytes =
                    peak_sender_buffered_bytes.max(sender.buffered_payload_bytes());
                peak_receiver_buffered_bytes =
                    peak_receiver_buffered_bytes.max(receiver.buffered_payload_bytes());

                sender.retransmit_due(&mut data_transport, tick)?;
                sender.send_available(&mut data_transport, tick)?;

                while let Some(frame) = data_transport.recv()? {
                    let packet = parse_packet(&frame)?;
                    let controls = receiver.receive_data_packet(packet)?;
                    for (_, payload) in receiver.drain_ordered_packets() {
                        restored.extend_from_slice(&payload);
                    }
                    for control in controls {
                        control_transport.send(&encode_packet(&control)?)?;
                    }
                }

                while let Some(frame) = control_transport.recv()? {
                    let control = parse_packet(&frame)?;
                    sender.handle_control_packet(&control)?;
                }

                if sender.is_empty() && restored == payload {
                    break;
                }

                data_transport.tick();
                control_transport.tick();
            }

            let secs = started.elapsed().as_secs_f64();
            total_secs += secs;
            let iteration_summary = BenchmarkIterationSummary {
                iteration: iteration + 1,
                throughput_mib_s: if secs > 0.0 {
                    (size_bytes as f64 / (1024.0 * 1024.0)) / secs
                } else {
                    0.0
                },
                peak_sender_buffered_bytes,
                peak_receiver_buffered_bytes,
            };
            sink.emit(PlenumEvent::Benchmark(BenchmarkEvent::IterationCompleted(
                iteration_summary.clone(),
            )));
            iterations.push(iteration_summary);
        }

        let summary = BenchmarkSummary {
            size_mb: request.size_mb,
            average_throughput_mib_s: if total_secs.is_normal() {
                (size_bytes as f64 / (1024.0 * 1024.0)) / (total_secs / request.iterations as f64)
            } else {
                0.0
            },
            iterations,
        };
        sink.emit(PlenumEvent::Benchmark(BenchmarkEvent::Completed(
            summary.clone(),
        )));
        Ok(summary)
    }
}

fn validate_send_unified_request(request: &SendUnifiedRequest) -> Result<(), AppError> {
    require_permission(
        &request.permissions,
        PermissionKind::FileSystemRead,
        "send_file_unified",
    )?;
    validate_remote_request_fields(
        &request.relay_server_url,
        &request.payload.room_code,
        request.connect_timeout_secs,
    )?;
    validate_transfer_options(&request.options)?;
    if request
        .payload
        .public_key
        .as_deref()
        .is_some_and(|pk| hex_decode(pk).is_none())
    {
        return Err(AppError::InvalidRequest(
            "Invalid receiver public key in QR payload".into(),
        ));
    }
    if let Some(token) = &request.payload.qr_secret
        && (token.len() != 64
            || !token.bytes().all(|b| b.is_ascii_hexdigit())
            || request.payload.public_key.is_none())
    {
        return Err(AppError::InvalidRequest(
            "QR authentication requires a valid session token and receiver public key".into(),
        ));
    }
    Ok(())
}

fn validate_receive_unified_request(request: &ReceiveUnifiedRequest) -> Result<(), AppError> {
    require_permission(
        &request.permissions,
        PermissionKind::FileSystemWrite,
        "receive_file_unified",
    )?;
    require_permission(
        &request.permissions,
        PermissionKind::LocalNetwork,
        "receive_file_unified",
    )?;
    validate_remote_request_fields(
        &request.relay_server_url,
        &request.session_id,
        request.connect_timeout_secs,
    )?;
    validate_transfer_options(&request.options)?;
    Ok(())
}

fn validate_remote_request_fields(
    relay_server_url: &str,
    session_id: &str,
    connect_timeout_secs: u64,
) -> Result<(), AppError> {
    if relay_server_url.trim().is_empty() {
        return Err(AppError::InvalidRequest(
            "relay server url must not be empty".into(),
        ));
    }
    if session_id.trim().is_empty() {
        return Err(AppError::InvalidRequest(
            "session id must not be empty".into(),
        ));
    }
    if connect_timeout_secs == 0 {
        return Err(AppError::InvalidRequest(
            "connect timeout must be greater than zero".into(),
        ));
    }
    Ok(())
}

fn validate_transfer_options(options: &crate::app::types::TransferOptions) -> Result<(), AppError> {
    if options.chunk_size == 0 {
        return Err(AppError::InvalidRequest(
            "chunk size must be greater than zero".into(),
        ));
    }
    if options.window_size == 0 {
        return Err(AppError::InvalidRequest(
            "window size must be greater than zero".into(),
        ));
    }
    Ok(())
}

fn require_permission(
    permissions: &CorePermissions,
    kind: PermissionKind,
    operation: &'static str,
) -> Result<(), AppError> {
    let granted = match kind {
        PermissionKind::LocalNetwork => permissions.local_network,
        PermissionKind::FileSystemRead => permissions.file_system_read,
        PermissionKind::FileSystemWrite => permissions.file_system_write,
        PermissionKind::BackgroundTransfer => permissions.background_transfer,
    };

    if granted {
        Ok(())
    } else {
        Err(AppError::PermissionDenied {
            permission: kind,
            operation,
        })
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

const START_PAYLOAD_V2_SENTINEL: u8 = 0xFF;
fn encode_start_payload(file_size: u64, file_name: &str, device_name: Option<&str>) -> Vec<u8> {
    let name_bytes = file_name.as_bytes();
    match device_name {
        None => {
            let mut payload = Vec::with_capacity(8 + name_bytes.len());
            payload.extend_from_slice(&file_size.to_be_bytes());
            payload.extend_from_slice(name_bytes);
            payload
        }
        Some(device_name) => {
            let mut payload = Vec::with_capacity(11 + name_bytes.len() + device_name.len());
            payload.push(START_PAYLOAD_V2_SENTINEL);
            payload.extend_from_slice(&file_size.to_be_bytes());
            payload.extend_from_slice(&(name_bytes.len() as u16).to_be_bytes());
            payload.extend_from_slice(name_bytes);
            payload.extend_from_slice(device_name.as_bytes());
            payload
        }
    }
}

fn parse_start_payload(payload: &[u8]) -> Result<(u64, String, Option<String>), AppError> {
    if payload.first() == Some(&START_PAYLOAD_V2_SENTINEL) {
        if payload.len() < 11 {
            return Err(AppError::InvalidRequest(
                "versioned start packet payload is too short".into(),
            ));
        }
        let mut size_bytes = [0u8; 8];
        size_bytes.copy_from_slice(&payload[1..9]);
        let file_size = u64::from_be_bytes(size_bytes);
        let name_len = u16::from_be_bytes([payload[9], payload[10]]) as usize;
        if payload.len() < 11 + name_len {
            return Err(AppError::InvalidRequest(
                "start packet file name is truncated".into(),
            ));
        }
        let file_name = String::from_utf8_lossy(&payload[11..11 + name_len]).into_owned();
        let device_bytes = &payload[11 + name_len..];
        let sender_name = if device_bytes.is_empty() {
            None
        } else {
            Some(String::from_utf8_lossy(device_bytes).into_owned())
        };
        Ok((file_size, file_name, sender_name))
    } else {
        if payload.len() < 8 {
            return Err(AppError::InvalidRequest(
                "start packet payload must contain file size".into(),
            ));
        }
        let mut size_bytes = [0u8; 8];
        size_bytes.copy_from_slice(&payload[0..8]);
        let file_size = u64::from_be_bytes(size_bytes);
        let file_name = String::from_utf8_lossy(&payload[8..]).into_owned();
        Ok((file_size, file_name, None))
    }
}

fn parse_accept_payload(payload: &[u8]) -> Option<String> {
    if payload.is_empty() {
        None
    } else {
        Some(String::from_utf8_lossy(payload).into_owned())
    }
}

fn transfer_mode<T: Transport + ?Sized>(transport: &T) -> TransferMode {
    match transport.is_relayed() {
        None => TransferMode::Lan,
        Some(false) => TransferMode::Direct,
        Some(true) => TransferMode::Relay,
    }
}

fn error_category(error: &AppError) -> String {
    match error {
        AppError::Transport(error) => format!("transport::{error:?}"),
        AppError::Stalled(_) => "stalled".to_string(),
        AppError::Cancelled => "cancelled".to_string(),
        AppError::Rejected(_) => "rejected".to_string(),
        AppError::Io(error) => format!("io::{:?}", error.kind()),
        _ => error.to_string(),
    }
}

fn emit_failed<S: EventSink>(
    sink: &mut S,
    direction: TransferDirection,
    error: &AppError,
    partial_saved: bool,
) {
    if matches!(error, AppError::Cancelled | AppError::Rejected(_)) {
        return;
    }
    let (message, recoverable) = match direction {
        TransferDirection::Receive if partial_saved => (
            "Connection lost. Your partial transfer was saved and can be resumed.".to_string(),
            true,
        ),
        TransferDirection::Receive => ("The sender stopped responding.".to_string(), false),
        TransferDirection::Send => ("The receiver stopped responding.".to_string(), false),
    };
    sink.emit(PlenumEvent::Transfer(TransferEvent::Failed {
        direction,
        message,
        recoverable,
    }));
}

fn emit_sender_failure<S: EventSink>(
    sink: &mut S,
    error: &AppError,
    bytes_sent: u64,
    bytes_acked: u64,
    sequence_no: u32,
    last_ack: Instant,
) {
    if matches!(error, AppError::Cancelled | AppError::Rejected(_)) {
        return;
    }
    sink.emit(PlenumEvent::Log {
        level: LogLevel::Error,
        message: format!(
            "DIAG send failure: bytes_sent={bytes_sent} bytes_acked={bytes_acked} outstanding={} sequence={sequence_no} last_ack_ms={} category={} error={error}",
            bytes_sent.saturating_sub(bytes_acked),
            last_ack.elapsed().as_millis(),
            error_category(error),
        ),
    });
    emit_failed(sink, TransferDirection::Send, error, false);
}

fn save_receive_failure_checkpoint(
    file: &mut Option<BufWriter<File>>,
    checkpoint: &mut Option<ResumeCheckpoint>,
    checkpoint_path: Option<&Path>,
    next_sequence: u32,
    bytes_received: u64,
) -> bool {
    let Some(checkpoint) = checkpoint.as_mut() else {
        return false;
    };
    if file.as_mut().is_some_and(|file| file.flush().is_err()) {
        return false;
    }
    checkpoint.update(next_sequence, bytes_received);
    checkpoint_path.is_some_and(|path| checkpoint.save(path).is_ok())
}

#[allow(clippy::too_many_arguments)]
fn run_send_transfer<T: Transport, S: EventSink>(
    transport: &mut T,
    sink: &mut S,
    file: &mut File,
    file_size: u64,
    file_name: &str,
    options: &crate::app::types::TransferOptions,
    peer_label: Option<String>,
    control: &SessionControl,
    device_name: Option<&str>,
) -> Result<TransferSummary, AppError> {
    let file_name = file_name.to_string();

    sink.emit(PlenumEvent::Transfer(
        TransferEvent::ConnectionEstablished {
            direction: TransferDirection::Send,
            mode: transfer_mode(transport),
        },
    ));

    transport.send(&encode_packet(&Packet::new(
        PacketType::Start,
        0,
        encode_start_payload(file_size, &file_name, device_name),
    ))?)?;

    sink.emit(PlenumEvent::Transfer(TransferEvent::AwaitingApproval {
        direction: TransferDirection::Send,
        file_name: file_name.clone(),
    }));
    let (mut sequence_no, resume_bytes, receiver_name, receiver_streams) =
        wait_for_accept(transport, control, sink, TransferDirection::Send)?;

    let started_at = Instant::now();

    if resume_bytes > 0 {
        sink.emit(PlenumEvent::Transfer(TransferEvent::Resumed {
            direction: TransferDirection::Send,
            next_sequence: sequence_no,
            resumed_bytes: resume_bytes,
        }));
        file.seek(SeekFrom::Start(resume_bytes))?;
    }

    sink.emit(PlenumEvent::Transfer(TransferEvent::Started {
        direction: TransferDirection::Send,
        file_name: file_name.clone(),
        total_bytes: file_size,
        resumed_bytes: resume_bytes,
    }));

    sink.emit(PlenumEvent::Log {
        level: LogLevel::Info,
        message: format!(
            "DIAG send: transfer loop start, file={file_name} size={file_size} chunk={} window={}",
            options.chunk_size, options.window_size
        ),
    });

    // Streaming mode: only over TCP (is_relayed() is None on the LAN path) and
    // only when the receiver offered it during the accept handshake. The
    // confirmation Resume must precede the first Data packet; TCP ordering
    // guarantees the receiver switches modes before any data arrives.
    let streaming = receiver_streams && transport.is_relayed().is_none();
    if streaming {
        transport.send(&encode_packet(&Packet::new(
            PacketType::Resume,
            0,
            STREAM_MODE_MAGIC.to_vec(),
        ))?)?;
        sink.emit(PlenumEvent::Log {
            level: LogLevel::Info,
            message: "DIAG send: streaming mode enabled (cumulative ACKs over TCP)".to_string(),
        });
        run_streaming_send_loop(
            transport,
            sink,
            file,
            file_size,
            options,
            sequence_no,
            resume_bytes,
            control,
        )?;
    } else {
        run_windowed_send_loop(
            transport,
            sink,
            file,
            file_size,
            options,
            &mut sequence_no,
            resume_bytes,
            control,
        )?;

        transport.send(&encode_packet(&Packet::new(
            PacketType::Finish,
            sequence_no,
            Vec::new(),
        ))?)?;
    }

    let mode = transfer_mode(transport);
    transport.close()?;

    let summary = TransferSummary {
        direction: TransferDirection::Send,
        file_name,
        peer: peer_label,
        peer_name: receiver_name,
        mode,
        total_bytes: file_size,
        transferred_bytes: file_size,
        resumed_bytes: resume_bytes,
        elapsed_ms: started_at.elapsed().as_millis(),
    };
    sink.emit(PlenumEvent::Transfer(TransferEvent::Completed(
        summary.clone(),
    )));
    sink.emit(PlenumEvent::Transfer(TransferEvent::StateChanged {
        direction: TransferDirection::Send,
        state: ConnectionState::Closed,
        peer: summary.peer.clone(),
    }));
    Ok(summary)
}

// Legacy send path: sliding window with per-packet ACKs and retransmits.
#[allow(clippy::too_many_arguments)]
fn run_windowed_send_loop<T: Transport, S: EventSink>(
    transport: &mut T,
    sink: &mut S,
    file: &mut File,
    file_size: u64,
    options: &crate::app::types::TransferOptions,
    sequence_no: &mut u32,
    resume_bytes: u64,
    control: &SessionControl,
) -> Result<(), AppError> {
    let mut sender = SenderWindow::new(options.window_size, options.timeout_ticks)?;
    let mut ack_sizes = BTreeMap::<u32, usize>::new();
    let mut file_done = resume_bytes >= file_size;
    let mut buffer = vec![0u8; options.chunk_size];
    let mut bytes_acked = resume_bytes;
    let mut bytes_sent = resume_bytes;
    let mut last_inbound = Instant::now();
    let mut last_progress_emit = Instant::now() - PROGRESS_EMIT_INTERVAL;
    let mut progress_dirty = false;

    let mut diag_acks_recv: u64 = 0;
    let mut diag_data_sent: u64 = 0;
    let mut diag_last = now_ms();

    loop {
        let mut made_progress = false;

        if control.is_cancelled() {
            let _ = transport.send(&encode_packet(&Packet::new(
                PacketType::Close,
                *sequence_no,
                CLOSE_REASON_CANCELLED.as_bytes().to_vec(),
            ))?);
            let _ = transport.close();
            sink.emit(PlenumEvent::Transfer(TransferEvent::Cancelled {
                direction: TransferDirection::Send,
            }));
            sink.emit(PlenumEvent::Log {
                level: LogLevel::Info,
                message: format!(
                    "DIAG send cancelled: bytes_sent={bytes_sent} bytes_acked={bytes_acked} sequence={}",
                    *sequence_no
                ),
            });
            return Err(AppError::Cancelled);
        }

        let now = now_ms();
        while !file_done && sender.pending_len() < options.window_size * 2 {
            let n = file.read(&mut buffer)?;
            if n == 0 {
                file_done = true;
                break;
            }

            let packet = Packet::new(PacketType::Data, *sequence_no, buffer[..n].to_vec());
            sender.enqueue(packet)?;
            ack_sizes.insert(*sequence_no, n);
            bytes_sent = bytes_sent.saturating_add(n as u64);
            *sequence_no = sequence_no.saturating_add(1);
            made_progress = true;
        }

        while let Some(frame) = transport.recv().map_err(|error| {
            let error = AppError::from(error);
            emit_sender_failure(
                sink,
                &error,
                bytes_sent,
                bytes_acked,
                *sequence_no,
                last_inbound,
            );
            error
        })? {
            made_progress = true;
            last_inbound = Instant::now();
            let ctrl_packet = parse_packet(&frame)?;
            match ctrl_packet.packet_type {
                PacketType::Close => {
                    let reason = String::from_utf8_lossy(&ctrl_packet.payload).into_owned();
                    sink.emit(PlenumEvent::Transfer(TransferEvent::Declined {
                        direction: TransferDirection::Send,
                        reason: reason.clone(),
                    }));
                    sink.emit(PlenumEvent::Log {
                        level: LogLevel::Info,
                        message: format!("DIAG send declined: reason={reason}"),
                    });
                    let error = AppError::Rejected(rejection_message(&reason));
                    return Err(error);
                }
                PacketType::Accept | PacketType::Resume | PacketType::Auth => continue,
                _ => {}
            }
            if ctrl_packet.packet_type == PacketType::Ack {
                diag_acks_recv = diag_acks_recv.saturating_add(1);
                if let Some(size) = ack_sizes.remove(&ctrl_packet.sequence_no) {
                    bytes_acked = bytes_acked.saturating_add(size as u64);
                    progress_dirty = true;
                }
            }
            sender.handle_control_packet(&ctrl_packet)?;
        }

        if progress_dirty
            && (last_progress_emit.elapsed() >= PROGRESS_EMIT_INTERVAL || bytes_acked >= file_size)
        {
            progress_dirty = false;
            last_progress_emit = Instant::now();
            sink.emit(PlenumEvent::Transfer(TransferEvent::Progress {
                direction: TransferDirection::Send,
                transferred_bytes: bytes_acked.min(file_size),
                total_bytes: file_size,
            }));
        }

        let retransmitted = sender.retransmit_due(transport, now).map_err(|error| {
            let error = AppError::from(error);
            emit_sender_failure(
                sink,
                &error,
                bytes_sent,
                bytes_acked,
                *sequence_no,
                last_inbound,
            );
            error
        })?;
        made_progress |= retransmitted > 0;
        let just_sent = sender.send_available(transport, now).map_err(|error| {
            let error = AppError::from(error);
            emit_sender_failure(
                sink,
                &error,
                bytes_sent,
                bytes_acked,
                *sequence_no,
                last_inbound,
            );
            error
        })?;
        made_progress |= just_sent > 0;
        diag_data_sent = diag_data_sent.saturating_add(just_sent as u64);

        if now.saturating_sub(diag_last) >= 1000 {
            diag_last = now;
            sink.emit(PlenumEvent::Log {
                level: LogLevel::Info,
                message: format!(
                    "DIAG send: data_sent={diag_data_sent} acks_recv={diag_acks_recv} bytes_acked={bytes_acked} in_flight={} pending={} seq_next={sequence_no}",
                    sender.in_flight_len(),
                    sender.pending_len()
                ),
            });
        }

        for diag in transport.poll_diagnostics() {
            sink.emit(PlenumEvent::Log {
                level: LogLevel::Info,
                message: diag,
            });
        }

        if file_done && sender.is_empty() {
            break;
        }

        if !sender.is_empty() && last_inbound.elapsed() >= SEND_STALL_TIMEOUT {
            let error = AppError::Stalled(format!(
                "no packets from receiver for {}s ({} in flight, {} pending)",
                SEND_STALL_TIMEOUT.as_secs(),
                sender.in_flight_len(),
                sender.pending_len()
            ));
            emit_sender_failure(
                sink,
                &error,
                bytes_sent,
                bytes_acked,
                *sequence_no,
                last_inbound,
            );
            return Err(error);
        }

        if !made_progress {
            thread::sleep(IDLE_POLL_INTERVAL);
        }
    }

    if progress_dirty {
        sink.emit(PlenumEvent::Transfer(TransferEvent::Progress {
            direction: TransferDirection::Send,
            transferred_bytes: bytes_acked.min(file_size),
            total_bytes: file_size,
        }));
    }

    sink.emit(PlenumEvent::Log {
        level: LogLevel::Info,
        message: format!(
            "DIAG send: transfer loop END data_sent={diag_data_sent} acks_recv={diag_acks_recv} bytes_acked={bytes_acked}"
        ),
    });
    Ok(())
}

/// Streaming send path (TCP only, negotiated via `STREAM_MODE_MAGIC`): Data
/// packets are written back-to-back while the transport's bounded nonblocking
/// write loop provides backpressure, and sparse cumulative ACKs drive progress
/// reporting. No retransmits.
#[allow(clippy::too_many_arguments)]
fn run_streaming_send_loop<T: Transport, S: EventSink>(
    transport: &mut T,
    sink: &mut S,
    file: &mut File,
    file_size: u64,
    options: &crate::app::types::TransferOptions,
    mut sequence_no: u32,
    resume_bytes: u64,
    control: &SessionControl,
) -> Result<(), AppError> {
    let chunk_size = options.chunk_size;
    let configured_window = (chunk_size as u64).saturating_mul(options.window_size as u64);
    let max_in_flight = configured_window
        .clamp(STREAM_ACK_INTERVAL_BYTES, STREAM_MAX_IN_FLIGHT_BYTES)
        .max(chunk_size as u64);
    let mut buffer = vec![0u8; chunk_size];
    let mut ack_sizes = BTreeMap::<u32, usize>::new();
    let mut bytes_acked = resume_bytes;
    let mut bytes_sent = resume_bytes;
    let mut file_done = resume_bytes >= file_size;
    let mut finish_sent = false;
    let mut last_finish_sent = Instant::now();
    let mut last_inbound = Instant::now();
    let mut last_progress_emit = Instant::now() - PROGRESS_EMIT_INTERVAL;
    let mut diag_data_sent: u64 = 0;
    let mut diag_acks_recv: u64 = 0;
    let mut diag_last = now_ms();

    sink.emit(PlenumEvent::Log {
        level: LogLevel::Info,
        message: format!("DIAG send: streaming backpressure max_in_flight={max_in_flight} bytes"),
    });

    loop {
        let mut made_progress = false;

        if control.is_cancelled() {
            let _ = transport.send(&encode_packet(&Packet::new(
                PacketType::Close,
                sequence_no,
                CLOSE_REASON_CANCELLED.as_bytes().to_vec(),
            ))?);
            let _ = transport.close();
            sink.emit(PlenumEvent::Transfer(TransferEvent::Cancelled {
                direction: TransferDirection::Send,
            }));
            sink.emit(PlenumEvent::Log {
                level: LogLevel::Info,
                message: format!(
                    "DIAG send cancelled: bytes_sent={bytes_sent} bytes_acked={bytes_acked} sequence={sequence_no}"
                ),
            });
            return Err(AppError::Cancelled);
        }

        let remaining = file_size.saturating_sub(bytes_sent);
        if remaining == 0 {
            file_done = true;
        }

        let next_chunk_len = remaining.min(chunk_size as u64) as usize;
        let in_flight = bytes_sent.saturating_sub(bytes_acked);
        let window_full =
            !file_done && in_flight.saturating_add(next_chunk_len as u64) > max_in_flight;

        // Empty nonblocking polls are cheap, so drain all currently available
        // control frames on every iteration.
        loop {
            // Fully acknowledged: stop draining. The receiver tears its side
            // down after the final cumulative ACK, so another recv could turn
            // the expected EOF into a spurious error.
            if file_done && bytes_acked >= file_size {
                break;
            }
            let frame = match transport.recv() {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(error) => {
                    if file_done && bytes_acked >= file_size {
                        break;
                    }
                    let error = AppError::from(error);
                    emit_sender_failure(
                        sink,
                        &error,
                        bytes_sent,
                        bytes_acked,
                        sequence_no,
                        last_inbound,
                    );
                    return Err(error);
                }
            };
            made_progress = true;
            last_inbound = Instant::now();
            let ctrl_packet = parse_packet(&frame)?;
            match ctrl_packet.packet_type {
                PacketType::Ack => {
                    diag_acks_recv = diag_acks_recv.saturating_add(1);
                    // Cumulative: one ACK covers every outstanding
                    // sequence up to and including its sequence number.
                    let acked: Vec<u32> = ack_sizes
                        .range(..=ctrl_packet.sequence_no)
                        .map(|(&seq, _)| seq)
                        .collect();
                    for seq in acked {
                        if let Some(size) = ack_sizes.remove(&seq) {
                            bytes_acked = bytes_acked.saturating_add(size as u64);
                        }
                    }
                    if last_progress_emit.elapsed() >= PROGRESS_EMIT_INTERVAL
                        || bytes_acked >= file_size
                    {
                        last_progress_emit = Instant::now();
                        sink.emit(PlenumEvent::Transfer(TransferEvent::Progress {
                            direction: TransferDirection::Send,
                            transferred_bytes: bytes_acked.min(file_size),
                            total_bytes: file_size,
                        }));
                    }
                }
                PacketType::Close => {
                    let reason = String::from_utf8_lossy(&ctrl_packet.payload).into_owned();
                    sink.emit(PlenumEvent::Transfer(TransferEvent::Declined {
                        direction: TransferDirection::Send,
                        reason: reason.clone(),
                    }));
                    sink.emit(PlenumEvent::Log {
                        level: LogLevel::Info,
                        message: format!("DIAG send declined: reason={reason}"),
                    });
                    let error = AppError::Rejected(rejection_message(&reason));
                    return Err(error);
                }
                _ => {}
            }
        }

        // Recompute on the next iteration after draining ACKs. Avoid reading
        // another file chunk until there is room for that entire sequence,
        // preserving fixed chunk boundaries used by resume checkpoints.
        if window_full {
            if last_inbound.elapsed() >= SEND_STALL_TIMEOUT {
                let error = AppError::Stalled(format!(
                    "no packets from receiver for {}s ({} bytes unacknowledged; {} byte limit)",
                    SEND_STALL_TIMEOUT.as_secs(),
                    bytes_sent.saturating_sub(bytes_acked),
                    max_in_flight
                ));
                emit_sender_failure(
                    sink,
                    &error,
                    bytes_sent,
                    bytes_acked,
                    sequence_no,
                    last_inbound,
                );
                return Err(error);
            }
            if !made_progress {
                thread::sleep(IDLE_POLL_INTERVAL);
            }
            continue;
        }

        if !file_done {
            let n = file.read(&mut buffer[..next_chunk_len])?;
            if n == 0 {
                file_done = true;
            } else {
                let packet = Packet::new(PacketType::Data, sequence_no, buffer[..n].to_vec());
                transport.send(&encode_packet(&packet)?).map_err(|error| {
                    let error = AppError::from(error);
                    emit_sender_failure(
                        sink,
                        &error,
                        bytes_sent,
                        bytes_acked,
                        sequence_no,
                        last_inbound,
                    );
                    error
                })?;
                ack_sizes.insert(sequence_no, n);
                sequence_no = sequence_no.saturating_add(1);
                bytes_sent = bytes_sent.saturating_add(n as u64);
                diag_data_sent = diag_data_sent.saturating_add(1);
                file_done = bytes_sent >= file_size;
                made_progress = true;
            }
        }

        // The Finish goes out immediately after the last Data packet so the
        // receiver knows to emit its final cumulative ACK: the tail of the
        // file is usually smaller than STREAM_ACK_INTERVAL_BYTES and would
        // otherwise never be acknowledged.
        if file_done && !finish_sent {
            finish_sent = true;
            transport
                .send(&encode_packet(&Packet::new(
                    PacketType::Finish,
                    sequence_no,
                    Vec::new(),
                ))?)
                .map_err(|error| {
                    let error = AppError::from(error);
                    emit_sender_failure(
                        sink,
                        &error,
                        bytes_sent,
                        bytes_acked,
                        sequence_no,
                        last_inbound,
                    );
                    error
                })?;
            made_progress = true;
        }

        let now = now_ms();
        if now.saturating_sub(diag_last) >= 1000 {
            diag_last = now;
            sink.emit(PlenumEvent::Log {
                level: LogLevel::Info,
                message: format!(
                    "DIAG send: streaming data_sent={diag_data_sent} acks_recv={diag_acks_recv} bytes_sent={bytes_sent} bytes_acked={bytes_acked} in_flight={} max_in_flight={max_in_flight} tracked_chunks={} seq_next={sequence_no}",
                    bytes_sent.saturating_sub(bytes_acked),
                    ack_sizes.len()
                ),
            });
        }

        for diag in transport.poll_diagnostics() {
            sink.emit(PlenumEvent::Log {
                level: LogLevel::Info,
                message: diag,
            });
        }

        if file_done {
            if bytes_acked >= file_size {
                thread::sleep(Duration::from_millis(50));
                let _ = transport.recv();
                break;
            }
            if last_finish_sent.elapsed() >= FINISH_RETRY_INTERVAL {
                last_finish_sent = Instant::now();
                if let Ok(bytes) =
                    encode_packet(&Packet::new(PacketType::Finish, sequence_no, Vec::new()))
                    && transport.send(&bytes).is_ok()
                {
                    made_progress = true;
                }
            }
            if last_inbound.elapsed() >= SEND_STALL_TIMEOUT {
                let error = AppError::Stalled(format!(
                    "no cumulative ACK from receiver for {}s ({} of {} bytes acknowledged)",
                    SEND_STALL_TIMEOUT.as_secs(),
                    bytes_acked,
                    file_size
                ));
                emit_sender_failure(
                    sink,
                    &error,
                    bytes_sent,
                    bytes_acked,
                    sequence_no,
                    last_inbound,
                );
                return Err(error);
            }
        } else if bytes_acked < bytes_sent && last_inbound.elapsed() >= SEND_STALL_TIMEOUT {
            let error = AppError::Stalled(format!(
                "no packets from receiver for {}s ({} bytes unacknowledged)",
                SEND_STALL_TIMEOUT.as_secs(),
                bytes_sent - bytes_acked
            ));
            emit_sender_failure(
                sink,
                &error,
                bytes_sent,
                bytes_acked,
                sequence_no,
                last_inbound,
            );
            return Err(error);
        }

        if !made_progress {
            thread::sleep(IDLE_POLL_INTERVAL);
        }
    }

    sink.emit(PlenumEvent::Log {
        level: LogLevel::Info,
        message: format!(
            "DIAG send: streaming loop END data_sent={diag_data_sent} acks_recv={diag_acks_recv} bytes_acked={bytes_acked}"
        ),
    });

    sink.emit(PlenumEvent::Transfer(TransferEvent::Progress {
        direction: TransferDirection::Send,
        transferred_bytes: bytes_acked.min(file_size),
        total_bytes: file_size,
    }));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_receive_transfer<T: Transport, S: EventSink>(
    transport: &mut T,
    sink: &mut S,
    output_dir: &Path,
    options: &crate::app::types::TransferOptions,
    peer_label: String,
    control: &SessionControl,
    auto_accept: bool,
    device_name: Option<&str>,
) -> Result<TransferSummary, AppError> {
    let mut receiver = ReceiverWindow::new();
    let mut started_at = Instant::now();
    let mut file: Option<BufWriter<File>> = None;
    let mut file_name = String::from("received_file");
    let mut file_size = 0u64;
    let mut sender_name: Option<String> = None;
    let mut bytes_received = 0u64;
    let mut resumed_bytes_at_start = 0u64;
    let mut checkpoint: Option<ResumeCheckpoint> = None;
    let mut checkpoint_path: Option<PathBuf> = None;
    let mut peak_receiver_buffered = 0usize;
    let mut last_progress_emit = Instant::now() - PROGRESS_EMIT_INTERVAL;
    let mut last_checkpoint_save = Instant::now() - CHECKPOINT_SAVE_INTERVAL;
    let mut bytes_since_checkpoint = 0u64;
    let mut progress_dirty = false;

    // Streaming mode handshake state: `stream_offered` is set once we advertise
    // the capability (LAN/TCP only, during Start handling); `streaming` flips
    // when the sender's confirmation Resume arrives, which TCP ordering
    // guarantees happens before the first Data packet of the transfer.
    let mut stream_offered = false;
    let mut streaming = false;
    let stream_ack_interval = STREAM_ACK_INTERVAL_BYTES.min(
        ((options.chunk_size as u64).saturating_mul(options.window_size as u64) / 2)
            .max(options.chunk_size as u64),
    );
    let mut bytes_since_stream_ack = 0u64;
    let mut finish_received = false;

    let mut diag_data_recv: u64 = 0;
    let mut diag_acks_sent: u64 = 0;
    let mut diag_frames: u64 = 0;
    let mut diag_last = now_ms();
    let mut last_frame_at = Instant::now();
    macro_rules! receive_try {
        ($operation:expr) => {
            match $operation {
                Ok(value) => value,
                Err(error) => {
                    let error: AppError = error.into();
                    let checkpoint_saved = save_receive_failure_checkpoint(
                        &mut file,
                        &mut checkpoint,
                        checkpoint_path.as_deref(),
                        receiver.next_expected(),
                        bytes_received,
                    );
                    sink.emit(PlenumEvent::Log {
                        level: LogLevel::Error,
                        message: format!(
                            "DIAG recv failure: bytes_received={bytes_received} total_bytes={file_size} last_sequence={} elapsed_since_frame_ms={} checkpoint_saved={checkpoint_saved} category={} error={error}",
                            receiver.next_expected().saturating_sub(1),
                            last_frame_at.elapsed().as_millis(),
                            error_category(&error),
                        ),
                    });
                    emit_failed(sink, TransferDirection::Receive, &error, checkpoint_saved);
                    return Err(error);
                }
            }
        };
    }
    macro_rules! receive_send {
        ($packet:expr) => {{
            let bytes = receive_try!(encode_packet(&$packet));
            receive_try!(transport.send(&bytes));
        }};
    }
    sink.emit(PlenumEvent::Transfer(
        TransferEvent::ConnectionEstablished {
            direction: TransferDirection::Receive,
            mode: transfer_mode(transport),
        },
    ));
    sink.emit(PlenumEvent::Log {
        level: LogLevel::Info,
        message: "DIAG recv: transfer loop start, waiting for packets".to_string(),
    });

    loop {
        if control.is_cancelled() {
            let _ = save_receive_failure_checkpoint(
                &mut file,
                &mut checkpoint,
                checkpoint_path.as_deref(),
                receiver.next_expected(),
                bytes_received,
            );
            if let Ok(bytes) = encode_packet(&Packet::new(
                PacketType::Close,
                receiver.next_expected(),
                CLOSE_REASON_CANCELLED.as_bytes().to_vec(),
            )) {
                let _ = transport.send(&bytes);
            }
            let _ = transport.close();
            sink.emit(PlenumEvent::Transfer(TransferEvent::Cancelled {
                direction: TransferDirection::Receive,
            }));
            return Err(AppError::Cancelled);
        }

        let diag_now = now_ms();
        if diag_now.saturating_sub(diag_last) >= 1000 {
            diag_last = diag_now;
            sink.emit(PlenumEvent::Log {
                level: LogLevel::Info,
                message: format!(
                    "DIAG recv: frames={diag_frames} data_recv={diag_data_recv} acks_sent={diag_acks_sent} bytes_recv={bytes_received} next_expected={}",
                    receiver.next_expected()
                ),
            });
        }

        for diag in transport.poll_diagnostics() {
            sink.emit(PlenumEvent::Log {
                level: LogLevel::Info,
                message: diag,
            });
        }

        let frame = match transport.recv() {
            Ok(Some(frame)) => {
                last_frame_at = Instant::now();
                frame
            }
            Ok(None) => {
                if last_frame_at.elapsed() >= RECEIVE_STALL_TIMEOUT {
                    let checkpoint_saved = save_receive_failure_checkpoint(
                        &mut file,
                        &mut checkpoint,
                        checkpoint_path.as_deref(),
                        receiver.next_expected(),
                        bytes_received,
                    );
                    let error = AppError::Stalled(format!(
                        "no packets from sender for {}s",
                        RECEIVE_STALL_TIMEOUT.as_secs()
                    ));
                    emit_failed(sink, TransferDirection::Receive, &error, checkpoint_saved);
                    return Err(error);
                }
                thread::sleep(IDLE_POLL_INTERVAL);
                continue;
            }
            Err(error) => {
                let error = AppError::from(error);
                let checkpoint_saved = save_receive_failure_checkpoint(
                    &mut file,
                    &mut checkpoint,
                    checkpoint_path.as_deref(),
                    receiver.next_expected(),
                    bytes_received,
                );
                sink.emit(PlenumEvent::Log {
                    level: LogLevel::Error,
                    message: format!(
                        "DIAG recv failure: bytes_received={bytes_received} total_bytes={file_size} last_sequence={} elapsed_since_frame_ms={} checkpoint_saved={checkpoint_saved} category={} error={error}",
                        receiver.next_expected().saturating_sub(1),
                        last_frame_at.elapsed().as_millis(),
                        error_category(&error),
                    ),
                });
                emit_failed(sink, TransferDirection::Receive, &error, checkpoint_saved);
                return Err(error);
            }
        };
        diag_frames = diag_frames.saturating_add(1);

        let packet = receive_try!(parse_packet(&frame));
        match packet.packet_type {
            PacketType::Start => {
                let (parsed_size, parsed_name, parsed_sender) =
                    receive_try!(parse_start_payload(&packet.payload));
                file_size = parsed_size;
                file_name = parsed_name;
                sender_name = parsed_sender;
                let clean_name = Path::new(&file_name)
                    .file_name()
                    .unwrap_or_else(|| std::ffi::OsStr::new("received_file"))
                    .to_string_lossy()
                    .to_string();
                let out_path = output_dir.join(&clean_name);
                let cp_path = resume_checkpoint_path(&out_path);
                let (resume_sequence, resume_bytes, open_file, cp) =
                    receive_try!(prepare_resume_state(
                        &out_path,
                        &cp_path,
                        &clean_name,
                        file_size,
                        options.chunk_size,
                    ));
                resumed_bytes_at_start = resume_bytes;

                file = Some(BufWriter::with_capacity(1024 * 1024, open_file));
                checkpoint = Some(cp);
                checkpoint_path = Some(cp_path.clone());
                receiver = ReceiverWindow::with_next_expected(resume_sequence);
                bytes_received = resume_bytes;
                bytes_since_checkpoint = 0;
                last_checkpoint_save = Instant::now();
                file_name = clean_name;

                sink.emit(PlenumEvent::Log {
                    level: LogLevel::Info,
                    message: format!(
                        "DIAG recv: START received file={file_name} size={file_size} resume={resume_bytes}"
                    ),
                });

                sink.emit(PlenumEvent::Transfer(TransferEvent::IncomingRequest {
                    direction: TransferDirection::Receive,
                    file_name: file_name.clone(),
                    total_bytes: file_size,
                    peer: Some(peer_label.clone()),
                    sender_name: sender_name.clone(),
                }));
                let requires_manual_verify = options.require_verification
                    && transport.sas_code().is_some()
                    && !transport.is_pairing_authenticated();
                let should_prompt = !auto_accept
                    || requires_manual_verify
                    || control.decision() == AcceptDecision::Declined;
                if should_prompt {
                    let deadline = Instant::now() + APPROVAL_TIMEOUT;
                    loop {
                        if control.is_cancelled() {
                            let _ = save_receive_failure_checkpoint(
                                &mut file,
                                &mut checkpoint,
                                checkpoint_path.as_deref(),
                                receiver.next_expected(),
                                bytes_received,
                            );
                            let _ = transport.send(&encode_packet(&Packet::new(
                                PacketType::Close,
                                resume_sequence,
                                CLOSE_REASON_CANCELLED.as_bytes().to_vec(),
                            ))?);
                            let _ = transport.close();
                            sink.emit(PlenumEvent::Transfer(TransferEvent::Cancelled {
                                direction: TransferDirection::Receive,
                            }));
                            return Err(AppError::Cancelled);
                        }
                        match control.decision() {
                            AcceptDecision::Accepted => break,
                            AcceptDecision::Declined => {
                                let _ = save_receive_failure_checkpoint(
                                    &mut file,
                                    &mut checkpoint,
                                    checkpoint_path.as_deref(),
                                    receiver.next_expected(),
                                    bytes_received,
                                );
                                let _ = transport.send(&encode_packet(&Packet::new(
                                    PacketType::Close,
                                    resume_sequence,
                                    CLOSE_REASON_DECLINED.as_bytes().to_vec(),
                                ))?);
                                let _ = transport.close();
                                sink.emit(PlenumEvent::Transfer(TransferEvent::Declined {
                                    direction: TransferDirection::Receive,
                                    reason: CLOSE_REASON_DECLINED.to_string(),
                                }));
                                return Err(AppError::Rejected("transfer declined".to_string()));
                            }
                            AcceptDecision::Pending => {
                                if Instant::now() >= deadline {
                                    let _ = save_receive_failure_checkpoint(
                                        &mut file,
                                        &mut checkpoint,
                                        checkpoint_path.as_deref(),
                                        receiver.next_expected(),
                                        bytes_received,
                                    );
                                    let _ = transport.send(&encode_packet(&Packet::new(
                                        PacketType::Close,
                                        resume_sequence,
                                        CLOSE_REASON_DECLINED.as_bytes().to_vec(),
                                    ))?);
                                    let _ = transport.close();
                                    sink.emit(PlenumEvent::Transfer(TransferEvent::Declined {
                                        direction: TransferDirection::Receive,
                                        reason: CLOSE_REASON_DECLINED.to_string(),
                                    }));
                                    return Err(AppError::Rejected(format!(
                                        "no decision within {}s; transfer declined",
                                        APPROVAL_TIMEOUT.as_secs()
                                    )));
                                }
                                thread::sleep(Duration::from_millis(50));
                            }
                        }
                    }
                    control.reset_decision();
                }

                // Offer streaming mode on the TCP/LAN path. Must be sent
                // before any real Resume packet: an old sender zeroes its
                // resume offset on any non-8-byte Resume payload, so the real
                // 8-byte Resume below has to arrive after this one to win.
                if transport.is_relayed().is_none() {
                    stream_offered = true;
                    receive_send!(Packet::new(
                        PacketType::Resume,
                        0,
                        STREAM_MODE_MAGIC.to_vec(),
                    ));
                }

                if resume_bytes > 0 {
                    sink.emit(PlenumEvent::Transfer(TransferEvent::Resumed {
                        direction: TransferDirection::Receive,
                        next_sequence: resume_sequence,
                        resumed_bytes: resume_bytes,
                    }));
                    receive_send!(Packet::new(
                        PacketType::Resume,
                        resume_sequence,
                        resume_bytes.to_be_bytes().to_vec(),
                    ));
                }

                receive_send!(Packet::new(
                    PacketType::Accept,
                    resume_sequence,
                    device_name
                        .map(|name| name.as_bytes().to_vec())
                        .unwrap_or_default(),
                ));

                started_at = Instant::now();

                sink.emit(PlenumEvent::Transfer(TransferEvent::Started {
                    direction: TransferDirection::Receive,
                    file_name: file_name.clone(),
                    total_bytes: file_size,
                    resumed_bytes: resume_bytes,
                }));

                last_frame_at = Instant::now();
            }
            PacketType::Data => {
                diag_data_recv = diag_data_recv.saturating_add(1);
                let controls = receive_try!(receiver.receive_data_packet(packet));
                if !streaming {
                    for control in controls {
                        if control.packet_type == PacketType::Ack {
                            diag_acks_sent = diag_acks_sent.saturating_add(1);
                        }
                        receive_send!(control);
                    }
                }

                peak_receiver_buffered =
                    peak_receiver_buffered.max(receiver.buffered_payload_bytes());
                let drained = receiver.drain_ordered_packets();
                if !drained.is_empty() {
                    let mut batch_bytes = 0u64;
                    for (_, payload) in drained {
                        batch_bytes = batch_bytes.saturating_add(payload.len() as u64);
                        if let Some(file) = file.as_mut() {
                            receive_try!(file.write_all(&payload));
                        }
                    }
                    bytes_received = bytes_received.saturating_add(batch_bytes);
                    bytes_since_checkpoint = bytes_since_checkpoint.saturating_add(batch_bytes);
                    progress_dirty = true;

                    // Streaming mode: one cumulative ACK per interval. Its
                    // sequence number acknowledges everything delivered so
                    // far (next_expected - 1 is the last contiguous packet).
                    if streaming {
                        bytes_since_stream_ack = bytes_since_stream_ack.saturating_add(batch_bytes);
                        if bytes_since_stream_ack >= stream_ack_interval {
                            bytes_since_stream_ack = 0;
                            diag_acks_sent = diag_acks_sent.saturating_add(1);
                            let ack_packet = Packet::new(
                                PacketType::Ack,
                                receiver.next_expected().saturating_sub(1),
                                Vec::new(),
                            );
                            if let Ok(bytes) = encode_packet(&ack_packet)
                                && let Err(e) = transport.send(&bytes)
                                    && bytes_received < file_size {
                                        receive_try!(Err(e));
                                    }
                        }
                    }

                    if let Some(cp) = checkpoint.as_mut() {
                        cp.update(receiver.next_expected(), bytes_received);
                        let due = bytes_since_checkpoint >= CHECKPOINT_SAVE_BYTES
                            || last_checkpoint_save.elapsed() >= CHECKPOINT_SAVE_INTERVAL;
                        if due {
                            if let Some(file) = file.as_mut() {
                                receive_try!(file.flush());
                            }
                            if let Some(path) = checkpoint_path.as_ref() {
                                match cp.save(path) {
                                    Ok(()) => sink.emit(PlenumEvent::Transfer(
                                        TransferEvent::CheckpointUpdated {
                                            checkpoint_path: path.clone(),
                                            next_sequence: cp.next_sequence,
                                            bytes_written: cp.bytes_written,
                                        },
                                    )),
                                    Err(error) => sink.emit(PlenumEvent::Log {
                                        level: LogLevel::Warn,
                                        message: format!(
                                            "DIAG recv checkpoint warning: bytes_received={bytes_received} next_sequence={} error={error}; transfer continues without updating resume metadata",
                                            receiver.next_expected()
                                        ),
                                    }),
                                }
                            }
                            bytes_since_checkpoint = 0;
                            last_checkpoint_save = Instant::now();
                        }
                    }

                    if last_progress_emit.elapsed() >= PROGRESS_EMIT_INTERVAL
                        || bytes_received >= file_size
                    {
                        progress_dirty = false;
                        last_progress_emit = Instant::now();
                        sink.emit(PlenumEvent::Transfer(TransferEvent::Progress {
                            direction: TransferDirection::Receive,
                            transferred_bytes: bytes_received.min(file_size),
                            total_bytes: file_size,
                        }));
                    }
                }
            }
            PacketType::Finish => {
                if let Some(file) = file.as_mut() {
                    receive_try!(file.flush());
                }
                // Streaming mode: the sender holds its connection open until
                // every byte is acknowledged, and the file tail is usually
                // shorter than the ACK interval — always emit the final
                // cumulative ACK here.
                if streaming && receiver.next_expected() > 0 {
                    diag_acks_sent = diag_acks_sent.saturating_add(1);
                    if let Ok(bytes) = encode_packet(&Packet::new(
                        PacketType::Ack,
                        receiver.next_expected() - 1,
                        Vec::new(),
                    )) {
                        let _ = transport.send(&bytes);
                    }
                }
                if progress_dirty {
                    sink.emit(PlenumEvent::Transfer(TransferEvent::Progress {
                        direction: TransferDirection::Receive,
                        transferred_bytes: bytes_received.min(file_size),
                        total_bytes: file_size,
                    }));
                }
                if let Some(path) = checkpoint_path.as_ref() {
                    receive_try!(ResumeCheckpoint::clear(path));
                }
                finish_received = true;
                break;
            }
            PacketType::Close => {
                let reason = String::from_utf8_lossy(&packet.payload).into_owned();
                if reason.is_empty() {
                    break;
                }
                let _ = save_receive_failure_checkpoint(
                    &mut file,
                    &mut checkpoint,
                    checkpoint_path.as_deref(),
                    receiver.next_expected(),
                    bytes_received,
                );
                if reason == CLOSE_REASON_CANCELLED {
                    sink.emit(PlenumEvent::Transfer(TransferEvent::Cancelled {
                        direction: TransferDirection::Receive,
                    }));
                    sink.emit(PlenumEvent::Log {
                        level: LogLevel::Info,
                        message: format!(
                            "DIAG recv cancelled by sender: bytes_received={bytes_received}"
                        ),
                    });
                    return Err(AppError::Cancelled);
                } else {
                    sink.emit(PlenumEvent::Transfer(TransferEvent::Declined {
                        direction: TransferDirection::Receive,
                        reason: reason.clone(),
                    }));
                    sink.emit(PlenumEvent::Log {
                        level: LogLevel::Info,
                        message: format!("DIAG recv declined by sender: reason={reason}"),
                    });
                    return Err(AppError::Rejected(rejection_message(&reason)));
                }
            }
            PacketType::Resume
                // Sender's confirmation of the streaming-mode offer. Anything
                // else in a mid-transfer Resume is ignored, as it always was.
                if stream_offered && !streaming && packet.payload == STREAM_MODE_MAGIC => {
                    streaming = true;
                    sink.emit(PlenumEvent::Log {
                        level: LogLevel::Info,
                        message: "DIAG recv: streaming mode enabled (cumulative ACKs over TCP)"
                            .to_string(),
                    });
                }
            _ => {}
        }
    }

    sink.emit(PlenumEvent::Log {
        level: LogLevel::Info,
        message: format!(
            "DIAG recv: transfer loop END frames={diag_frames} data_recv={diag_data_recv} acks_sent={diag_acks_sent} bytes_recv={bytes_received}"
        ),
    });

    if !finish_received && bytes_received < file_size {
        let _ = transport.close();
        let checkpoint_saved = save_receive_failure_checkpoint(
            &mut file,
            &mut checkpoint,
            checkpoint_path.as_deref(),
            receiver.next_expected(),
            bytes_received,
        );
        let error = AppError::Stalled(format!(
            "connection closed before transfer completed ({} of {} bytes received)",
            bytes_received, file_size
        ));
        sink.emit(PlenumEvent::Log {
            level: LogLevel::Error,
            message: format!(
                "DIAG recv EOF: bytes_received={bytes_received} total_bytes={file_size} last_sequence={} elapsed_since_frame_ms={} checkpoint_saved={checkpoint_saved} category={}",
                receiver.next_expected().saturating_sub(1),
                last_frame_at.elapsed().as_millis(),
                error_category(&error),
            ),
        });
        emit_failed(sink, TransferDirection::Receive, &error, checkpoint_saved);
        return Err(error);
    }

    let mode = transfer_mode(transport);
    let _ = transport.close();
    let summary = TransferSummary {
        direction: TransferDirection::Receive,
        file_name,
        peer: Some(peer_label.clone()),
        peer_name: sender_name,
        mode,
        total_bytes: file_size,
        transferred_bytes: bytes_received,
        resumed_bytes: resumed_bytes_at_start.min(bytes_received),
        elapsed_ms: started_at.elapsed().as_millis(),
    };
    let _ = peak_receiver_buffered;
    sink.emit(PlenumEvent::Transfer(TransferEvent::Completed(
        summary.clone(),
    )));
    sink.emit(PlenumEvent::Transfer(TransferEvent::StateChanged {
        direction: TransferDirection::Receive,
        state: ConnectionState::Closed,
        peer: Some(peer_label),
    }));
    Ok(summary)
}

/// Why the PIN gate turned a connection away (or failed outright).
fn wait_for_accept<T: Transport, S: EventSink>(
    transport: &mut T,
    control: &SessionControl,
    sink: &mut S,
    direction: TransferDirection,
) -> Result<(u32, u64, Option<String>, bool), AppError> {
    wait_for_accept_until(
        transport,
        control,
        sink,
        direction,
        Instant::now() + ACCEPT_WAIT_TIMEOUT,
    )
}

fn wait_for_accept_until<T: Transport, S: EventSink>(
    transport: &mut T,
    control: &SessionControl,
    sink: &mut S,
    direction: TransferDirection,
    deadline: Instant,
) -> Result<(u32, u64, Option<String>, bool), AppError> {
    let mut resume_bytes = 0u64;
    let mut receiver_streams = false;
    loop {
        if control.is_cancelled() {
            let _ = transport.send(&encode_packet(&Packet::new(
                PacketType::Close,
                0,
                CLOSE_REASON_CANCELLED.as_bytes().to_vec(),
            ))?);
            let _ = transport.close();
            sink.emit(PlenumEvent::Transfer(TransferEvent::Cancelled {
                direction,
            }));
            return Err(AppError::Cancelled);
        }
        if Instant::now() >= deadline {
            let _ = transport.send(&encode_packet(&Packet::new(
                PacketType::Close,
                0,
                CLOSE_REASON_DECLINED.as_bytes().to_vec(),
            ))?);
            let _ = transport.close();
            sink.emit(PlenumEvent::Transfer(TransferEvent::Declined {
                direction,
                reason: "approval_timeout".to_string(),
            }));
            return Err(AppError::Rejected(format!(
                "receiver did not answer the transfer offer within {}s",
                ACCEPT_WAIT_TIMEOUT.as_secs()
            )));
        }
        match transport.recv()? {
            Some(frame) => {
                let packet = parse_packet(&frame)?;
                match packet.packet_type {
                    PacketType::Accept => {
                        return Ok((
                            packet.sequence_no,
                            resume_bytes,
                            parse_accept_payload(&packet.payload),
                            receiver_streams,
                        ));
                    }
                    PacketType::Resume => {
                        if packet.payload == STREAM_MODE_MAGIC {
                            receiver_streams = true;
                        } else {
                            resume_bytes = if packet.payload.len() == 8 {
                                let mut bytes = [0u8; 8];
                                bytes.copy_from_slice(&packet.payload);
                                u64::from_be_bytes(bytes)
                            } else {
                                0
                            };
                        }
                    }
                    // The receiver declined, rejected the PIN, or cancelled.
                    PacketType::Close => {
                        let reason = String::from_utf8_lossy(&packet.payload).into_owned();
                        sink.emit(PlenumEvent::Transfer(TransferEvent::Declined {
                            direction,
                            reason: reason.clone(),
                        }));
                        return Err(AppError::Rejected(rejection_message(&reason)));
                    }
                    _ => {}
                }
            }
            None => thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// Turns a machine-readable `Close` reason into a human-readable message.
fn rejection_message(reason: &str) -> String {
    match reason {
        CLOSE_REASON_DECLINED => "the receiver declined the transfer".to_string(),
        CLOSE_REASON_PIN_REJECTED => "the receiver rejected the pairing code".to_string(),
        CLOSE_REASON_CANCELLED => "the peer cancelled the transfer".to_string(),
        other => format!("the peer closed the connection ({other})"),
    }
}

/// Ensures the ICE server list carries a TURN entry before a remote transfer.
fn has_turn_server(ice_servers: &[IceServer]) -> bool {
    ice_servers.iter().any(|server| {
        server
            .urls
            .iter()
            .any(|u| u.starts_with("turn:") || u.starts_with("turns:"))
    })
}

/// Changing transport cannot repair a refusal, authentication/protocol failure,
/// or local file error. Only a lost/stalled network path may be retried.
fn should_fallback_from_lan(error: &AppError) -> bool {
    let transport_error = match error {
        AppError::Transport(error) | AppError::Flow(crate::flow::FlowError::Transport(error)) => {
            error
        }
        AppError::Stalled(_) => return true,
        _ => return false,
    };
    match transport_error {
        TransportError::Closed
        | TransportError::CleanEof { .. }
        | TransportError::ConnectionReset { .. }
        | TransportError::BrokenPipe { .. }
        | TransportError::WriteTimedOut { .. }
        | TransportError::DeadPath => true,
        TransportError::Io { kind, .. } => matches!(
            kind,
            std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::ConnectionRefused
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::NotConnected
                | std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::UnexpectedEof
                | std::io::ErrorKind::TimedOut
                | std::io::ErrorKind::NetworkDown
                | std::io::ErrorKind::NetworkUnreachable
                | std::io::ErrorKind::HostUnreachable
        ),
        TransportError::BufferFull { .. } | TransportError::FrameTooLarge { .. } => false,
    }
}

fn should_retry_via_relay(error: &AppError, ice_servers: &[IceServer]) -> bool {
    let retryable = matches!(
        error,
        // ICE/DTLS timed out after offer/answer — a forced-relay retry may
        // unblock an asymmetrically-blocked path.
        AppError::Rtc(crate::rtc::RtcError::Timeout)
            // Stats poller detected the active pair went dead mid-transfer.
            | AppError::Transport(TransportError::DeadPath) // RtcError::PeerNeverArrived is intentionally excluded: the remote
                                                            // peer never joined the signaling session so the ICE handshake never
                                                            // started; forcing relay-only candidates cannot help.
    );
    retryable && has_turn_server(ice_servers)
}

fn ensure_turn_server<S: EventSink>(
    ice_servers: &mut Vec<IceServer>,
    relay_server_url: &str,
    my_peer_id: &str,
    sink: &mut S,
) {
    ensure_turn_server_cancellable(ice_servers, relay_server_url, my_peer_id, None, sink);
}

fn ensure_turn_server_cancellable<S: EventSink>(
    ice_servers: &mut Vec<IceServer>,
    relay_server_url: &str,
    my_peer_id: &str,
    cancel: Option<Arc<AtomicBool>>,
    sink: &mut S,
) {
    if has_turn_server(ice_servers) {
        return;
    }
    let server = match &cancel {
        Some(cancel) => crate::rtc::turn::fetch_turn_credentials_blocking_cancellable(
            relay_server_url,
            my_peer_id,
            cancel.clone(),
        ),
        None => crate::rtc::turn::fetch_turn_credentials_blocking(relay_server_url, my_peer_id),
    };
    if cancel
        .as_ref()
        .is_some_and(|flag| flag.load(Ordering::Relaxed))
    {
        return;
    }
    match server {
        Some(server) => {
            sink.emit(PlenumEvent::Log {
                level: LogLevel::Info,
                message: "DIAG rtc: no TURN server in request; fetched credentials via core fallback path"
                    .to_string(),
            });
            ice_servers.push(server);
        }
        None => {
            sink.emit(PlenumEvent::Log {
                level: LogLevel::Warn,
                message: "DIAG rtc: no TURN server available (fetch failed); proceeding STUN-only"
                    .to_string(),
            });
        }
    }
}

/// Maps an RTC connect failure to an app error, emitting the cancelled state
fn rtc_connect_error<S: EventSink>(
    error: crate::rtc::RtcError,
    direction: TransferDirection,
    sink: &mut S,
) -> AppError {
    if matches!(error, crate::rtc::RtcError::Cancelled) {
        sink.emit(PlenumEvent::Transfer(TransferEvent::Cancelled {
            direction,
        }));
        AppError::Cancelled
    } else {
        AppError::Rtc(error)
    }
}

fn resume_checkpoint_path(out_path: &Path) -> PathBuf {
    let file_name = out_path
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("received_file"))
        .to_string_lossy();
    out_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!("{}.plenum.resume.json", file_name))
}

fn prepare_resume_state(
    out_path: &Path,
    checkpoint_path: &Path,
    file_name: &str,
    file_size: u64,
    chunk_size: usize,
) -> Result<(u32, u64, File, ResumeCheckpoint), AppError> {
    if checkpoint_path.exists() {
        let checkpoint = ResumeCheckpoint::load(checkpoint_path)?;
        if checkpoint.matches(file_name, file_size, chunk_size)
            && checkpoint.bytes_written <= file_size
            && checkpoint.next_sequence
                <= file_size
                    .saturating_add(chunk_size.saturating_sub(1) as u64)
                    .checked_div(chunk_size as u64)
                    .unwrap_or(u64::MAX) as u32
        {
            let mut file = OpenOptions::new()
                .create(true)
                .read(true)
                .write(true)
                .truncate(false)
                .open(out_path)?;
            let existing_len = file.metadata()?.len();
            if existing_len >= checkpoint.bytes_written {
                // Data written after the last durable checkpoint is not covered
                // by the sender's resume offset; remove it before appending.
                file.set_len(checkpoint.bytes_written)?;
                file.seek(SeekFrom::Start(checkpoint.bytes_written))?;
                return Ok((
                    checkpoint.next_sequence,
                    checkpoint.bytes_written,
                    file,
                    checkpoint,
                ));
            }
        }

        ResumeCheckpoint::clear(checkpoint_path)?;
    }

    let file = File::create(out_path)?;
    let checkpoint = ResumeCheckpoint::new(file_name.to_string(), file_size, chunk_size);
    checkpoint.save(checkpoint_path)?;
    Ok((0, 0, file, checkpoint))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::TransportResult;
    use std::collections::VecDeque;

    struct AckingBackpressureTransport {
        acknowledgements: VecDeque<Vec<u8>>,
        ack_threshold: u64,
        pending_bytes: u64,
        pending_frames: usize,
        max_pending_bytes: u64,
        max_pending_frames: usize,
        last_data_sequence: u32,
        data_frames: usize,
    }

    impl AckingBackpressureTransport {
        fn new(ack_threshold: u64) -> Self {
            Self {
                acknowledgements: VecDeque::new(),
                ack_threshold,
                pending_bytes: 0,
                pending_frames: 0,
                max_pending_bytes: 0,
                max_pending_frames: 0,
                last_data_sequence: 0,
                data_frames: 0,
            }
        }

        fn queue_ack(&mut self) -> TransportResult<()> {
            self.acknowledgements.push_back(
                encode_packet(&Packet::new(
                    PacketType::Ack,
                    self.last_data_sequence,
                    Vec::new(),
                ))
                .map_err(|error| TransportError::Io {
                    operation: "encode test ACK",
                    kind: std::io::ErrorKind::InvalidData,
                    message: error.to_string(),
                })?,
            );
            Ok(())
        }
    }

    impl Transport for AckingBackpressureTransport {
        fn send(&mut self, bytes: &[u8]) -> TransportResult<()> {
            let packet = parse_packet(bytes).map_err(|error| TransportError::Io {
                operation: "parse test packet",
                kind: std::io::ErrorKind::InvalidData,
                message: error.to_string(),
            })?;
            match packet.packet_type {
                PacketType::Data => {
                    self.last_data_sequence = packet.sequence_no;
                    self.data_frames += 1;
                    self.pending_bytes = self
                        .pending_bytes
                        .saturating_add(packet.payload.len() as u64);
                    self.pending_frames += 1;
                    self.max_pending_bytes = self.max_pending_bytes.max(self.pending_bytes);
                    self.max_pending_frames = self.max_pending_frames.max(self.pending_frames);
                    if self.pending_bytes >= self.ack_threshold && self.acknowledgements.is_empty()
                    {
                        self.queue_ack()?;
                    }
                }
                PacketType::Finish if self.pending_bytes > 0 => self.queue_ack()?,
                _ => {}
            }
            Ok(())
        }

        fn recv(&mut self) -> TransportResult<Option<Vec<u8>>> {
            let acknowledgement = self.acknowledgements.pop_front();
            if acknowledgement.is_some() {
                self.pending_bytes = 0;
                self.pending_frames = 0;
            }
            Ok(acknowledgement)
        }

        fn close(&mut self) -> TransportResult<()> {
            Ok(())
        }

        fn is_closed(&self) -> bool {
            false
        }
    }

    #[test]
    fn streaming_sender_bounds_unacknowledged_bytes_and_tracking() {
        let chunk_size = 256 * 1024;
        let window_size = 4;
        let max_in_flight = (chunk_size * window_size) as u64;
        let file_size = 5 * 1024 * 1024;
        let path = std::env::temp_dir().join(format!(
            "plenum-backpressure-{}-{}.bin",
            std::process::id(),
            now_ms()
        ));
        let source = File::create(&path).unwrap();
        source.set_len(file_size).unwrap();
        drop(source);
        let mut file = File::open(&path).unwrap();

        let mut transport = AckingBackpressureTransport::new(max_in_flight);
        let mut events = Vec::new();
        let mut sink = |event| events.push(event);
        let options = crate::app::types::TransferOptions {
            chunk_size,
            window_size,
            timeout_ticks: 15_000,
            require_verification: true,
        };

        run_streaming_send_loop(
            &mut transport,
            &mut sink,
            &mut file,
            file_size,
            &options,
            0,
            0,
            &SessionControl::default(),
        )
        .unwrap();

        assert_eq!(transport.data_frames, file_size as usize / chunk_size);
        assert!(transport.max_pending_bytes <= max_in_flight);
        assert!(transport.max_pending_frames <= window_size);
        assert!(events.iter().any(|event| matches!(
            event,
            PlenumEvent::Transfer(TransferEvent::Progress {
                transferred_bytes,
                total_bytes,
                ..
            }) if *transferred_bytes == file_size && *total_bytes == file_size
        )));

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn resume_truncates_data_after_last_checkpoint() {
        let unique = format!("{}-{}", std::process::id(), now_ms());
        let output = std::env::temp_dir().join(format!("plenum-resume-{unique}.bin"));
        let checkpoint_path = std::env::temp_dir().join(format!("plenum-resume-{unique}.json"));
        std::fs::write(&output, vec![0_u8; 12]).unwrap();
        let mut checkpoint = ResumeCheckpoint::new("file.bin", 32, 4);
        checkpoint.update(2, 8);
        checkpoint.save(&checkpoint_path).unwrap();

        let (sequence, bytes, file, _) =
            prepare_resume_state(&output, &checkpoint_path, "file.bin", 32, 4).unwrap();
        assert_eq!((sequence, bytes), (2, 8));
        assert_eq!(file.metadata().unwrap().len(), 8);

        let _ = std::fs::remove_file(output);
        let _ = std::fs::remove_file(checkpoint_path);
    }

    #[test]
    fn start_payload_legacy_format_parses() {
        // Old sender: [8B size][fname], no sentinel.
        let mut payload = Vec::new();
        payload.extend_from_slice(&1234u64.to_be_bytes());
        payload.extend_from_slice(b"photo.jpg");

        let (size, name, sender) = parse_start_payload(&payload).unwrap();
        assert_eq!(size, 1234);
        assert_eq!(name, "photo.jpg");
        assert_eq!(sender, None);
    }

    #[test]
    fn start_payload_versioned_roundtrip() {
        let payload = encode_start_payload(987_654_321, "video.mp4", Some("Atharva's Pixel"));
        assert_eq!(payload[0], START_PAYLOAD_V2_SENTINEL);

        let (size, name, sender) = parse_start_payload(&payload).unwrap();
        assert_eq!(size, 987_654_321);
        assert_eq!(name, "video.mp4");
        assert_eq!(sender.as_deref(), Some("Atharva's Pixel"));
    }

    #[test]
    fn start_payload_without_device_name_uses_legacy_format() {
        // No device name -> legacy layout, so old receivers keep working.
        let payload = encode_start_payload(42, "doc.pdf", None);
        assert_ne!(payload[0], START_PAYLOAD_V2_SENTINEL);

        let (size, name, sender) = parse_start_payload(&payload).unwrap();
        assert_eq!(size, 42);
        assert_eq!(name, "doc.pdf");
        assert_eq!(sender, None);
    }

    #[test]
    fn start_payload_versioned_empty_device_name_is_none() {
        let payload = encode_start_payload(42, "doc.pdf", Some(""));
        let (_, _, sender) = parse_start_payload(&payload).unwrap();
        assert_eq!(sender, None);
    }

    #[test]
    fn start_payload_truncated_versioned_is_rejected() {
        let mut payload = encode_start_payload(42, "doc.pdf", Some("Laptop"));
        payload.truncate(10);
        assert!(parse_start_payload(&payload).is_err());

        // Name length claims more bytes than present.
        let mut bad = vec![START_PAYLOAD_V2_SENTINEL];
        bad.extend_from_slice(&42u64.to_be_bytes());
        bad.extend_from_slice(&100u16.to_be_bytes());
        bad.extend_from_slice(b"short");
        assert!(parse_start_payload(&bad).is_err());
    }

    #[test]
    fn stream_magic_never_parses_as_resume_offset() {
        // Old senders treat any 8-byte Resume payload as a resume offset and
        // zero it otherwise; the capability marker must never be 8 bytes or a
        // legacy peer would seek mid-file.
        assert_ne!(STREAM_MODE_MAGIC.len(), 8);
        // And it must differ from every real resume payload by construction:
        // real payloads are exactly 8 bytes (u64::to_be_bytes).
        assert!(STREAM_MODE_MAGIC.len() > 8);
    }

    #[test]
    fn accept_payload_roundtrip() {
        assert_eq!(parse_accept_payload(b""), None);
        assert_eq!(
            parse_accept_payload("MacBook Pro".as_bytes()),
            Some("MacBook Pro".to_string())
        );
    }

    #[test]
    fn approval_timeout_is_terminal_not_a_network_stall() {
        let mut transport = MemoryTransport::new(MemoryTransportConfig::default());
        let mut events = Vec::new();
        let result = wait_for_accept_until(
            &mut transport,
            &SessionControl::new(),
            &mut |event| events.push(event),
            TransferDirection::Send,
            Instant::now(),
        );
        let error = result.expect_err("approval deadline must expire");
        assert!(matches!(error, AppError::Rejected(_)));
        assert!(!should_fallback_from_lan(&error));
        assert!(transport.is_closed());
        assert!(
            matches!(events.as_slice(), [PlenumEvent::Transfer(TransferEvent::Declined {
            direction: TransferDirection::Send,
            reason,
        })] if reason == "approval_timeout")
        );
    }

    #[test]
    fn lan_fallback_only_for_network_path_failures() {
        let reset = TransportError::ConnectionReset { operation: "read" };
        assert!(should_fallback_from_lan(&AppError::Transport(
            reset.clone()
        )));
        assert!(should_fallback_from_lan(&AppError::Flow(
            crate::flow::FlowError::Transport(reset),
        )));
        assert!(should_fallback_from_lan(&AppError::Stalled(
            "no packets".into()
        )));
        assert!(should_fallback_from_lan(&AppError::Transport(
            TransportError::Io {
                operation: "read",
                kind: std::io::ErrorKind::ConnectionAborted,
                message: "network disconnected".into(),
            }
        )));

        for message in [
            "declined",
            "approval timed out",
            "pin_rejected",
            "peer cancelled",
        ] {
            assert!(!should_fallback_from_lan(&AppError::Rejected(
                message.into()
            )));
        }
        assert!(!should_fallback_from_lan(&AppError::Cancelled));
        assert!(!should_fallback_from_lan(&AppError::InvalidRequest(
            "bad packet".into()
        )));
        assert!(!should_fallback_from_lan(&AppError::Io(
            std::io::Error::from(std::io::ErrorKind::PermissionDenied)
        )));
        assert!(!should_fallback_from_lan(&AppError::Transport(
            TransportError::Io {
                operation: "secure frame",
                kind: std::io::ErrorKind::InvalidData,
                message: "failed to authenticate encrypted frame".into(),
            }
        )));
        assert!(!should_fallback_from_lan(&AppError::Transport(
            TransportError::FrameTooLarge {
                len: 1024,
                max: 512,
            }
        )));
    }

    #[test]
    fn relay_retry_only_for_dead_path_or_timeout_with_turn_available() {
        let stun_only = vec![IceServer::new(vec!["stun:stun.example.com:3478".into()])];
        let with_turn = vec![
            IceServer::new(vec!["stun:stun.example.com:3478".into()]),
            IceServer::with_credentials(
                vec!["turn:turn.example.com:3478?transport=udp".into()],
                "user",
                "secret",
            ),
        ];

        let dead_path = AppError::Transport(TransportError::DeadPath);
        let timeout = AppError::Rtc(crate::rtc::RtcError::Timeout);
        let peer_never_arrived = AppError::Rtc(crate::rtc::RtcError::PeerNeverArrived);
        let cancelled = AppError::Cancelled;
        let rejected = AppError::Rejected("declined".into());
        let closed = AppError::Transport(TransportError::Closed);

        assert!(should_retry_via_relay(&dead_path, &with_turn));
        assert!(should_retry_via_relay(&timeout, &with_turn));

        // No TURN server: forcing relay-only ICE cannot produce candidates.
        assert!(!should_retry_via_relay(&dead_path, &stun_only));
        assert!(!should_retry_via_relay(&timeout, &stun_only));

        // Non-path failures must never trigger a retry.
        assert!(!should_retry_via_relay(&cancelled, &with_turn));
        assert!(!should_retry_via_relay(&rejected, &with_turn));
        // PeerNeverArrived: remote never joined signaling; forcing relay again is useless
        assert!(!should_retry_via_relay(&peer_never_arrived, &with_turn));
        assert!(!should_retry_via_relay(&closed, &with_turn));
    }

    #[test]
    fn failure_events_preserve_terminal_outcomes_and_resume_message() {
        let mut events = Vec::new();
        let network_error =
            AppError::Transport(TransportError::ConnectionReset { operation: "read" });

        emit_failed(
            &mut |event| events.push(event),
            TransferDirection::Receive,
            &network_error,
            true,
        );
        emit_failed(
            &mut |event| events.push(event),
            TransferDirection::Receive,
            &AppError::Cancelled,
            true,
        );
        emit_failed(
            &mut |event| events.push(event),
            TransferDirection::Receive,
            &AppError::Rejected("declined".to_string()),
            true,
        );

        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            PlenumEvent::Transfer(TransferEvent::Failed {
                message,
                recoverable: true,
                ..
            }) if message == "Connection lost. Your partial transfer was saved and can be resumed."
        ));
    }
}
