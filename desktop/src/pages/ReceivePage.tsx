import React, { useState, useEffect, useRef } from "react";
import { useNavigate } from "react-router-dom";
import { invoke } from "@tauri-apps/api/core";
import { listen, UnlistenFn } from "@tauri-apps/api/event";
import { downloadDir } from "@tauri-apps/api/path";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import {
  Copy,
  Check,
  CheckCircle2,
  X,
  Radio,
  Plus,
  ShieldCheck,
  ShieldAlert,
  AlertCircle,
  RefreshCw,
} from "lucide-react";
import { FileIcon } from "../components/icons/AppIcons";
import { TransferRouteBadge } from "../components/TransferRouteBadge";
import { QRCodeSVG } from "qrcode.react";
import { PlenumEventEnvelope, TransferEvent, ReceiveUnifiedRequest, TransferSummary, TransferUiPhase } from "../types/rust";
import { useSettings } from "../context/SettingsContext";
import { addHistoryEntry } from "../services/history";
import { formatBytes, formatDuration, formatSelectedPath, formatTransferMode, progressPercent } from "../utils/format";
import { isStaleSession, abandonSession } from "../utils/session";
import { createTransferMetrics, updateTransferMetrics, TransferMetricsState } from "../utils/transferMetrics";
import { encodeUnifiedQr } from "../utils/qrPayload";
import TransferAcceptDialog, { IncomingTransfer } from "../components/TransferAcceptDialog";
import { getRelayServerUrl, DEFAULT_ICE_SERVERS } from "../config";

type LogEvent = { level: string; message: string };

const logToConsole = (_log: LogEvent) => undefined;

const STATE_LABELS: Record<string, string> = {
  Discovering: "Searching...",
  Listening: "Ready to receive files",
  Connecting: "Connecting to device...",
  SignalingConnected: "Connecting to device...",
  NegotiatingIce: "Establishing connection...",
  Connected: "Connected to device...",
};

const friendlyState = (state: string): string => STATE_LABELS[state] ?? "Connecting to device...";


