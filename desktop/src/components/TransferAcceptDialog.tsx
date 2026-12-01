import React, { useEffect, useState } from "react";
import { ShieldCheck, ShieldAlert } from "lucide-react";
import { FileIcon } from "./icons/AppIcons";
import { formatBytes } from "../utils/format";
import { TrustBadgeLevel } from "../types/rust";

export interface IncomingTransfer {
  fileName: string;
  totalBytes: number;
  peer?: string;
  senderName?: string;
  peerPublicKey?: string;
  trustState?: TrustBadgeLevel;
  sameNameNewKey?: boolean;
}

interface Props {
  incoming: IncomingTransfer;
  onRespond: (accept: boolean) => void;
}

const APPROVAL_TIMEOUT_SECS = 180;

const TransferAcceptDialog: React.FC<Props> = ({ incoming, onRespond }) => {
  const [secondsLeft, setSecondsLeft] = useState(APPROVAL_TIMEOUT_SECS);

  useEffect(() => {
    setSecondsLeft(APPROVAL_TIMEOUT_SECS);
    const interval = setInterval(() => {
      setSecondsLeft((prev) => {
        if (prev <= 1) {
          clearInterval(interval);
          onRespond(false);
          return 0;
        }
        return prev - 1;
      });
    }, 1000);
    return () => clearInterval(interval);
  }, [incoming]);

  const trustState = incoming.trustState ?? "unverified";

  return (
    <div
      style={{
        position: "fixed",
        inset: 0,
        backgroundColor: "rgba(0, 0, 0, 0.6)",
        zIndex: 200,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <div
        style={{
          backgroundColor: "var(--bg-card)",
          border: "1px solid var(--border-color)",
          borderRadius: "12px",
          padding: "24px",
          minWidth: "340px",
          maxWidth: "440px",
          boxShadow: "0 8px 24px rgba(0,0,0,0.4)",
        }}
      >
        {/* Same Name, New Key Warning Banner */}
        {incoming.sameNameNewKey && (
          <div
            style={{
              padding: "12px 14px",
              backgroundColor: "rgba(248, 113, 113, 0.1)",
              border: "1px solid rgba(248, 113, 113, 0.35)",
              borderRadius: "8px",
              marginBottom: "16px",
              display: "flex",
              alignItems: "flex-start",
              gap: "10px",
            }}
          >
            <ShieldAlert size={20} color="var(--accent-danger, #f87171)" style={{ flexShrink: 0, marginTop: "2px" }} />
            <div>
              <div style={{ fontSize: "13px", fontWeight: 700, color: "#f87171" }}>
                Same Name, New Key Warning
              </div>
              <div style={{ fontSize: "12px", color: "var(--text-primary)", marginTop: "2px", lineHeight: "1.4" }}>
                A saved device is named <strong>"{incoming.senderName}"</strong>, but this request uses a <strong>different cryptographic key</strong>. This could be an impersonation or key replacement attempt.
              </div>
            </div>
          </div>
        )}

        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginBottom: "16px" }}>
          <div style={{ display: "flex", alignItems: "center", gap: "12px" }}>
            <FileIcon size={28} color="var(--accent-primary)" />
            <div style={{ fontSize: "16px", fontWeight: 600, color: "var(--text-primary)" }}>Incoming file</div>
          </div>

          {/* Saved Device Badge */}
          {trustState === "trusted" && (
            <span
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: "4px",
                fontSize: "11px",
                fontWeight: 600,
                color: "var(--accent-primary)",
                backgroundColor: "color-mix(in srgb, var(--accent-primary) 12%, transparent)",
                border: "1px solid color-mix(in srgb, var(--accent-primary) 30%, transparent)",
                padding: "3px 8px",
                borderRadius: "6px",
              }}
            >
              <ShieldCheck size={13} />
              Saved Device
            </span>
          )}
        </div>

        <div style={{ fontSize: "14px", fontWeight: 600, color: "var(--text-primary)", wordBreak: "break-all" }}>
          {incoming.fileName}
        </div>
        <div style={{ fontSize: "13px", color: "var(--text-secondary)", marginTop: "4px" }}>
          {formatBytes(incoming.totalBytes)}
        </div>

        {incoming.senderName ? (
          <div style={{ marginTop: "12px" }}>
            <div style={{ fontSize: "14px", fontWeight: 600, color: "var(--text-primary)" }}>
              From: {incoming.senderName}
            </div>
            {incoming.peer && (
              <div style={{ fontSize: "11px", color: "var(--text-secondary)", marginTop: "2px" }}>{incoming.peer}</div>
            )}
          </div>
        ) : incoming.peer ? (
          <div style={{ marginTop: "12px", fontSize: "13px", color: "var(--text-secondary)" }}>
            From: {incoming.peer}
          </div>
        ) : null}

        <div style={{ marginTop: "12px", fontSize: "12px", color: "var(--text-secondary)" }}>
          Auto-declines in {secondsLeft}s
        </div>

        <div style={{ display: "flex", gap: "12px", marginTop: "20px", justifyContent: "flex-end" }}>
          <button
            onClick={() => onRespond(false)}
            style={{
              padding: "10px 20px",
              borderRadius: "8px",
              border: "1px solid var(--border-color)",
              backgroundColor: "transparent",
              color: "var(--text-secondary)",
              fontWeight: 600,
              cursor: "pointer",
            }}
          >
            Decline
          </button>
          <button
            onClick={() => onRespond(true)}
            style={{
              padding: "10px 20px",
              borderRadius: "8px",
              border: "none",
              backgroundColor: "var(--accent-primary)",
              color: "white",
              fontWeight: 600,
              cursor: "pointer",
            }}
          >
            Accept
          </button>
        </div>
      </div>
    </div>
  );
};

export default TransferAcceptDialog;
