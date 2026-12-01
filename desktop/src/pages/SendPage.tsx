import React, { useState, useEffect, useRef } from "react";
import { FolderUp, X, Trash2, CheckCircle2, ArrowRight, ArrowLeft, Check, Plus, ShieldCheck, AlertCircle, RefreshCw } from "lucide-react";
import { FileIcon, FolderIcon } from "../components/icons/AppIcons";
import { TransferRouteBadge } from "../components/TransferRouteBadge";
import { open } from "@tauri-apps/plugin-dialog";
import { invoke } from "@tauri-apps/api/core";
import { listen, UnlistenFn } from "@tauri-apps/api/event";
import { PlenumEventEnvelope, SendUnifiedRequest, TransferSummary, TransferEvent, IceServer, TransferUiPhase } from "../types/rust";
import { addHistoryEntry } from "../services/history";
import { formatBytes, formatDuration, progressPercent, formatSelectedPath, formatTransferMode } from "../utils/format";
import { isStaleSession } from "../utils/session";
import { createTransferMetrics, updateTransferMetrics, TransferMetricsState } from "../utils/transferMetrics";
import { parseQrPayload } from "../utils/qrPayload";
import { useSettings } from "../context/SettingsContext";
import { getRelayServerUrl, DEFAULT_ICE_SERVERS } from "../config";

type LogEvent = { level: string; message: string };

const logToConsole = (log: LogEvent) => {
  if (log.level === "Error") {
    console.error(log.message);
  } else if (log.level === "Warn") {
    console.warn(log.message);
  } else {
    console.info(log.message);
  }
};

const STATE_LABELS: Record<string, string> = {
  Discovering: "Searching...",
  Listening: "Ready to receive files",
  Connecting: "Establishing secure connection…",
  SignalingConnected: "Establishing secure connection…",
  NegotiatingIce: "Establishing secure connection…",
  Connected: "Establishing secure connection…",
};

const friendlyState = (state: string): string => STATE_LABELS[state] ?? "Establishing secure connection…";

