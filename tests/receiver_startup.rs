//! Local readiness and cancellation must not wait for optional internet setup.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use plenum::app::engine::PlenumCore;
use plenum::app::error::AppError;
use plenum::app::types::{
    CorePermissions, PlenumEvent, ReceiveUnifiedRequest, SendUnifiedRequest, TransferEvent,
    TransferMode, TransferOptions, UnifiedSharePayload,
};

const TURN_DELAY: Duration = Duration::from_secs(2);
const LOCAL_DEADLINE: Duration = Duration::from_millis(750);

// An actual localhost HTTP connection whose TURN response deliberately stalls.
// The release flag also bounds cleanup when an assertion or transfer fails.
struct SlowTurn {
    url: String,
    requested: mpsc::Receiver<()>,
    release: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl SlowTurn {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let release = Arc::new(AtomicBool::new(false));
        let stop = release.clone();
        let (tx, requested) = mpsc::channel();
        let worker = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
                if let Ok((mut stream, _)) = listener.accept() {
                    // Windows accepted sockets can retain nonblocking mode from
                    // the listener; wait for HTTP bytes instead of treating an
                    // immediate WouldBlock as a failed credential request.
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(1)))
                        .unwrap();
                    let mut buffer = [0; 4096];
                    let size = stream.read(&mut buffer).unwrap_or_default();
                    if !buffer[..size].starts_with(b"GET /turn-credentials?") {
                        continue;
                    }
                    let _ = tx.send(());
                    let until = Instant::now() + TURN_DELAY;
                    while !stop.load(Ordering::Relaxed) && Instant::now() < until {
                        thread::sleep(Duration::from_millis(5));
                    }
                    let _ = stream.write_all(
                        b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
        });
        Self {
            url,
            requested,
            release,
            worker: Some(worker),
        }
    }

    fn wait_for_request(&self) {
        self.requested
            .recv_timeout(Duration::from_secs(5))
            .expect("TURN lookup started");
    }
}

impl Drop for SlowTurn {
    fn drop(&mut self) {
        self.release.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn request(label: &str, relay_url: String) -> ReceiveUnifiedRequest {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    ReceiveUnifiedRequest {
        output_dir: std::env::temp_dir().join(format!("plenum-startup-{label}-{unique}")),
        relay_server_url: relay_url,
        session_id: label.into(),
        my_peer_id: format!("receiver-{label}"),
        ice_servers: Vec::new(),
        connect_timeout_secs: 5,
        port: 0,
        require_pin: false,
        auto_accept: false,
        device_name: None,
        permissions: CorePermissions::full(),
        options: TransferOptions::default(),
    }
}

#[test]
fn fresh_qr_and_lan_approval_do_not_wait_for_turn() {
    let turn = SlowTurn::new();
    let req = request("FASTQR", turn.url.clone());
    let output = req.output_dir.clone();
    fs::create_dir_all(output.join("send")).unwrap();
    let file_path = output.join("send/source.bin");
    fs::write(&file_path, b"authenticated local startup").unwrap();
    let mut core = PlenumCore::new();
    let control = core.control();
    let cancel = control.clone();
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    let receiver = thread::spawn(move || {
        core.receive_file_unified(req, &mut |event| {
            // Preserve the normal approval requirement in this speed regression.
            if matches!(
                event,
                PlenumEvent::Transfer(TransferEvent::IncomingRequest { .. })
            ) {
                control.accept();
            }
            let _ = tx.send(event);
        })
    });
    let mut payload = UnifiedSharePayload::new("FASTQR");
    loop {
        if let PlenumEvent::Transfer(TransferEvent::Listening {
            port,
            public_key,
            qr_secret,
            ..
        }) = rx.recv_timeout(Duration::from_secs(5)).unwrap()
        {
            payload.port = port;
            payload.public_key = public_key;
            payload.qr_secret = qr_secret;
            break;
        }
    }
    let qr_elapsed = started.elapsed();
    assert!(payload.public_key.is_some() && payload.qr_secret.is_some());
    payload.lan_ips = vec!["127.0.0.1".into()];
    turn.wait_for_request();
    let connect_started = Instant::now();
    let sent = PlenumCore::new().send_file_unified(
        SendUnifiedRequest {
            file_path,
            file_paths: Vec::new(),
            payload,
            relay_server_url: turn.url.clone(),
            my_peer_id: "sender-fastqr".into(),
            ice_servers: Vec::new(),
            connect_timeout_secs: 5,
            device_name: None,
            permissions: CorePermissions::full(),
            options: TransferOptions::default(),
        },
        &mut |_| {},
    );
    let elapsed = connect_started.elapsed();
    if sent.is_err() {
        cancel.cancel();
    }
    let received = receiver.join().unwrap();
    eprintln!("fresh QR: {qr_elapsed:?}; LAN through approval/completion: {elapsed:?}");
    assert_eq!(sent.unwrap().mode, TransferMode::Lan);
    assert_eq!(received.unwrap().mode, TransferMode::Lan);
    assert_eq!(
        fs::read(output.join("source.bin")).unwrap(),
        b"authenticated local startup"
    );
    let events: Vec<_> = rx.try_iter().collect();
    assert!(events.iter().any(|event| matches!(
        event,
        PlenumEvent::Transfer(TransferEvent::IncomingRequest { .. })
    )));
    assert!(!events.iter().any(|event| matches!(
        event,
        PlenumEvent::Transfer(TransferEvent::VerificationCode(_))
    )));
    assert!(qr_elapsed < LOCAL_DEADLINE, "fresh QR took {qr_elapsed:?}");
    assert!(
        elapsed < LOCAL_DEADLINE,
        "LAN waited for optional TURN: {elapsed:?}"
    );
}

#[test]
fn cancelling_receiver_during_turn_lookup_is_prompt() {
    let turn = SlowTurn::new();
    let req = request("CANCELQR", turn.url.clone());
    let mut core = PlenumCore::new();
    let control = core.control();
    let (tx, rx) = mpsc::channel();
    let receiver = thread::spawn(move || {
        core.receive_file_unified(req, &mut |event| {
            let _ = tx.send(event);
        })
    });
    loop {
        if matches!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            PlenumEvent::Transfer(TransferEvent::Listening { .. })
        ) {
            break;
        }
    }
    turn.wait_for_request();
    let started = Instant::now();
    control.cancel();
    let result = receiver.join().unwrap();
    let elapsed = started.elapsed();
    eprintln!("cancel during TURN: {elapsed:?}");
    assert!(matches!(result, Err(AppError::Cancelled)));
    assert!(rx.try_iter().any(|event| matches!(
        event,
        PlenumEvent::Transfer(TransferEvent::Cancelled { .. })
    )));
    assert!(
        elapsed < LOCAL_DEADLINE,
        "cancel waited for optional TURN: {elapsed:?}"
    );
}