const ReceivePage: React.FC = () => {
  const navigate = useNavigate();
  const [phase, setPhase] = useState<TransferUiPhase>("idle");
  const [deviceName, setDeviceName] = useState<string | null>("Loading...");
  const [localIp, setLocalIp] = useState<string | null>(null);
  const [localIps, setLocalIps] = useState<string[]>([]);
  const [username, setUsername] = useState<string | null>(null);
  const [status, setStatus] = useState<string>("Ready to receive files...");
  const [progress, setProgress] = useState<{ transferred: number, total: number } | null>(null);
  const [currentFile, setCurrentFile] = useState<{ name: string; totalBytes: number } | null>(null);
  const [activePeer, setActivePeer] = useState<{ name: string; address?: string } | null>(null);
  const [pin, setPin] = useState<string | null>(null);
  const [port, setPort] = useState<number | null>(null);
  const [roomCode, setRoomCode] = useState<string | null>(null);
  const [roomCodeCopied, setRoomCodeCopied] = useState(false);
  const [selectedPathBadge, setSelectedPathBadge] = useState<string | null>(null);
  const [copyError, setCopyError] = useState<string | null>(null);
  const [isQrModalOpen, setIsQrModalOpen] = useState(false);
  const [incoming, setIncoming] = useState<IncomingTransfer | null>(null);
  const [publicKey, setPublicKey] = useState<string | null>(null);
  const [qrSecret, setQrSecret] = useState<string | null>(null);
  const [savedPath, setSavedPath] = useState<string | null>(null);
  const [speedText, setSpeedText] = useState<string | null>(null);
  const [etaText, setEtaText] = useState<string | null>(null);
  const [technicalDetails, setTechnicalDetails] = useState<string | null>(null);
  const [transferFailed, setTransferFailed] = useState(false);
  const [completedSummary, setCompletedSummary] = useState<TransferSummary | null>(null);
  const successResetRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const dismissSuccessRef = useRef<(() => void) | null>(null);
  const metricsRef = useRef<TransferMetricsState | null>(null);
  const terminalEventRef = useRef(false);
  const activeSessionRef = useRef(0);
  const sessionFloorRef = useRef(0);
  const peerIdRef = useRef<string>("");
  const teardownRef = useRef<Promise<void>>(Promise.resolve());
  const { settings, addSavedDevice, getTrustStatus, dismissQuarantineAlert } = useSettings();
  const settingsRef = useRef(settings);
  settingsRef.current = settings;
  const getTrustStatusRef = useRef(getTrustStatus);
  getTrustStatusRef.current = getTrustStatus;
  const outputDirRef = useRef<string>("");

  const handleCopyRoomCode = async () => {
    if (!roomCode) return;
    try {
      await navigator.clipboard.writeText(roomCode);
      setCopyError(null);
      setRoomCodeCopied(true);
      setTimeout(() => setRoomCodeCopied(false), 2000);
    } catch (err) {
      console.error("Clipboard write failed:", err);
      setCopyError("Couldn't copy to clipboard — select and copy the code manually.");
    }
  };

  const handleEndSession = async () => {
    if (dismissSuccessRef.current) {
      dismissSuccessRef.current();
      dismissSuccessRef.current = null;
    }
    try {
      if (activeSessionRef.current) {
        await invoke("cancel_session_command", { sessionId: activeSessionRef.current });
      }
    } catch (err) {
      console.error("Failed to cancel session:", err);
    }
    navigate("/");
  };

  const handleDismissSuccess = () => {
    resetReceiveUi();
    if (dismissSuccessRef.current) {
      dismissSuccessRef.current();
      dismissSuccessRef.current = null;
    }
  };

  const handleCancelTransfer = async () => {
    try {
      if (activeSessionRef.current) {
        await invoke("cancel_session_command", { sessionId: activeSessionRef.current });
      }
    } catch (err) {
      console.error("Failed to cancel transfer:", err);
    }
    setPhase("cancelled");
    setStatus("Transfer cancelled");
  };

  const handleAcceptResponse = (accept: boolean) => {
    const sessionId = activeSessionRef.current;
    setIncoming(null);
    invoke("respond_to_incoming_command", { sessionId, accept }).catch(() => setStatus("Could not respond to the transfer request. Please try again."));
    if (!accept) {
      terminalEventRef.current = true;
      setPhase("failed");
      setStatus("Transfer declined");
    }
  };

  const resetReceiveUi = () => {
    if (successResetRef.current) {
      clearTimeout(successResetRef.current);
      successResetRef.current = null;
    }
    setSavedPath(null);
    setCompletedSummary(null);
    setProgress(null);
    setCurrentFile(null);
    setActivePeer(null);
    setSpeedText(null);
    setEtaText(null);
    metricsRef.current = null;
    setTransferFailed(false);
    setTechnicalDetails(null);
    setSelectedPathBadge(null);
    setPhase("listening");
    setStatus("Ready to receive files (Local Wi-Fi & Internet active)");
  };


  const handleTransferEvent = (trans: TransferEvent) => {
    if (terminalEventRef.current) {
      return;
    }
    if ("StateChanged" in trans) {
      if (trans.StateChanged.state === "Listening") {
        setPhase("listening");
        setStatus("Ready to receive files (Local Wi-Fi & Internet active)");
      } else if (trans.StateChanged.state !== "Closed") {
        setPhase("connecting");
        setStatus(friendlyState(trans.StateChanged.state));
      }
    } else if ("PathSelected" in trans) {
      setSelectedPathBadge(formatSelectedPath(trans.PathSelected.path));
    } else if ("ConnectionEstablished" in trans) {
      const label = formatTransferMode(trans.ConnectionEstablished.mode);
      setSelectedPathBadge(label);
      setStatus(label ? `Connected via ${label}` : "Connected to device");
    } else if ("IncomingRequest" in trans) {
      const trust = getTrustStatusRef.current(trans.IncomingRequest.sender_name);
      setIncoming({
        fileName: trans.IncomingRequest.file_name,
        totalBytes: trans.IncomingRequest.total_bytes,
        senderName: trans.IncomingRequest.sender_name,
        peer: trans.IncomingRequest.peer,
        trustState: trust.trustState,
        sameNameNewKey: trust.sameNameNewKey,
      });
      setCurrentFile({
        name: trans.IncomingRequest.file_name,
        totalBytes: trans.IncomingRequest.total_bytes,
      });
      if (trans.IncomingRequest.sender_name || trans.IncomingRequest.peer) {
        setActivePeer({
          name: trans.IncomingRequest.sender_name || "Sender Device",
          address: trans.IncomingRequest.peer,
        });
      }
    } else if ("Cancelled" in trans) {
      terminalEventRef.current = true;
      setPhase("cancelled");
      setStatus("Transfer cancelled");
      setProgress(null);
      setSpeedText(null);
      setEtaText(null);
      metricsRef.current = null;
      setIncoming(null);
    } else if ("Declined" in trans) {
      terminalEventRef.current = true;
      setPhase("failed");
      setTransferFailed(true);
      setStatus("Transfer declined");
      setProgress(null);
      setSpeedText(null);
      setEtaText(null);
      metricsRef.current = null;
      setIncoming(null);
      setTimeout(() => {
        resetReceiveUi();
      }, 2000);
    } else if ("Failed" in trans) {
      terminalEventRef.current = true;
      setPhase("failed");
      setTransferFailed(true);
      setStatus(trans.Failed.message);
      setProgress(null);
      setSpeedText(null);
      setEtaText(null);
      metricsRef.current = null;
    } else if ("Started" in trans) {
      if (successResetRef.current) {
        clearTimeout(successResetRef.current);
        successResetRef.current = null;
      }
      terminalEventRef.current = false;
      setPhase("transferring");
      setTransferFailed(false);
      setTechnicalDetails(null);
      setIncoming(null);
      setSavedPath(null);
    setCompletedSummary(null);
      setCurrentFile({
        name: trans.Started.file_name,
        totalBytes: trans.Started.total_bytes,
      });
      setStatus(trans.Started.resumed_bytes > 0
        ? `Resuming ${trans.Started.file_name} from ${formatBytes(trans.Started.resumed_bytes)}...`
        : `Receiving ${trans.Started.file_name}...`);
      metricsRef.current = createTransferMetrics(trans.Started.total_bytes, trans.Started.resumed_bytes);
      setProgress({ transferred: trans.Started.resumed_bytes, total: trans.Started.total_bytes });
      setSpeedText(null);
      setEtaText(null);
    } else if ("Resumed" in trans) {
      setPhase("transferring");
      setStatus(`Resuming receive from ${formatBytes(trans.Resumed.resumed_bytes)}...`);
      setProgress((current) => current ? { ...current, transferred: trans.Resumed.resumed_bytes } : current);
    } else if ("Progress" in trans) {
      setPhase("transferring");
      if (metricsRef.current) {
        const metrics = updateTransferMetrics(metricsRef.current, trans.Progress.transferred_bytes);
        setProgress({ transferred: trans.Progress.transferred_bytes, total: trans.Progress.total_bytes });
        if (metrics.speedBps != null) {
          setSpeedText(`${formatBytes(Math.round(metrics.speedBps))}/s`);
        }
        setEtaText(metrics.etaSeconds != null && metrics.etaSeconds > 0 ? `${metrics.etaSeconds}s left` : "");
      } else {
        setProgress({ transferred: trans.Progress.transferred_bytes, total: trans.Progress.total_bytes });
      }
    } else if ("Completed" in trans) {
      terminalEventRef.current = true;
      setPhase("succeeded");
      setTransferFailed(false);
      setTechnicalDetails(null);
      const summary: TransferSummary = trans.Completed;
      setSelectedPathBadge(formatTransferMode(summary.mode));
      setCompletedSummary(summary);
      setCurrentFile({
        name: summary.file_name,
        totalBytes: summary.total_bytes,
      });
      if (summary.peer_name || summary.peer) {
        setActivePeer({
          name: summary.peer_name || "Sender Device",
          address: summary.peer,
        });
      }
      const resumedBytes = summary.resumed_bytes ?? 0;
      const sessionBytes = Math.max(0, summary.total_bytes - resumedBytes);
      const path = outputDirRef.current
        ? `${outputDirRef.current}${outputDirRef.current.endsWith("\\") || outputDirRef.current.endsWith("/") ? "" : "\\"}${summary.file_name}`
        : null;
      addHistoryEntry({
        direction: "receive",
        fileName: summary.file_name,
        size: summary.total_bytes,
        resumedBytes,
        sessionBytes,
        peerName: summary.peer_name || summary.peer || "Unknown peer",
        durationMs: summary.elapsed_ms,
        mode: summary.mode,
        path: path ?? undefined,
        timestamp: new Date().toISOString(),
      });
      setSavedPath(path);
      const peerLabel = summary.peer_name ? `${summary.peer_name} (${summary.peer ?? ""})` : summary.peer ?? "peer";
      const resumedNote = resumedBytes > 0 ? ` (Resumed from ${formatBytes(resumedBytes)})` : "";
      setStatus(`Received ${summary.file_name} from ${peerLabel} in ${formatDuration(summary.elapsed_ms)}${resumedNote}`);
      setProgress(null);
      setSpeedText(null);
      setEtaText(null);
      metricsRef.current = null;
    }
  };

  const handleTransferEventRef = useRef(handleTransferEvent);
  handleTransferEventRef.current = handleTransferEvent;
  const handleLogEvent = (log: LogEvent) => {
    logToConsole(log);
    if (log.level === "Error") {
      setTechnicalDetails(log.message);
    }
  };
  const handleLogEventRef = useRef(handleLogEvent);
  handleLogEventRef.current = handleLogEvent;

  useEffect(() => {
    invoke<string | null>("get_device_name").then(setDeviceName).catch(() => setDeviceName(null));
    invoke<string | null>("get_local_ip").then(setLocalIp).catch(() => setLocalIp(null));
    invoke<string[]>("get_local_ips_command").then(setLocalIps).catch(() => setLocalIps([]));
    invoke<string | null>("get_username").then(setUsername).catch(() => setUsername(null));
  }, []);

  useEffect(() => {
    let unlisten: UnlistenFn | undefined;
    let cancelled = false;
    const prior = teardownRef.current;
    let markDone: () => void = () => {};
    teardownRef.current = new Promise<void>((resolve) => { markDone = resolve; });

    const setupUnifiedReceiver = async () => {
      setQrSecret(null);
      setPublicKey(null);
      setPort(null);
      await prior;
      if (cancelled) return;

      const fn = await listen<PlenumEventEnvelope>("plenum-event", (event) => {
        const { session_id, event: payload } = event.payload;
        if (isStaleSession(session_id, activeSessionRef, sessionFloorRef)) return;
        if ("Transfer" in payload) {
          const trans = payload.Transfer;
          if ("Listening" in trans) {
            setPort(trans.Listening.port);
            setPublicKey(trans.Listening.public_key ?? null);
            setQrSecret(trans.Listening.qr_secret ?? null);
            setPin(settingsRef.current.receive.requirePin ? trans.Listening.pin ?? null : null);
          } else {
            handleTransferEventRef.current(trans);
          }
        } else if ("Log" in payload) {
          handleLogEventRef.current(payload.Log);
        }
      });

      if (cancelled) { fn(); return; }
      unlisten = fn;

      const [code, myPeerId, ips, downloadsPath] = await Promise.all([
        invoke<string>("generate_room_code_command"),
        invoke<string>("generate_peer_id_command"),
        invoke<string[]>("get_local_ips_command").catch(() => []),
        downloadDir(),
      ]);

      if (cancelled) return;
      setRoomCode(code);
      peerIdRef.current = myPeerId;
      if (ips && ips.length > 0) {
        setLocalIps(ips);
      }

      const targetOutputDir = settings.customReceiveFolder || downloadsPath;
      outputDirRef.current = targetOutputDir;

      const activeRelayUrl = getRelayServerUrl(settings.relayServerUrl);

      const req: ReceiveUnifiedRequest = {
        output_dir: targetOutputDir,
        relay_server_url: activeRelayUrl,
        session_id: code,
        my_peer_id: myPeerId,
        ice_servers: [...DEFAULT_ICE_SERVERS],
        connect_timeout_secs: 600,
        port: 0,
        require_pin: settings.receive.requirePin,
        auto_accept: settings.receive.autoAccept,
        device_name: settings.deviceName || undefined,
        permissions: { local_network: true, file_system_read: true, file_system_write: true, background_transfer: false },
        options: { chunk_size: 32768, window_size: 128, timeout_ticks: 15000 }
      };

      while (!cancelled) {
        // Do not show the previous session's QR while new credentials bind.
        setQrSecret(null);
        setPublicKey(null);
        setPort(null);
        terminalEventRef.current = false;
        setPhase("listening");
        setStatus("Ready to receive files");
        try {
          const result = await invoke<TransferSummary>("receive_file_unified_command", { request: req });
          void result;
          if (!cancelled) {
            await new Promise<void>((resolve) => {
              dismissSuccessRef.current = resolve;
            });
          }
        } catch (err) {
          if (!cancelled && !terminalEventRef.current) {
            terminalEventRef.current = true;
            setPhase("failed");
            setStatus(`Could not receive the file: ${err instanceof Error ? err.message : String(err)}`);
          }
          if (!cancelled) {
            await new Promise<void>((resolve) => {
              dismissSuccessRef.current = resolve;
            });
          }
        }
      }
    };

    setupUnifiedReceiver().finally(() => markDone());

    return () => {
      cancelled = true;
      if (dismissSuccessRef.current) {
        dismissSuccessRef.current();
        dismissSuccessRef.current = null;
      }
      if (successResetRef.current) clearTimeout(successResetRef.current);
      abandonSession(activeSessionRef, sessionFloorRef);
      if (unlisten) unlisten();
      invoke("cancel_session_command", { sessionId: activeSessionRef.current }).catch(console.error);
    };
  }, [settings.receive.requirePin, settings.receive.autoAccept, settings.deviceName, settings.customReceiveFolder]);

  const isFailed = phase === "failed" || transferFailed;

  const unifiedQr = roomCode && port && publicKey && qrSecret ? encodeUnifiedQr({
    version: 1,
    room_code: roomCode,
    lan_ips: localIps.length > 0 ? localIps : (localIp ? [localIp] : []),
    port: port || 0,
    pin: pin || undefined,
    peer_id: peerIdRef.current || undefined,
    device_name: settings.deviceName || deviceName || undefined,
    public_key: publicKey || undefined,
    qr_secret: qrSecret,
  }) : null;

  return (
    <>
      {incoming && (
        <TransferAcceptDialog
          incoming={incoming}
          onRespond={handleAcceptResponse}
        />
      )}

      {isQrModalOpen && unifiedQr && (
        <div
          onClick={() => setIsQrModalOpen(false)}
          style={{
            position: "fixed",
            top: 0,
            left: 0,
            right: 0,
            bottom: 0,
            backgroundColor: "rgba(0, 0, 0, 0.75)",
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            zIndex: 9999,
            backdropFilter: "blur(8px)",
          }}
        >
          <div
            onClick={(e) => e.stopPropagation()}
            style={{
              backgroundColor: "var(--bg-card)",
              borderRadius: "20px",
              padding: "24px 28px",
              border: "1px solid var(--border-color)",
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              gap: "18px",
              boxShadow: "0 16px 40px rgba(0, 0, 0, 0.6)",
              maxWidth: "360px",
              width: "90%",
            }}
          >
            <div style={{ display: "flex", justifyContent: "space-between", width: "100%", alignItems: "center" }}>
              <span style={{ fontWeight: 600, color: "var(--text-primary)", fontSize: "16px" }}>
                Scan QR to Receive
              </span>
              <button
                onClick={() => setIsQrModalOpen(false)}
                style={{
                  background: "transparent",
                  border: "none",
                  cursor: "pointer",
                  color: "var(--text-secondary)",
                  padding: "4px",
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "center",
                }}
              >
                <X size={18} />
              </button>
            </div>
            <div
              className="receive-modal-qr-box"
              style={{
                position: "relative",
                padding: "16px",
                backgroundColor: "#ffffff",
                borderRadius: "16px",
                boxShadow: "0 6px 20px rgba(0, 0, 0, 0.25), 0 0 20px rgba(89, 178, 134, 0.15)",
              }}
            >
              <div className="qr-corner qr-corner-tl" style={{ top: "-4px", left: "-4px", borderRadius: "18px 0 0 0" }} />
              <div className="qr-corner qr-corner-tr" style={{ top: "-4px", right: "-4px", borderRadius: "0 18px 0 0" }} />
              <div className="qr-corner qr-corner-bl" style={{ bottom: "-4px", left: "-4px", borderRadius: "0 0 0 18px" }} />
              <div className="qr-corner qr-corner-br" style={{ bottom: "-4px", right: "-4px", borderRadius: "0 0 18px 0" }} />
              <QRCodeSVG
                value={unifiedQr}
                size={240}
                fgColor="#000000"
                bgColor="#ffffff"
                level="M"
                marginSize={1}
              />
            </div>
            <div style={{ fontSize: "13px", color: "var(--text-secondary)", textAlign: "center" }}>
              Code: <span style={{ fontWeight: 600, color: "var(--text-primary)", fontFamily: "monospace" }}>{roomCode}</span>
              {pin && <> • PIN: <span style={{ fontWeight: 600, color: "var(--accent-primary)" }}>{pin}</span></>}
            </div>
          </div>
        </div>
      )}

      <div className="home-container receive-container" data-phase={phase}>
        {settings.quarantinedFiles && settings.quarantinedFiles.length > 0 && (
          <div
            style={{
              margin: "0 0 16px 0",
              padding: "10px 14px",
              backgroundColor: "rgba(248, 113, 113, 0.1)",
              border: "1px solid rgba(248, 113, 113, 0.3)",
              borderRadius: "10px",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              width: "100%",
              maxWidth: "480px",
              zIndex: 10,
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>
              <ShieldAlert size={18} color="#f87171" style={{ flexShrink: 0 }} />
              <span style={{ fontSize: "12px", color: "var(--text-primary)", textAlign: "left" }}>
                <strong>Security Alert:</strong> A corrupt or rolled-back saved devices store was quarantined to prevent unauthorized rollback attacks. Saved device settings have been initialized safely.
              </span>
            </div>
            <button
              onClick={dismissQuarantineAlert}
              style={{ background: "transparent", border: "none", cursor: "pointer", color: "var(--text-secondary)", padding: "2px" }}
              title="Dismiss alert"
            >
              <X size={15} />
            </button>
          </div>
        )}

        <div className="ring-wrapper">
          <div className="segmented-ring"></div>
          <div className="core-circle"></div>
        </div>
        
        <h1 className="device-name">{settings.deviceName || deviceName || <span style={{ fontStyle: "italic", opacity: 0.6 }}>Unknown device</span>}</h1>
        <div className="device-id">
          {localIp ? <>{localIp}{port ? `:${port}` : ""}</> : <span style={{ fontStyle: "italic", opacity: 0.6 }}>Network address unavailable</span>}
          {username ? ` • ${username}` : ''}
        </div>

        <div className="receive-utilities-container">
          {phase === "succeeded" ? (
            <div
              style={{
                position: "relative",
                padding: "24px",
                backgroundColor: "var(--bg-card)",
                borderRadius: "14px",
                border: "1px solid rgba(89, 178, 134, 0.4)",
                textAlign: "center",
                boxShadow: "0 4px 16px rgba(0,0,0,0.06)",
                marginBottom: "20px",
              }}
            >
              <button
                type="button"
                onClick={handleDismissSuccess}
                style={{
                  position: "absolute",
                  top: "16px",
                  right: "16px",
                  background: "transparent",
                  border: "none",
                  cursor: "pointer",
                  color: "var(--text-secondary)",
                  padding: "4px",
                  borderRadius: "6px",
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "center",
                }}
                title="Dismiss"
              >
                <X size={18} />
              </button>
              <div style={{ display: "inline-flex", padding: "12px", borderRadius: "50%", backgroundColor: "rgba(89, 178, 134, 0.15)", marginBottom: "12px" }}>
                <CheckCircle2 size={36} color="var(--accent-primary)" />
              </div>
              <h3 style={{ fontSize: "17px", fontWeight: 700, color: "var(--text-primary)", marginBottom: "4px" }}>
                {completedSummary?.file_name || currentFile?.name || "File received successfully"}
              </h3>
              <div style={{ fontSize: "13px", color: "var(--text-secondary)", marginBottom: "20px" }}>
                {savedPath ? `Saved to ${savedPath}` : status}
              </div>

              {/* Transfer Stats Grid */}
              <div
                style={{
                  display: "grid",
                  gridTemplateColumns: "repeat(auto-fit, minmax(130px, 1fr))",
                  gap: "10px",
                  padding: "16px",
                  backgroundColor: "var(--bg-sidebar)",
                  borderRadius: "10px",
                  border: "1px solid var(--border-color)",
                  textAlign: "left",
                  marginBottom: "8px",
                }}
              >
                {(() => {
                  const peerName = completedSummary?.peer_name || activePeer?.name;
                  return (
                    <div>
                      <div style={{ fontSize: "11px", color: "var(--text-secondary)", fontWeight: 600, textTransform: "uppercase", letterSpacing: "0.5px" }}>Sender</div>
                      <div style={{ display: "flex", alignItems: "center", gap: "6px", marginTop: "2px" }}>
                        <span style={{ fontSize: "13.5px", fontWeight: 600, color: "var(--text-primary)", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                          {peerName || "Sender Device"}
                        </span>
                        {peerName && (
                          settings.savedDevices.some((d) => d.name.trim().toLowerCase() === peerName.trim().toLowerCase()) ? (
                            <span
                              style={{
                                display: "inline-flex",
                                alignItems: "center",
                                gap: "2px",
                                fontSize: "10.5px",
                                fontWeight: 600,
                                color: "var(--accent-primary)",
                                backgroundColor: "color-mix(in srgb, var(--accent-primary) 12%, transparent)",
                                padding: "1px 5px",
                                borderRadius: "4px",
                              }}
                            >
                              <ShieldCheck size={11} /> Saved
                            </span>
                          ) : (
                            <button
                              type="button"
                              onClick={() => {
                                addSavedDevice({
                                  id: Date.now().toString(),
                                  name: peerName,
                                  trustState: "trusted",
                                  addedAt: new Date().toISOString(),
                                  autoAccept: true,
                                });
                              }}
                              style={{
                                display: "inline-flex",
                                alignItems: "center",
                                gap: "3px",
                                padding: "2px 6px",
                                borderRadius: "4px",
                                border: "none",
                                backgroundColor: "color-mix(in srgb, var(--accent-primary) 15%, transparent)",
                                color: "var(--accent-primary)",
                                fontSize: "10.5px",
                                fontWeight: 600,
                                cursor: "pointer",
                              }}
                              title="Save this device for fast transfers"
                            >
                              <Plus size={11} /> Save Device
                            </button>
                          )
                        )}
                      </div>
                    </div>
                  );
                })()}
                <div>
                  <div style={{ fontSize: "11px", color: "var(--text-secondary)", fontWeight: 600, textTransform: "uppercase", letterSpacing: "0.5px" }}>Total Size</div>
                  <div style={{ fontSize: "13.5px", fontWeight: 600, color: "var(--text-primary)", marginTop: "2px" }}>
                    {formatBytes(completedSummary?.total_bytes ?? currentFile?.totalBytes ?? 0)}
                  </div>
                </div>
                <div>
                  <div style={{ fontSize: "11px", color: "var(--text-secondary)", fontWeight: 600, textTransform: "uppercase", letterSpacing: "0.5px" }}>Duration</div>
                  <div style={{ fontSize: "13.5px", fontWeight: 600, color: "var(--text-primary)", marginTop: "2px" }}>
                    {completedSummary?.elapsed_ms ? formatDuration(completedSummary.elapsed_ms) : "< 1s"}
                  </div>
                </div>
                <div>
                  <div style={{ fontSize: "11px", color: "var(--text-secondary)", fontWeight: 600, textTransform: "uppercase", letterSpacing: "0.5px" }}>Avg Speed</div>
                  <div style={{ fontSize: "13.5px", fontWeight: 600, color: "var(--text-primary)", marginTop: "2px" }}>
                    {completedSummary && completedSummary.elapsed_ms > 0
                      ? `${formatBytes(Math.round(completedSummary.total_bytes / (completedSummary.elapsed_ms / 1000)))}/s`
                      : speedText || "-"}
                  </div>
                </div>
                <div>
                  <div style={{ fontSize: "11px", color: "var(--text-secondary)", fontWeight: 600, textTransform: "uppercase", letterSpacing: "0.5px" }}>Mode</div>
                  <div style={{ fontSize: "13.5px", fontWeight: 600, color: "var(--text-primary)", marginTop: "2px" }}>
                    {completedSummary?.mode === "Relay" ? "Internet (Relayed)" : completedSummary?.mode === "Direct" ? "Internet (Direct P2P)" : "Local Wi-Fi"}
                  </div>
                </div>
              </div>
            </div>
          ) : phase === "transferring" ? (
            <div
              style={{
                display: "flex",
                flexDirection: "column",
                alignItems: "center",
                padding: "32px 24px",
                backgroundColor: "var(--bg-card)",
                borderRadius: "16px",
                border: "1px solid var(--border-color)",
                maxWidth: "480px",
                margin: "0 auto 20px",
                width: "100%",
                boxShadow: "0 4px 20px rgba(0, 0, 0, 0.08)",
                textAlign: "center",
              }}
            >
              <div
                style={{
                  width: "56px",
                  height: "56px",
                  borderRadius: "14px",
                  backgroundColor: "color-mix(in srgb, var(--accent-primary) 12%, transparent)",
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "center",
                  marginBottom: "16px",
                  color: "var(--accent-primary)",
                }}
              >
                <FileIcon size={28} />
              </div>

              <div style={{ fontSize: "17px", fontWeight: 700, color: "var(--text-primary)", marginBottom: "4px" }}>
                Receiving {currentFile?.name ? `${currentFile.name}...` : "file..."}
              </div>

              <div style={{ fontSize: "13px", color: "var(--text-secondary)", marginBottom: "12px" }}>
                {activePeer?.name ? `From ${activePeer.name}` : "Incoming transfer"}
              </div>

              {selectedPathBadge && (
                <TransferRouteBadge route={selectedPathBadge} style={{ marginBottom: "16px" }} />
              )}

              {/* Progress Bar & Details */}
              {progress ? (
                <div style={{ width: "100%", marginTop: "8px" }}>
                  <div style={{ width: "100%", backgroundColor: "var(--bg-sidebar)", height: "8px", borderRadius: "4px", overflow: "hidden" }}>
                    <div
                      style={{
                        width: `${progressPercent(progress.transferred, progress.total)}%`,
                        backgroundColor: "var(--accent-primary)",
                        height: "100%",
                        transition: "width 0.15s ease",
                      }}
                    />
                  </div>
                  <div style={{ display: "flex", justifyContent: "space-between", marginTop: "10px", fontSize: "12px", color: "var(--text-secondary)" }}>
                    <span>
                      {Math.round(progressPercent(progress.transferred, progress.total))}% • {formatBytes(progress.transferred)} / {formatBytes(progress.total)}
                    </span>
                    {speedText && <span>{speedText}{etaText ? ` • ${etaText}` : ""}</span>}
                  </div>
                </div>
              ) : (
                <div style={{ fontSize: "13px", color: "var(--text-secondary)", marginTop: "8px" }}>
                  {status}
                </div>
              )}

              <div style={{ marginTop: "24px" }}>
                <button
                  type="button"
                  className="receive-end-session-btn"
                  onClick={handleCancelTransfer}
                  style={{
                    backgroundColor: "transparent",
                    color: "var(--text-secondary)",
                    border: "1px solid var(--border-color)",
                    padding: "7px 18px",
                    borderRadius: "8px",
                    cursor: "pointer",
                    fontSize: "12.5px",
                    fontWeight: 600,
                  }}
                >
                  Cancel Transfer
                </button>
              </div>
            </div>
          ) : isFailed || phase === "cancelled" ? (
            <div
              style={{
                display: "flex",
                flexDirection: "column",
                alignItems: "center",
                padding: "32px 24px",
                backgroundColor: "var(--bg-card)",
                borderRadius: "16px",
                border: "1px solid var(--border-color)",
                maxWidth: "480px",
                margin: "0 auto 20px",
                width: "100%",
                boxShadow: "0 4px 20px rgba(0, 0, 0, 0.08)",
                textAlign: "center",
              }}
            >
              <div
                style={{
                  width: "56px",
                  height: "56px",
                  borderRadius: "16px",
                  backgroundColor: phase === "cancelled" ? "rgba(148, 163, 184, 0.12)" : "rgba(248, 113, 113, 0.12)",
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "center",
                  marginBottom: "16px",
                  color: phase === "cancelled" ? "var(--text-secondary)" : "#f87171",
                  border: `1px solid ${phase === "cancelled" ? "rgba(148, 163, 184, 0.25)" : "rgba(248, 113, 113, 0.25)"}`,
                }}
              >
                {phase === "cancelled" ? (
                  <X size={26} strokeWidth={2.2} />
                ) : (
                  <AlertCircle size={26} strokeWidth={2.2} />
                )}
              </div>
              <h3 style={{ fontSize: "17px", fontWeight: 700, color: "var(--text-primary)", marginBottom: "4px" }}>
                {phase === "cancelled" ? "Transfer Cancelled" : "Transfer Interrupted"}
              </h3>
              <div style={{ fontSize: "13px", color: "var(--text-secondary)", marginBottom: "22px", maxWidth: "360px", lineHeight: 1.5 }}>
                {status}
              </div>
              <button
                type="button"
                onClick={handleDismissSuccess}
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: "8px",
                  padding: "10px 24px",
                  borderRadius: "8px",
                  backgroundColor: "var(--accent-primary)",
                  color: "white",
                  border: "none",
                  fontWeight: 600,
                  fontSize: "13.5px",
                  cursor: "pointer",
                  boxShadow: "0 2px 8px rgba(89, 178, 134, 0.25)",
                }}
              >
                <RefreshCw size={15} /> Start Over
              </button>
            </div>
          ) : (
            <>
              <div className="receive-page-header">
                <h2 className="receive-page-title">Share the code</h2>
                <p className="receive-page-subtitle">Scan the QR or share the code with the sender to continue.</p>
              </div>

              <div className="receive-hero-grid">
                {/* Left Column: QR Code Card */}
                <div
                  className="receive-qr-card"
                  onClick={() => setIsQrModalOpen(true)}
                  title="Click to view full-size QR code"
                >
                  {/* Viewfinder corner brackets */}
                  <div className="qr-corner qr-corner-tl" />
                  <div className="qr-corner qr-corner-tr" />
                  <div className="qr-corner qr-corner-bl" />
                  <div className="qr-corner qr-corner-br" />

                  <div className="qr-svg-wrapper">
                    {unifiedQr ? (
                      <QRCodeSVG
                        value={unifiedQr}
                        size={228}
                        fgColor="#000000"
                        bgColor="#ffffff"
                        level="M"
                        marginSize={0}
                      />
                    ) : (
                      <div style={{ display: "flex", flexDirection: "column", alignItems: "center", justifyContent: "center", color: "#64748b", height: 228 }}>
                        <Radio size={36} />
                        <span style={{ fontSize: "12px", marginTop: "8px" }}>Generating code...</span>
                      </div>
                    )}
                  </div>
                </div>

                <div className="receive-hero-details">
                  {/* Status Row */}
                  <div className="receive-status-row">
                    <div className="receive-status-text">
                      <div className="receive-status-headline">
                        {phase === "connecting"
                          ? "Connecting to device..."
                          : "Waiting for the sender to join..."}
                      </div>
                      <div className="receive-status-subline">
                        {status}
                      </div>
                    </div>
                  </div>

                  <div className="receive-code-section">
                    <div className="receive-code-label">Room Code</div>
                    <div className="receive-code-bar">
                      <div className="receive-code-content">
                        <div className="receive-code-string" title={roomCode || "Generating code..."}>
                          {roomCode || "•••• •••• ••••"}
                        </div>
                        {pin && <span className="receive-pin-badge">PIN: {pin}</span>}
                      </div>
                      <div className="receive-code-actions">
                        <button
                          className="receive-code-btn"
                          onClick={handleCopyRoomCode}
                          title={roomCodeCopied ? "Copied!" : "Copy code"}
                          aria-label="Copy code"
                        >
                          {roomCodeCopied ? <Check size={16} color="var(--accent-primary)" /> : <Copy size={16} />}
                        </button>
                      </div>
                    </div>
                    {copyError && (
                      <div style={{ fontSize: "12px", color: "var(--accent-danger, #f87171)", marginTop: "4px" }}>
                        {copyError}
                      </div>
                    )}
                  </div>
                </div>
              </div>
            </>
          )}

          <div className="receive-footer-actions" style={{ display: "flex", gap: "10px", justifyContent: "center" }}>
            {phase === "succeeded" ? (
              <>
                {savedPath && (
                  <button
                    type="button"
                    className="receive-end-session-btn"
                    style={{ backgroundColor: "var(--bg-sidebar)", color: "var(--text-primary)" }}
                    onClick={async () => {
                      try {
                        await revealItemInDir(savedPath);
                      } catch (err) {
                        console.error("Failed to reveal folder:", err);
                      }
                    }}
                  >
                    Open Folder
                  </button>
                )}
                <button
                  type="button"
                  className="receive-end-session-btn"
                  style={{ backgroundColor: "var(--accent-primary)", color: "white", border: "none" }}
                  onClick={handleDismissSuccess}
                >
                  Receive More
                </button>
                <button
                  type="button"
                  className="receive-end-session-btn"
                  style={{ backgroundColor: "var(--bg-sidebar)", color: "var(--text-primary)" }}
                  onClick={handleDismissSuccess}
                >
                  Done
                </button>
              </>
            ) : phase === "transferring" || isFailed || phase === "cancelled" ? null : (
              <button className="receive-end-session-btn" onClick={handleEndSession}>
                Cancel
              </button>
            )}
          </div>
        </div>

        {import.meta.env.DEV && isFailed && technicalDetails && (
          <details className="technical-details" style={{ marginTop: "16px" }}>
            <summary>Technical details</summary>
            <p>{technicalDetails}</p>
          </details>
        )}
      </div>
    </>
  );
};

export default ReceivePage;