const SendPage: React.FC = () => {
  const { settings, addSavedDevice } = useSettings();
  const [activePathBadge, setActivePathBadge] = useState<string | null>(null);
  const [phase, setPhase] = useState<TransferUiPhase>("idle");
  const [selectedPaths, setSelectedPaths] = useState<string[]>([]);
  const [transferStatus, setTransferStatus] = useState<string>("");
  const [progress, setProgress] = useState<{ transferred: number, total: number } | null>(null);
  const [isDragging, setIsDragging] = useState(false);
  const [step, setStep] = useState<"select" | "connect" | "transfer">("select");
  const [roomCodeInput, setRoomCodeInput] = useState("");
  const [inputError, setInputError] = useState<string | null>(null);
  const [isConnecting, setIsConnecting] = useState(false);
  const [isTransferActive, setIsTransferActive] = useState(false);
  const [sendSuccess, setSendSuccess] = useState(false);
  const [speedText, setSpeedText] = useState<string | null>(null);
  const [etaText, setEtaText] = useState<string | null>(null);
  const [lastConnectedPayload, setLastConnectedPayload] = useState<any>(null);
  const [lastConnectedRoomCode, setLastConnectedRoomCode] = useState<string | null>(null);
  const [lastPeerName, setLastPeerName] = useState<string | null>(null);
  const [completedSummary, setCompletedSummary] = useState<TransferSummary | null>(null);
  const autoResetRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const metricsRef = useRef<TransferMetricsState | null>(null);
  const terminalEventRef = useRef(false);
  const activeSessionRef = useRef(0);
  const sessionFloorRef = useRef(0);

  useEffect(() => {
    let unlisten: UnlistenFn | undefined;
    let cancelled = false;

    const setupListener = async () => {
      unlisten = await listen<PlenumEventEnvelope>("plenum-event", (event) => {
        const { session_id, event: payload } = event.payload;
        // Drop events from a superseded transfer so they can't mutate this one.
        if (isStaleSession(session_id, activeSessionRef, sessionFloorRef)) return;
        if ("Transfer" in payload) {
          const trans: TransferEvent = payload.Transfer;
          if (terminalEventRef.current) {
            return;
          }
          if ("StateChanged" in trans) {
            if (trans.StateChanged.state !== "Closed") {
              setPhase("connecting");
              setTransferStatus(friendlyState(trans.StateChanged.state));
            }
          } else if ("PathSelected" in trans) {
            const label = formatSelectedPath(trans.PathSelected.path);
            setActivePathBadge(label);
            setTransferStatus(label ? `Connection: ${label}` : "Connecting to device...");
          } else if ("Started" in trans) {
            if (autoResetRef.current) clearTimeout(autoResetRef.current);
            setPhase("transferring");
            setSendSuccess(false);
            setTransferStatus(trans.Started.resumed_bytes > 0
              ? `Resuming ${trans.Started.file_name} from ${formatBytes(trans.Started.resumed_bytes)}...`
              : `Sending ${trans.Started.file_name}...`);
            metricsRef.current = createTransferMetrics(trans.Started.total_bytes, trans.Started.resumed_bytes);
            setProgress({ transferred: trans.Started.resumed_bytes, total: trans.Started.total_bytes });
            setSpeedText(null);
            setEtaText(null);
            terminalEventRef.current = false;
          } else if ("ConnectionEstablished" in trans) {
            const label = formatTransferMode(trans.ConnectionEstablished.mode);
            setActivePathBadge(label);
            setTransferStatus(label ? `Connected via ${label}` : "Connected to device");
          } else if ("AwaitingApproval" in trans) {
            setPhase("awaitingApproval");
            setTransferStatus("Waiting for receiver to accept...");
          } else if ("Resumed" in trans) {
            setPhase("transferring");
            setTransferStatus(`Resuming transfer from ${formatBytes(trans.Resumed.resumed_bytes)}...`);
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
          } else if ("Declined" in trans) {
            terminalEventRef.current = true;
            setPhase("failed");
            setTransferStatus(trans.Declined.reason === "timeout" ? "Receiver did not respond" : "Receiver declined the transfer");
            setProgress(null);
            setSpeedText(null);
            setEtaText(null);
            metricsRef.current = null;
            if (autoResetRef.current) clearTimeout(autoResetRef.current);
          } else if ("Failed" in trans) {
            terminalEventRef.current = true;
            setPhase("failed");
            setTransferStatus(trans.Failed.message);
            setProgress(null);
            setSpeedText(null);
            setEtaText(null);
            metricsRef.current = null;
          } else if ("Cancelled" in trans) {
            terminalEventRef.current = true;
            setPhase("cancelled");
            setTransferStatus("Transfer cancelled\nThe partial file can be resumed later.");
            setProgress(null);
            setSpeedText(null);
            setEtaText(null);
            metricsRef.current = null;
            if (autoResetRef.current) clearTimeout(autoResetRef.current);
          } else if ("Packaging" in trans) {
            const pkg = trans.Packaging;
            setTransferStatus(`Packaging files (${pkg.current_item}/${pkg.total_items}): ${pkg.current_name}`);
          } else if ("Completed" in trans) {
            terminalEventRef.current = true;
            setPhase("succeeded");
            const summary: TransferSummary = trans.Completed;
            setActivePathBadge(formatTransferMode(summary.mode));
            setCompletedSummary(summary);
            const peerLabel = summary.peer_name ?? summary.peer ?? "device";
            setLastPeerName(peerLabel);
            const resumedBytes = summary.resumed_bytes ?? 0;
            const sessionBytes = Math.max(0, summary.total_bytes - resumedBytes);
            addHistoryEntry({
              direction: "send",
              fileName: summary.file_name,
              size: summary.total_bytes,
              resumedBytes,
              sessionBytes,
              peerName: peerLabel,
              durationMs: summary.elapsed_ms,
              mode: summary.mode,
              timestamp: new Date().toISOString(),
            });
            setSendSuccess(true);
            setTransferStatus(
              summary.elapsed_ms != null
                ? (resumedBytes > 0
                    ? `Sent to ${peerLabel} in ${formatDuration(summary.elapsed_ms)} (Resumed from ${formatBytes(resumedBytes)})`
                    : `Sent to ${peerLabel} in ${formatDuration(summary.elapsed_ms)}`)
                : `Sent ${summary.file_name} successfully!`
            );
            setProgress(null);
            setSpeedText(null);
            setEtaText(null);
            metricsRef.current = null;
            if (autoResetRef.current) {
              clearTimeout(autoResetRef.current);
              autoResetRef.current = null;
            }
          }
        } else if ("Log" in payload) {
          if (!terminalEventRef.current) {
            logToConsole(payload.Log);
          }
        }
      });

      const unlistenDrop = await listen<{ paths: string[] }>('tauri://drag-drop', (event) => {
        if (event.payload.paths && event.payload.paths.length > 0) {
          setSelectedPaths((prev) => Array.from(new Set([...prev, ...event.payload.paths])));
        }
        setIsDragging(false);
      });

      const unlistenDragEnter = await listen('tauri://drag-enter', () => setIsDragging(true));
      const unlistenDragLeave = await listen('tauri://drag-leave', () => setIsDragging(false));

      return () => {
        if (unlisten) unlisten();
        unlistenDrop();
        unlistenDragEnter();
        unlistenDragLeave();
      };
    };

    let cleanupFn: (() => void) | undefined;
    setupListener().then(cleanup => {
      if (cancelled) cleanup();
      else cleanupFn = cleanup;
    });

    return () => {
      cancelled = true;
      if (cleanupFn) cleanupFn();
      if (autoResetRef.current) clearTimeout(autoResetRef.current);
    };
  }, []);

  const handleRoomCodeConnect = async (overridePayload?: any) => {
    if (selectedPaths.length === 0) {
      setStep("select");
      return;
    }
    const isEvent = overridePayload && typeof overridePayload === "object" && ("nativeEvent" in overridePayload || "preventDefault" in overridePayload);
    const validOverride = (!isEvent && overridePayload && typeof overridePayload === "object" && ("room_code" in overridePayload || "roomCode" in overridePayload))
      ? overridePayload
      : undefined;

    const rawVal = roomCodeInput.trim();
    if (!validOverride && rawVal === "") {
      setInputError("Please enter a room code or paste a Plenum link");
      return;
    }

    const inputVal = (rawVal.toLowerCase().startsWith("plenum://") || rawVal.toLowerCase().startsWith("http"))
      ? rawVal
      : rawVal.toUpperCase();

    const parsed = validOverride
      ? { type: "unified", code: (validOverride.room_code || lastConnectedRoomCode || "").toUpperCase(), payload: validOverride }
      : parseQrPayload(inputVal);

    if (!parsed || (parsed.type !== "unified" && parsed.type !== "room")) {
      setInputError("Invalid code or link format. Please enter a 9-character code or a valid Plenum URL.");
      return;
    }

    if (isConnecting || isTransferActive) return;

    setInputError(null);
    setStep("transfer");
    setTransferStatus("Connecting to receiver…");
    terminalEventRef.current = false;
    setPhase("connecting");
    setIsConnecting(true);
    setIsTransferActive(true);

    try {
      const myPeerId = await invoke<string>("generate_peer_id_command");
      const activeRelayUrl = getRelayServerUrl(settings.relayServerUrl);
      const iceServers: IceServer[] = [...DEFAULT_ICE_SERVERS];
      const turn = await invoke<IceServer | null>("fetch_turn_credentials_command", {
        relayServerUrl: activeRelayUrl,
        peerId: myPeerId,
      });
      if (turn) iceServers.push(turn);

      const targetCode = parsed.code.toUpperCase();
      const payload = validOverride ?? (
        (lastConnectedPayload && targetCode === lastConnectedRoomCode?.toUpperCase())
          ? lastConnectedPayload
          : (parsed.payload ?? {
              version: 1,
              room_code: targetCode,
              lan_ips: [],
              port: 0,
            })
      );

      setLastConnectedPayload(payload);
      setLastConnectedRoomCode(targetCode);

      setTransferStatus("Connecting via fastest path (Local Wi-Fi or Internet)…");
      const req: SendUnifiedRequest = {
        file_path: selectedPaths[0] || "",
        file_paths: selectedPaths,
        payload,
        relay_server_url: activeRelayUrl,
        my_peer_id: myPeerId,
        ice_servers: iceServers,
        connect_timeout_secs: 30,
        device_name: settings.deviceName || undefined,
        permissions: { local_network: true, file_system_read: true, file_system_write: true, background_transfer: false },
        options: { chunk_size: 32768, window_size: 128, timeout_ticks: 1000 }
      };
      const result = await invoke<TransferSummary>("send_file_unified_command", { request: req });
      console.log("Unified send completed:", result);
      if (result) {
        setCompletedSummary(result);
        setSendSuccess(true);
        setPhase("succeeded");
      }
    } catch (err) {
      console.error("Send error:", err);
      if (!terminalEventRef.current) {
        terminalEventRef.current = true;
        setPhase("failed");
        setTransferStatus(err instanceof Error ? err.message : "Error: " + err);
      }
      setProgress(null);
    } finally {
      setIsConnecting(false);
      setIsTransferActive(false);
    }
  };

  const handleQuickResend = () => {
    if (lastConnectedPayload) {
      handleRoomCodeConnect(lastConnectedPayload);
    }
  };

  const handleCancelTransfer = async () => {
    if (phase === "cancelling" || terminalEventRef.current) return;
    setPhase("cancelling");
    setTransferStatus("Cancelling transfer...");
    try {
      await invoke("cancel_session_command", { sessionId: activeSessionRef.current });
    } catch (err) {
      console.error("Cancel failed:", err);
    }
  };

  const handleSelectFiles = async () => {
    try {
      const selected = await open({ multiple: true, directory: false });
      if (selected) {
        const paths = Array.isArray(selected) ? selected : [selected];
        setSelectedPaths((prev) => Array.from(new Set([...prev, ...paths])));
      }
    } catch (err) {
      console.error(err);
    }
  };

  const handleSelectFolder = async () => {
    try {
      const selected = await open({ multiple: false, directory: true });
      if (selected && typeof selected === "string") {
        setSelectedPaths((prev) => Array.from(new Set([...prev, selected])));
      }
    } catch (err) {
      console.error(err);
    }
  };

  const handleRemovePath = (pathToRemove: string, e?: React.MouseEvent) => {
    e?.stopPropagation();
    setSelectedPaths((prev) => {
      const remaining = prev.filter((p) => p !== pathToRemove);
      if (remaining.length === 0 && step === "connect") {
        setStep("select");
      }
      return remaining;
    });
  };

  const handleClearPaths = (e?: React.MouseEvent) => {
    e?.stopPropagation();
    setSelectedPaths([]);
    if (step === "connect") {
      setStep("select");
    }
  };

  const handleSendMore = () => {
    if (autoResetRef.current) {
      clearTimeout(autoResetRef.current);
      autoResetRef.current = null;
    }
    setStep("select");
    setPhase("idle");
    setSendSuccess(false);
    setTransferStatus("");
    setSelectedPaths([]);
    setActivePathBadge(null);
    setProgress(null);
    setSpeedText(null);
    setEtaText(null);
    setIsConnecting(false);
    setIsTransferActive(false);
    metricsRef.current = null;
    terminalEventRef.current = false;
    setCompletedSummary(null);
    if (lastConnectedRoomCode) {
      setRoomCodeInput(lastConnectedRoomCode);
    }
  };

  const handleResetToSendMain = () => {
    if (autoResetRef.current) {
      clearTimeout(autoResetRef.current);
      autoResetRef.current = null;
    }
    setStep("select");
    setPhase("idle");
    setSendSuccess(false);
    setTransferStatus("");
    setSelectedPaths([]);
    setActivePathBadge(null);
    setProgress(null);
    setSpeedText(null);
    setEtaText(null);
    setRoomCodeInput("");
    setInputError(null);
    setIsConnecting(false);
    setIsTransferActive(false);
    metricsRef.current = null;
    terminalEventRef.current = false;
    setLastConnectedPayload(null);
    setLastConnectedRoomCode(null);
    setLastPeerName(null);
    setCompletedSummary(null);
  };

  const isSuccess = phase === "succeeded" || sendSuccess;
  const isFailed = phase === "failed" || phase === "cancelled";
  const isInFlight = (phase === "connecting" || phase === "awaitingApproval" || phase === "transferring" || phase === "cancelling" || isTransferActive || isConnecting) && !isSuccess;

  return (
    <div className="send-container" data-phase={phase}>
      {/* Drag overlay */}
      {isDragging && step !== "transfer" && (
        <div style={{
          position: "absolute",
          top: 0, left: 0, right: 0, bottom: 0,
          backgroundColor: "rgba(0, 0, 0, 0.75)",
          zIndex: 100,
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          borderRadius: "16px",
          border: "2px dashed var(--accent-primary)"
        }}>
          <h2 style={{ color: "var(--accent-primary)" }}>Drop files or folders here to send</h2>
        </div>
      )}

      {/* Select Files & Folders */}
      {step === "select" && (
        <>
          <div className="send-page-header">
            <h1 className="send-page-title">Send Files</h1>
            <p className="send-page-subtitle">Select the files or folders you want to send.</p>
          </div>

          <div className="card-section">
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: "12px" }}>
              <h2 className="section-title" style={{ margin: 0 }}>Files &amp; Folders</h2>
              {selectedPaths.length > 0 && (
                <div style={{ display: "flex", gap: "8px" }}>
                  <button
                    type="button"
                    onClick={handleSelectFiles}
                    disabled={isInFlight}
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: "6px",
                      padding: "4px 10px",
                      borderRadius: "6px",
                      border: "1px solid var(--border-color)",
                      backgroundColor: "var(--bg-sidebar)",
                      color: "var(--text-primary)",
                      fontSize: "12px",
                      cursor: isInFlight ? "default" : "pointer",
                    }}
                  >
                    <FileIcon size={14} color="currentColor" /> Add Files
                  </button>
                  <button
                    type="button"
                    onClick={handleSelectFolder}
                    disabled={isInFlight}
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: "6px",
                      padding: "4px 10px",
                      borderRadius: "6px",
                      border: "1px solid var(--border-color)",
                      backgroundColor: "var(--bg-sidebar)",
                      color: "var(--text-primary)",
                      fontSize: "12px",
                      cursor: isInFlight ? "default" : "pointer",
                    }}
                  >
                    <FolderIcon size={14} color="currentColor" /> Add Folder
                  </button>
                  <button
                    type="button"
                    onClick={handleClearPaths}
                    disabled={isInFlight}
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: "4px",
                      padding: "4px 8px",
                      borderRadius: "6px",
                      border: "none",
                      backgroundColor: "transparent",
                      color: "var(--text-secondary)",
                      fontSize: "12px",
                      cursor: isInFlight ? "default" : "pointer",
                    }}
                    title="Clear all"
                  >
                    <Trash2 size={14} />
                  </button>
                </div>
              )}
            </div>

            {selectedPaths.length === 0 ? (
              <div className="send-dropzone-card">
                <div style={{ color: "var(--accent-primary)", opacity: 0.9 }}>
                  <FolderUp size={44} strokeWidth={1.8} />
                </div>
                <div>
                  <div style={{ fontWeight: 600, color: "var(--text-primary)", fontSize: "16px" }}>
                    Select files or folders to send
                  </div>
                  <div style={{ fontSize: "13.5px", color: "var(--text-secondary)", marginTop: "4px" }}>
                    or drag &amp; drop them anywhere into this window
                  </div>
                </div>
                <div style={{ display: "flex", gap: "12px", marginTop: "8px" }}>
                  <button
                    type="button"
                    onClick={handleSelectFiles}
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: "7px",
                      padding: "10px 20px",
                      borderRadius: "8px",
                      backgroundColor: "var(--accent-primary)",
                      color: "white",
                      border: "none",
                      fontWeight: 600,
                      fontSize: "14px",
                      cursor: "pointer",
                    }}
                  >
                    <FileIcon size={16} color="currentColor" /> Select Files
                  </button>
                  <button
                    type="button"
                    onClick={handleSelectFolder}
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: "7px",
                      padding: "10px 20px",
                      borderRadius: "8px",
                      backgroundColor: "var(--bg-sidebar)",
                      border: "1px solid var(--border-color)",
                      color: "var(--text-primary)",
                      fontWeight: 600,
                      fontSize: "14px",
                      cursor: "pointer",
                    }}
                  >
                    <FolderIcon size={16} color="currentColor" /> Select Folder
                  </button>
                </div>
              </div>
            ) : (
              <div
                style={{
                  backgroundColor: "var(--bg-card)",
                  border: "1px solid var(--border-color)",
                  borderRadius: "12px",
                  overflow: "hidden",
                }}
              >
                <div
                  style={{
                    display: "flex",
                    justifyContent: "space-between",
                    alignItems: "center",
                    padding: "10px 14px",
                    backgroundColor: "var(--bg-sidebar)",
                    borderBottom: "1px solid var(--border-color)",
                    fontSize: "13px",
                    fontWeight: 600,
                    color: "var(--text-primary)",
                  }}
                >
                  <span>
                    {selectedPaths.length} {selectedPaths.length === 1 ? "item" : "items"} selected
                  </span>
                </div>
                <div style={{ maxHeight: "220px", overflowY: "auto", padding: "8px" }}>
                  {selectedPaths.map((itemPath) => {
                    const baseName = itemPath.split(/[/\\]/).pop() || itemPath;
                    const isFolderLike = !baseName.includes(".");
                    return (
                      <div
                        key={itemPath}
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          padding: "8px 10px",
                          borderRadius: "8px",
                          backgroundColor: "var(--bg-sidebar)",
                          marginBottom: "5px",
                          fontSize: "13.5px",
                        }}
                      >
                        <div style={{ display: "flex", alignItems: "center", gap: "10px", overflow: "hidden" }}>
                          {isFolderLike ? (
                            <FolderIcon size={18} color="var(--accent-primary)" style={{ flexShrink: 0 }} />
                          ) : (
                            <FileIcon size={18} color="var(--accent-primary)" style={{ flexShrink: 0 }} />
                          )}
                          <span
                            style={{
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                              color: "var(--text-primary)",
                              fontWeight: 500,
                            }}
                            title={itemPath}
                          >
                            {baseName}
                          </span>
                        </div>
                        <button
                          type="button"
                          onClick={(e) => handleRemovePath(itemPath, e)}
                          style={{
                            background: "none",
                            border: "none",
                            color: "var(--text-secondary)",
                            cursor: "pointer",
                            padding: "4px",
                            display: "flex",
                            alignItems: "center",
                            borderRadius: "4px",
                          }}
                          title="Remove"
                        >
                          <X size={15} />
                        </button>
                      </div>
                    );
                  })}
                </div>
              </div>
            )}

            {selectedPaths.length > 0 && (
              <div className="send-proceed-bar" style={{ display: "flex", gap: "10px", justifyContent: "flex-end", flexWrap: "wrap" }}>
                {lastConnectedPayload && (
                  <button
                    type="button"
                    onClick={handleQuickResend}
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: "6px",
                      padding: "10px 20px",
                      borderRadius: "8px",
                      backgroundColor: "var(--accent-primary)",
                      color: "white",
                      border: "none",
                      fontWeight: 600,
                      fontSize: "13.5px",
                      cursor: "pointer",
                    }}
                  >
                    <span>Send to {lastPeerName || lastConnectedRoomCode}</span>
                    <ArrowRight size={16} />
                  </button>
                )}
                <button
                  type="button"
                  className="send-proceed-btn"
                  onClick={() => setStep("connect")}
                  style={lastConnectedPayload ? {
                    backgroundColor: "var(--bg-sidebar)",
                    color: "var(--text-primary)",
                    border: "1px solid var(--border-color)",
                  } : undefined}
                >
                  <span>{lastConnectedPayload ? "Change Receiver" : "Proceed to Connect"}</span>
                  <ArrowRight size={16} />
                </button>
              </div>
            )}
          </div>
        </>
      )}

      {/* Enter Receiver Code & Connect */}
      {step === "connect" && (
        <>
          <button
            type="button"
            className="send-back-btn"
            onClick={() => {
              setStep("select");
              setInputError(null);
            }}
          >
            <ArrowLeft size={16} />
            <span>Back to file selection</span>
          </button>

          <div className="send-page-header">
            <h1 className="send-page-title">Connect to Receiver</h1>
            <p className="send-page-subtitle">Enter the 9-character code or link from the receiving device.</p>
          </div>

          <div className="send-selection-summary">
            <div className="send-selection-info">
              <FolderUp size={20} color="var(--accent-primary)" />
              <span>{selectedPaths.length} {selectedPaths.length === 1 ? "item" : "items"} selected</span>
            </div>
            <button
              type="button"
              className="send-change-btn"
              onClick={() => {
                setStep("select");
                setInputError(null);
              }}
            >
              Change files
            </button>
          </div>

          <div className="card-section">
            <div className="section-title">
              <span>Receiver Code</span>
            </div>
            <div style={{ display: "flex", gap: "12px", alignItems: "center" }}>
              <input
                type="text"
                className="send-code-input"
                value={roomCodeInput}
                onChange={(e) => {
                  setInputError(null);
                  const val = e.target.value;
                  if (val.trim().toLowerCase().startsWith("plenum://") || val.trim().toLowerCase().startsWith("http")) {
                    setRoomCodeInput(val);
                  } else {
                    setRoomCodeInput(val.toUpperCase());
                  }
                }}
                placeholder="enter the room code"
                style={{
                  flex: 1,
                  padding: "12px 16px",
                  borderRadius: "10px",
                  border: inputError ? "1px solid var(--accent-danger, #f87171)" : "1px solid var(--border-color)",
                  backgroundColor: "var(--bg-sidebar)",
                  color: "var(--text-primary)",
                  outline: "none",
                  fontSize: "14px",
                  letterSpacing: roomCodeInput
                    ? (roomCodeInput.trim().toLowerCase().startsWith("plenum://") ? "0.5px" : "1.8px")
                    : "normal",
                  textTransform: roomCodeInput
                    ? (roomCodeInput.trim().toLowerCase().startsWith("plenum://") ? "none" : "uppercase")
                    : "none",
                }}
                onKeyDown={(e) => { if (e.key === "Enter") handleRoomCodeConnect(); }}
                autoFocus
              />
              <button
                type="button"
                onClick={() => handleRoomCodeConnect()}
                disabled={isConnecting || isTransferActive || !roomCodeInput.trim()}
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: "8px",
                  padding: "12px 24px",
                  borderRadius: "10px",
                  border: "none",
                  backgroundColor: "var(--accent-primary)",
                  color: "white",
                  fontWeight: 650,
                  fontSize: "14px",
                  cursor: (isConnecting || isTransferActive || !roomCodeInput.trim()) ? "default" : "pointer",
                  opacity: (isConnecting || isTransferActive || !roomCodeInput.trim()) ? 0.6 : 1,
                }}
              >
                <span>Connect</span>
                <ArrowRight size={16} />
              </button>
            </div>
            {inputError && (
              <div style={{ color: "var(--accent-danger, #f87171)", fontSize: "12.5px", marginTop: "8px", fontWeight: 500 }}>
                {inputError}
              </div>
            )}
          </div>
        </>
      )}

      {/* Transfer status */}
      {step === "transfer" && (
        <>
          <div className="send-page-header">
            <h1 className="send-page-title">
              {isSuccess ? "Transfer Complete" : isFailed ? "Transfer Interrupted" : "Transferring Files"}
            </h1>
            <p className="send-page-subtitle">
              {isSuccess
                ? "Files have been sent successfully."
                : isFailed
                ? "The transfer was stopped or interrupted."
                : "Connecting via fastest path and sending data blocks..."}
            </p>
          </div>

          <div
            style={{
              padding: "24px",
              backgroundColor: "var(--bg-card)",
              borderRadius: "12px",
              textAlign: "center",
              border: isSuccess ? "1px solid rgba(89, 178, 134, 0.4)" : "1px solid var(--border-color)",
            }}
          >
            {activePathBadge && (
              <TransferRouteBadge route={activePathBadge} style={{ marginBottom: "16px" }} />
            )}

            {isSuccess ? (
              <div>
                <div style={{ display: "inline-flex", padding: "12px", borderRadius: "50%", backgroundColor: "rgba(89, 178, 134, 0.15)", marginBottom: "12px" }}>
                  <CheckCircle2 size={36} color="var(--accent-primary)" />
                </div>
                <h3 style={{ fontSize: "17px", fontWeight: 700, color: "var(--text-primary)", marginBottom: "4px" }}>
                  {completedSummary?.file_name || (selectedPaths.length > 1 ? `${selectedPaths.length} items sent` : selectedPaths[0]?.split(/[/\\]/).pop() || "Files sent")}
                </h3>
                <div style={{ fontSize: "13px", color: "var(--text-secondary)", marginBottom: "20px" }}>
                  {transferStatus}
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
                    marginBottom: "24px",
                  }}
                >
                  {(() => {
                    const peerName = completedSummary?.peer_name || lastPeerName;
                    return (
                      <div>
                        <div style={{ fontSize: "11px", color: "var(--text-secondary)", fontWeight: 600, textTransform: "uppercase", letterSpacing: "0.5px" }}>Recipient</div>
                        <div style={{ display: "flex", alignItems: "center", gap: "6px", marginTop: "2px" }}>
                          <span style={{ fontSize: "13.5px", fontWeight: 600, color: "var(--text-primary)", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                            {peerName || "Receiver"}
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
                      {formatBytes(completedSummary?.total_bytes ?? progress?.total ?? 0)}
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

                {/* Buttons for sending more and done (sending more still needs some fixes)*/}
                <div style={{ display: "flex", gap: "12px", justifyContent: "center" }}>
                  <button
                    type="button"
                    onClick={handleSendMore}
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: "7px",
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
                    <Plus size={16} /> Send More
                  </button>
                  <button
                    type="button"
                    onClick={handleResetToSendMain}
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: "7px",
                      padding: "10px 24px",
                      borderRadius: "8px",
                      border: "1px solid var(--border-color)",
                      backgroundColor: "var(--bg-sidebar)",
                      color: "var(--text-primary)",
                      fontWeight: 600,
                      fontSize: "13.5px",
                      cursor: "pointer",
                    }}
                  >
                    <Check size={16} /> Done
                  </button>
                </div>
              </div>
            ) : isFailed ? (
              <div>
                <div
                  style={{
                    width: "56px",
                    height: "56px",
                    borderRadius: "16px",
                    backgroundColor: phase === "cancelled" ? "rgba(148, 163, 184, 0.12)" : "rgba(248, 113, 113, 0.12)",
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "center",
                    margin: "0 auto 16px",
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
                <div style={{ fontSize: "13px", color: "var(--text-secondary)", marginBottom: "22px", maxWidth: "360px", margin: "0 auto 22px", lineHeight: 1.5 }}>
                  {transferStatus || (phase === "cancelled" ? "Transfer was cancelled." : "Could not complete transfer.")}
                </div>
                <div style={{ display: "flex", gap: "10px", justifyContent: "center" }}>
                  <button
                    type="button"
                    onClick={() => {
                      setPhase("idle");
                      setStep("connect");
                    }}
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: "7px",
                      padding: "10px 22px",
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
                    <RefreshCw size={15} /> Try Again
                  </button>
                  <button
                    type="button"
                    onClick={handleResetToSendMain}
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: "7px",
                      padding: "10px 20px",
                      borderRadius: "8px",
                      border: "1px solid var(--border-color)",
                      backgroundColor: "var(--bg-sidebar)",
                      color: "var(--text-primary)",
                      fontSize: "13.5px",
                      fontWeight: 600,
                      cursor: "pointer",
                    }}
                  >
                    Select Different Files
                  </button>
                </div>
              </div>
            ) : (
              <>
                <div
                  style={{
                    width: "56px",
                    height: "56px",
                    borderRadius: "14px",
                    backgroundColor: "color-mix(in srgb, var(--accent-primary) 12%, transparent)",
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "center",
                    margin: "0 auto 14px",
                    color: "var(--accent-primary)",
                  }}
                >
                  <FileIcon size={28} />
                </div>
                <div style={{ fontSize: "17px", fontWeight: 700, color: "var(--text-primary)", marginBottom: "4px" }}>
                  Sending {selectedPaths.length > 1 ? `${selectedPaths.length} items` : (selectedPaths[0]?.split(/[/\\]/).pop() || "file")}...
                </div>
                <div style={{ fontSize: "13px", color: "var(--text-secondary)", marginBottom: "12px" }}>
                  {lastPeerName ? `To ${lastPeerName}` : "Sending to peer"}
                </div>

                {progress && (
                  <div style={{ marginTop: "16px", width: "100%" }}>
                    <div style={{ width: "100%", backgroundColor: "var(--bg-sidebar)", height: "8px", borderRadius: "4px", overflow: "hidden" }}>
                      <div
                        style={{
                          width: `${progressPercent(progress.transferred, progress.total)}%`,
                          backgroundColor: "var(--accent-primary)",
                          height: "100%",
                        }}
                      />
                    </div>
                    <div style={{ display: "flex", justifyContent: "space-between", marginTop: "10px", fontSize: "12px", color: "var(--text-secondary)" }}>
                      <span>
                        {Math.round(progressPercent(progress.transferred, progress.total))}%  •  {formatBytes(progress.transferred)} / {formatBytes(progress.total)}
                      </span>
                      {speedText && <span>{speedText}{etaText ? ` • ${etaText}` : ""}</span>}
                    </div>
                  </div>
                )}

                {isInFlight && (
                  <div style={{ marginTop: "18px" }}>
                    <button
                      type="button"
                      onClick={handleCancelTransfer}
                      disabled={phase === "cancelling"}
                      style={{
                        padding: "7px 18px",
                        borderRadius: "8px",
                        border: "1px solid var(--border-color)",
                        backgroundColor: "transparent",
                        color: phase === "cancelling" ? "var(--text-secondary)" : "var(--accent-primary)",
                        fontSize: "12.5px",
                        fontWeight: 600,
                        cursor: phase === "cancelling" ? "not-allowed" : "pointer",
                        opacity: phase === "cancelling" ? 0.6 : 1,
                      }}
                    >
                      {phase === "cancelling" ? "Cancelling..." : "Cancel transfer"}
                    </button>
                  </div>
                )}
              </>
            )}
          </div>
        </>
      )}
    </div>
  );
};

export default SendPage;
