//! QR possession replaces the manual LAN comparison, not file-transfer consent.
use plenum::app::{
    PlenumCore,
    error::AppError,
    types::{
        CorePermissions, PlenumEvent, ReceiveUnifiedRequest, SendUnifiedRequest, SessionControl,
        TransferEvent, TransferMode, TransferOptions, TransferSummary, UnifiedSharePayload,
    },
};
use std::{fs, path::PathBuf, sync::mpsc, thread, time::Duration};

type TransferResult = Result<TransferSummary, AppError>;

fn dir(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "plenum-qr-{label}-{}-{}",
        std::process::id(),
        rand::random::<u32>()
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

struct Receiver {
    control: SessionControl,
    events: mpsc::Receiver<PlenumEvent>,
    thread: thread::JoinHandle<TransferResult>,
    payload: UnifiedSharePayload,
    output: PathBuf,
}

fn receiver(auto_accept: bool, require_pin: bool) -> Receiver {
    receiver_with_relay(auto_accept, require_pin, "ws://127.0.0.1:1/ws".into())
}

fn receiver_with_relay(auto_accept: bool, require_pin: bool, relay: String) -> Receiver {
    let mut core = PlenumCore::new();
    let control = core.control();
    let output = dir("output");
    let receiver_output = output.clone();
    let (tx, events) = mpsc::channel();
    let thread = thread::spawn(move || {
        core.receive_file_unified(
            ReceiveUnifiedRequest {
                output_dir: receiver_output,
                relay_server_url: relay,
                session_id: "QRTEST001".into(),
                my_peer_id: "qr-receiver".into(),
                ice_servers: vec![],
                connect_timeout_secs: 5,
                port: 0,
                require_pin,
                auto_accept,
                device_name: None,
                permissions: CorePermissions::full(),
                options: TransferOptions::default(),
            },
            &mut |event| {
                let _ = tx.send(event);
            },
        )
    });
    let mut payload = UnifiedSharePayload::new("QRTEST001");
    loop {
        if let PlenumEvent::Transfer(TransferEvent::Listening {
            port,
            pin,
            public_key,
            qr_secret,
        }) = events.recv_timeout(Duration::from_secs(10)).unwrap()
        {
            payload.lan_ips = vec!["127.0.0.1".into()];
            payload.port = port;
            payload.pin = require_pin.then_some(pin.unwrap());
            payload.public_key = public_key;
            payload.qr_secret = qr_secret;
            break;
        }
    }
    Receiver {
        control,
        events,
        thread,
        payload,
        output,
    }
}

fn send(payload: UnifiedSharePayload) -> (TransferResult, Vec<PlenumEvent>) {
    send_with_relay(payload, "ws://127.0.0.1:1/ws".into())
}

fn send_with_relay(
    payload: UnifiedSharePayload,
    relay: String,
) -> (TransferResult, Vec<PlenumEvent>) {
    send_bytes_with_relay(payload, relay, b"QR-verified payload")
}

fn send_bytes_with_relay(
    payload: UnifiedSharePayload,
    relay: String,
    bytes: &[u8],
) -> (TransferResult, Vec<PlenumEvent>) {
    let source = dir("source").join("qr-file.bin");
    fs::write(&source, bytes).unwrap();
    let mut events = vec![];
    let result = PlenumCore::new().send_file_unified(
        SendUnifiedRequest {
            file_path: source,
            file_paths: vec![],
            payload,
            relay_server_url: relay,
            my_peer_id: "qr-sender".into(),
            ice_servers: vec![],
            connect_timeout_secs: 5,
            device_name: None,
            permissions: CorePermissions::full(),
            options: TransferOptions::default(),
        },
        &mut |event| events.push(event),
    );
    (result, events)
}

fn codes(events: &[PlenumEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            PlenumEvent::Transfer(TransferEvent::VerificationCode(code)) => Some(code.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn full_qr_skips_comparison_on_both_screens_with_or_without_pin_setting() {
    for require_pin in [false, true] {
        let receiver = receiver(true, require_pin);
        // Roundtrip the actual shared URI, not a test-only authentication flag.
        let payload = UnifiedSharePayload::parse_uri(&receiver.payload.to_uri()).unwrap();
        let (sent, sender_events) = send(payload);
        assert_eq!(sent.unwrap().mode, TransferMode::Lan);
        assert_eq!(
            receiver.thread.join().unwrap().unwrap().mode,
            TransferMode::Lan
        );
        let receiver_events: Vec<_> = receiver.events.try_iter().collect();
        assert!(codes(&sender_events).is_empty());
        assert!(codes(&receiver_events).is_empty());
        assert_eq!(
            fs::read(receiver.output.join("qr-file.bin")).unwrap(),
            b"QR-verified payload"
        );
    }
}

#[test]
fn qr_verification_does_not_bypass_normal_file_acceptance() {
    let receiver = receiver(false, false);
    let payload = receiver.payload.clone();
    let sender = thread::spawn(move || send(payload));
    let mut receiver_events = vec![];
    loop {
        let event = receiver
            .events
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        let incoming = matches!(
            event,
            PlenumEvent::Transfer(TransferEvent::IncomingRequest { .. })
        );
        receiver_events.push(event);
        if incoming {
            break;
        }
    }
    assert!(codes(&receiver_events).is_empty());
    assert!(
        !receiver.output.join("qr-file.bin").exists()
            || fs::metadata(receiver.output.join("qr-file.bin"))
                .unwrap()
                .len()
                == 0
    );
    receiver.control.accept();
    let (sent, sender_events) = sender.join().unwrap();
    assert!(sent.is_ok());
    assert!(codes(&sender_events).is_empty());
    assert!(receiver.thread.join().unwrap().is_ok());
}

#[test]
fn legacy_public_key_only_displays_matching_codes_on_both_devices() {
    let receiver = receiver(true, false);
    let mut payload = receiver.payload.clone();
    payload.qr_secret = None;
    let sender = thread::spawn(move || send(payload));
    let mut receiver_events = vec![];
    loop {
        let event = receiver
            .events
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        let incoming = matches!(
            event,
            PlenumEvent::Transfer(TransferEvent::IncomingRequest { .. })
        );
        receiver_events.push(event);
        if incoming {
            break;
        }
    }
    assert_eq!(codes(&receiver_events).len(), 1);
    assert!(
        receiver
            .events
            .recv_timeout(Duration::from_millis(150))
            .is_err(),
        "unverified sender must wait despite auto_accept"
    );
    receiver.control.accept();
    let (sent, sender_events) = sender.join().unwrap();
    assert!(sent.is_ok());
    assert_eq!(codes(&sender_events), codes(&receiver_events));
    assert!(receiver.thread.join().unwrap().is_ok());
}

#[test]
fn wrong_qr_credentials_are_terminal_and_do_not_try_webrtc() {
    for wrong_key in [false, true] {
        let receiver = receiver(true, false);
        let mut payload = receiver.payload.clone();
        if wrong_key {
            payload.public_key = Some("00".repeat(32));
        } else {
            payload.qr_secret = Some("00".repeat(32));
        }
        let (sent, events) = send(payload);
        assert!(matches!(sent, Err(AppError::Transport(_))));
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, PlenumEvent::Transfer(TransferEvent::PathSelected { .. })))
        );
        receiver.control.cancel();
        assert!(matches!(
            receiver.thread.join().unwrap(),
            Err(AppError::Cancelled)
        ));
        assert!(!receiver.output.join("qr-file.bin").exists());
    }
}

#[test]
fn qr_credentials_are_fresh_per_receive_session() {
    let first = receiver(true, false);
    let second = receiver(true, false);
    assert_ne!(first.payload.qr_secret, second.payload.qr_secret);
    assert_ne!(first.payload.public_key, second.payload.public_key);
    for receiver in [first, second] {
        let token = receiver.payload.qr_secret.as_ref().unwrap();
        assert_eq!(token.len(), 64);
        assert!(token.bytes().all(|b| b.is_ascii_hexdigit()));
        receiver.control.cancel();
        assert!(matches!(
            receiver.thread.join().unwrap(),
            Err(AppError::Cancelled)
        ));
    }
}

#[test]
fn invalid_qr_security_fields_fail_without_silent_downgrade() {
    for (key, token) in [
        (Some("00".repeat(32)), Some(String::new())),
        (None, Some("00".repeat(32))),
        (Some("é".repeat(32)), None),
        (Some("00".repeat(32)), Some("wrong".into())),
    ] {
        let mut payload = UnifiedSharePayload::new("QRTEST001");
        payload.public_key = key;
        payload.qr_secret = token;
        let parsed = UnifiedSharePayload::parse_uri(&payload.to_uri()).unwrap();
        let (sent, events) = send(parsed);
        assert!(matches!(sent, Err(AppError::InvalidRequest(_))));
        assert!(events.is_empty());
    }
}

#[test]
fn qr_verification_is_preserved_when_lan_falls_back_to_webrtc() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let relay = runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = relay_server::build_router(std::sync::Arc::new(relay_server::AppState::new(
            None,
            vec![],
        )));
        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        format!("ws://{address}/ws")
    });
    let receiver = receiver_with_relay(true, false, relay.clone());
    let mut payload = UnifiedSharePayload::parse_uri(&receiver.payload.to_uri()).unwrap();
    // A refused TCP port is a network failure, so WebRTC is allowed. It must
    // still authenticate the exact QR token/key before transmitting file data.
    payload.port = 1;
    let bytes: Vec<u8> = (0..384 * 1024).map(|n| (n % 251) as u8).collect();
    let (sent, sender_events) = send_bytes_with_relay(payload, relay, &bytes);
    let received = receiver.thread.join().unwrap();
    assert_eq!(sent.unwrap().mode, TransferMode::Direct);
    assert_eq!(received.unwrap().mode, TransferMode::Direct);
    let receiver_events: Vec<_> = receiver.events.try_iter().collect();
    assert!(codes(&sender_events).is_empty());
    assert!(codes(&receiver_events).is_empty());
    assert_eq!(
        fs::read(receiver.output.join("qr-file.bin")).unwrap(),
        bytes
    );
}

#[test]
fn qr_authenticated_decline_still_aborts_both_peers() {
    let receiver = receiver(false, false);
    let payload = receiver.payload.clone();
    let sender = thread::spawn(move || send(payload));
    loop {
        if matches!(
            receiver
                .events
                .recv_timeout(Duration::from_secs(10))
                .unwrap(),
            PlenumEvent::Transfer(TransferEvent::IncomingRequest { .. })
        ) {
            break;
        }
    }
    receiver.control.decline();
    let (sent, events) = sender.join().unwrap();
    assert!(matches!(sent, Err(AppError::Rejected(_))));
    assert!(matches!(
        receiver.thread.join().unwrap(),
        Err(AppError::Rejected(_))
    ));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, PlenumEvent::Transfer(TransferEvent::Started { .. })))
    );
}
