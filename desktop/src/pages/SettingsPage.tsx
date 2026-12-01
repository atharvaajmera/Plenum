import React, { useState, useEffect, useRef } from "react";
import { useNavigate } from "react-router-dom";
import {
  Pencil,
  ChevronRight,
  Trash2,
  ShieldCheck,
  ShieldAlert,
  X,
  Laptop,
  Smartphone,
  Tablet,
  FolderOpen,
  History,
  Info,
  Server,
  Route,
  UserPlus,
} from "lucide-react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { useSettings } from "../context/SettingsContext";
import { RELAY_SERVER_URL, DEFAULT_RELAY_FALLBACK_IPS } from "../config";
import { SavedDeviceDto } from "../types/rust";

const SettingsPage: React.FC = () => {
  const {
    settings,
    updateSettings,
    addSavedDevice,
    removeSavedDevice,
    updateDeviceAutoAccept,
    dismissQuarantineAlert,
  } = useSettings();
  const navigate = useNavigate();

  const themes = ["System", "Dark", "Light"];

  const [hostname, setHostname] = useState<string | null>("");
  const [renameOpen, setRenameOpen] = useState(false);
  const [nameDraft, setNameDraft] = useState("");

  const [relayModalOpen, setRelayModalOpen] = useState(false);
  const [relayDraft, setRelayDraft] = useState(settings.relayServerUrl || "");

  const [fallbackModalOpen, setFallbackModalOpen] = useState(false);
  const [fallbackIpsDraft, setFallbackIpsDraft] = useState(settings.relayFallbackIps || "");

  const [pairModalOpen, setPairModalOpen] = useState(false);
  const [newDeviceName, setNewDeviceName] = useState("");
  const [newDeviceKey, setNewDeviceKey] = useState("");
  const [newDevicePlatform, setNewDevicePlatform] = useState<"desktop" | "mobile" | "tablet">("desktop");
  const [newDeviceAutoAccept, setNewDeviceAutoAccept] = useState(true);

  const [forgetModalDevice, setForgetModalDevice] = useState<SavedDeviceDto | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const relayInputRef = useRef<HTMLInputElement>(null);
  const fallbackInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    invoke<string | null>("get_device_name").then(setHostname).catch(() => setHostname(null));
  }, []);

  useEffect(() => {
    if (renameOpen) {
      setTimeout(() => inputRef.current?.focus(), 50);
    }
  }, [renameOpen]);

  useEffect(() => {
    if (relayModalOpen) {
      setTimeout(() => relayInputRef.current?.focus(), 50);
    }
  }, [relayModalOpen]);

  useEffect(() => {
    if (fallbackModalOpen) {
      setTimeout(() => fallbackInputRef.current?.focus(), 50);
    }
  }, [fallbackModalOpen]);

  const openRename = () => {
    setNameDraft(settings.deviceName);
    setRenameOpen(true);
  };

  const saveRename = () => {
    updateSettings({ deviceName: nameDraft.trim() });
    setRenameOpen(false);
  };

  const openRelayModal = () => {
    setRelayDraft(settings.relayServerUrl || "");
    setRelayModalOpen(true);
  };

  const saveRelayUrl = () => {
    updateSettings({ relayServerUrl: relayDraft.trim() });
    setRelayModalOpen(false);
  };

  const openFallbackModal = () => {
    setFallbackIpsDraft(settings.relayFallbackIps || "");
    setFallbackModalOpen(true);
  };

  const getInvalidFallbackIps = (text: string): string[] => {
    if (!text.trim()) return [];
    const parts = text.split(/[,;\s]+/).map((s) => s.trim()).filter(Boolean);
    const invalid: string[] = [];
    for (const p of parts) {
      const v4 = p.split(".");
      const isV4 = v4.length === 4 && v4.every((oct) => /^\d+$/.test(oct) && Number(oct) >= 0 && Number(oct) <= 255);
      const isV6 = p.includes(":") && !/[^\da-fA-F:]/.test(p);
      if (!isV4 && !isV6) {
        invalid.push(p);
      }
    }
    return invalid;
  };

  const saveFallbackIps = () => {
    updateSettings({ relayFallbackIps: fallbackIpsDraft.trim() });
    setFallbackModalOpen(false);
  };

  const handlePickReceiveFolder = async () => {
    try {
      const selected = await open({ multiple: false, directory: true });
      if (selected && typeof selected === "string") {
        updateSettings({ customReceiveFolder: selected });
      }
    } catch (err) {
      console.error("Failed to select receive folder", err);
    }
  };

  const handleAddDeviceSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (!newDeviceName.trim()) return;
    const newDevice: SavedDeviceDto = {
      id: "dev_" + Math.random().toString(36).substring(2, 10),
      name: newDeviceName.trim(),
      platform: newDevicePlatform,
      publicKey: newDeviceKey.trim() || undefined,
      trustState: "trusted",
      addedAt: new Date().toISOString(),
      autoAccept: newDeviceAutoAccept,
    };
    addSavedDevice(newDevice);
    setNewDeviceName("");
    setNewDeviceKey("");
    setNewDevicePlatform("desktop");
    setNewDeviceAutoAccept(true);
    setPairModalOpen(false);
  };

  const Toggle = ({ on, onClick }: { on: boolean; onClick: () => void }) => (
    <div className={`toggle ${on ? "on" : ""}`} onClick={onClick}>
      <div className="toggle-knob"></div>
    </div>
  );

  const renderDeviceIcon = (platform?: "desktop" | "mobile" | "tablet") => {
    switch (platform) {
      case "mobile":
        return <Smartphone size={16} color="var(--accent-primary)" />;
      case "tablet":
        return <Tablet size={16} color="var(--accent-primary)" />;
      case "desktop":
      default:
        return <Laptop size={16} color="var(--accent-primary)" />;
    }
  };

  const displayName = settings.deviceName || hostname || "Unknown device";

  return (
    <div className="settings-container">
      <h1 className="settings-title">Settings</h1>

      {/* Quarantine Alert Banner */}
      {settings.quarantinedFiles && settings.quarantinedFiles.length > 0 && (
        <div
          style={{
            backgroundColor: "rgba(248, 113, 113, 0.1)",
            border: "1px solid rgba(248, 113, 113, 0.3)",
            borderRadius: "10px",
            padding: "12px 14px",
            marginBottom: "20px",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: "12px",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: "10px" }}>
            <ShieldAlert size={20} color="#f87171" style={{ flexShrink: 0 }} />
            <div style={{ fontSize: "12.5px", color: "var(--text-primary)" }}>
              <strong>Security Alert:</strong> A corrupted or rolled-back saved devices store file was detected and quarantined ({settings.quarantinedFiles.join(", ")}). Saved device settings have been initialized safely.
            </div>
          </div>
          <button
            onClick={dismissQuarantineAlert}
            style={{
              background: "none",
              border: "none",
              cursor: "pointer",
              color: "var(--text-secondary)",
              padding: "4px",
            }}
          >
            <X size={16} />
          </button>
        </div>
      )}

      {/* 1. General Section */}
      <h3 className="settings-section-title">General</h3>
      <div className="settings-card">
        <div className="settings-row" style={{ cursor: "pointer" }} onClick={openRename}>
          <div style={{ display: "flex", flexDirection: "column", gap: "2px" }}>
            <span className="settings-label">Device Name</span>
            <span style={{ fontSize: "12px", color: "var(--text-secondary)" }}>
              {displayName}
            </span>
          </div>
          <Pencil size={16} color="var(--text-secondary)" />
        </div>
        <div className="settings-row">
          <span className="settings-label">Theme</span>
          <select
            className="pill-select"
            value={settings.themeIndex}
            onChange={(e) => updateSettings({ themeIndex: Number(e.target.value) })}
          >
            {themes.map((t, i) => <option key={i} value={i}>{t}</option>)}
          </select>
        </div>
        <div className="settings-row" style={{ alignItems: "center" }}>
          <div style={{ display: "flex", flexDirection: "column", gap: "2px", overflow: "hidden", marginRight: "12px" }}>
            <span className="settings-label">Receive Folder</span>
            <span
              style={{
                fontSize: "12px",
                color: "var(--text-secondary)",
                whiteSpace: "nowrap",
                overflow: "hidden",
                textOverflow: "ellipsis",
                maxWidth: "340px",
              }}
              title={settings.customReceiveFolder || "Default (Downloads)"}
            >
              {settings.customReceiveFolder || "Default (Downloads)"}
            </span>
          </div>
          <div style={{ display: "flex", gap: "8px", flexShrink: 0 }}>
            {settings.customReceiveFolder && (
              <button
                type="button"
                onClick={() => updateSettings({ customReceiveFolder: "" })}
                style={{
                  background: "none",
                  border: "none",
                  color: "var(--accent-primary)",
                  fontSize: "12px",
                  cursor: "pointer",
                  padding: "4px 8px",
                }}
              >
                Reset Default
              </button>
            )}
            <button
              type="button"
              onClick={handlePickReceiveFolder}
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: "5px",
                padding: "5px 12px",
                borderRadius: "6px",
                border: "1px solid var(--border-color)",
                backgroundColor: "var(--bg-sidebar)",
                color: "var(--text-primary)",
                fontSize: "12px",
                fontWeight: 500,
                cursor: "pointer",
              }}
            >
              <FolderOpen size={14} /> Change
            </button>
          </div>
        </div>
      </div>

      {/* 2. Transfers Section */}
      <h3 className="settings-section-title">Transfers</h3>
      <div className="settings-card">
        <div className="settings-row">
          <div style={{ display: "flex", flexDirection: "column", gap: "2px" }}>
            <span className="settings-label">Auto-accept files</span>
            <span style={{ fontSize: "12px", color: "var(--text-secondary)" }}>
              Automatically receive incoming files from all devices
            </span>
          </div>
          <Toggle
            on={settings.receive.autoAccept}
            onClick={() => updateSettings({ receive: { ...settings.receive, autoAccept: !settings.receive.autoAccept } })}
          />
        </div>
        <div className="settings-row">
          <div style={{ display: "flex", flexDirection: "column", gap: "2px" }}>
            <span className="settings-label">Require PIN</span>
            <span style={{ fontSize: "12px", color: "var(--text-secondary)" }}>
              Senders must enter a one-time code to connect
            </span>
          </div>
          <Toggle
            on={settings.receive.requirePin}
            onClick={() => updateSettings({ receive: { ...settings.receive, requirePin: !settings.receive.requirePin } })}
          />
        </div>
        <div className="settings-row" style={{ cursor: "pointer" }} onClick={() => navigate("/history")}>
          <div style={{ display: "flex", alignItems: "center", gap: "10px" }}>
            <History size={16} color="var(--accent-primary)" />
            <div style={{ display: "flex", flexDirection: "column", gap: "2px" }}>
              <span className="settings-label">Transfer History</span>
              <span style={{ fontSize: "12px", color: "var(--text-secondary)" }}>
                View past sent and received files
              </span>
            </div>
          </div>
          <ChevronRight size={18} color="var(--text-secondary)" />
        </div>
      </div>

      {/* 3. Saved Devices Section */}
      <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginTop: "24px", marginBottom: "8px" }}>
        <h3 className="settings-section-title" style={{ margin: 0 }}>Saved Devices</h3>
      </div>

      <div className="settings-card">
        {settings.savedDevices.length === 0 ? (
          <div style={{ padding: "20px 16px", textAlign: "center", color: "var(--text-secondary)", fontSize: "13px" }}>
            No saved devices yet. After a transfer, click Save Device to add it here.
          </div>
        ) : (
          settings.savedDevices.map((dev, idx) => (
            <div
              key={dev.id}
              className="settings-row"
              style={{
                borderTop: idx > 0 ? "1px solid var(--border-color)" : "none",
                padding: "12px 16px",
              }}
            >
              <div style={{ display: "flex", alignItems: "center", gap: "12px" }}>
                <div
                  style={{
                    width: "32px",
                    height: "32px",
                    borderRadius: "8px",
                    backgroundColor: "color-mix(in srgb, var(--accent-primary) 12%, transparent)",
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "center",
                    flexShrink: 0,
                  }}
                >
                  {renderDeviceIcon(dev.platform)}
                </div>
                <div style={{ display: "flex", flexDirection: "column", gap: "3px" }}>
                  <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>
                    <span style={{ fontWeight: 600, fontSize: "14px", color: "var(--text-primary)" }}>
                      {dev.name}
                    </span>
                    <span
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        gap: "3px",
                        fontSize: "10px",
                        fontWeight: 600,
                        color: "var(--accent-primary)",
                        backgroundColor: "color-mix(in srgb, var(--accent-primary) 12%, transparent)",
                        padding: "2px 6px",
                        borderRadius: "4px",
                      }}
                    >
                      <ShieldCheck size={11} />
                      Saved Device
                    </span>
                  </div>
                  <span style={{ fontSize: "11px", color: "var(--text-secondary)" }}>
                    Auto-accept: {dev.autoAccept ? "On" : "Off"}
                  </span>
                </div>
              </div>

              <div style={{ display: "flex", alignItems: "center", gap: "12px" }}>
                <Toggle
                  on={dev.autoAccept}
                  onClick={() => updateDeviceAutoAccept(dev.id, !dev.autoAccept)}
                />
                <button
                  type="button"
                  onClick={() => setForgetModalDevice(dev)}
                  style={{
                    background: "none",
                    border: "none",
                    cursor: "pointer",
                    color: "var(--text-secondary)",
                    padding: "4px",
                  }}
                  title="Forget device"
                >
                  <Trash2 size={16} />
                </button>
              </div>
            </div>
          ))
        )}
      </div>

      {/* 4. Advanced Section */}
      <div style={{ marginTop: "24px", marginBottom: "8px" }}>
        <h3 className="settings-section-title" style={{ margin: 0 }}>Advanced</h3>
        <span style={{ fontSize: "12px", color: "var(--text-secondary)" }}>
           For self-hosted relays and manual pairing.
        </span>
      </div>

      <div className="settings-card">
        {/* Pair a device manually */}
        <div
          className="settings-row"
          style={{ cursor: "pointer" }}
          onClick={() => setPairModalOpen(true)}
        >
          <div style={{ display: "flex", alignItems: "center", gap: "10px" }}>
            <UserPlus size={16} color="var(--accent-primary)" />
            <div style={{ display: "flex", flexDirection: "column", gap: "2px" }}>
              <span className="settings-label">Pair a device manually</span>
              <span style={{ fontSize: "12px", color: "var(--text-secondary)" }}>
                Add a device with public key and details directly
              </span>
            </div>
          </div>
          <ChevronRight size={18} color="var(--text-secondary)" />
        </div>

        {/* Relay Server URL */}
        <div
          className="settings-row"
          style={{ cursor: "pointer" }}
          onClick={openRelayModal}
        >
          <div style={{ display: "flex", alignItems: "center", gap: "10px", overflow: "hidden", marginRight: "12px" }}>
            <Server size={16} color="var(--accent-primary)" />
            <div style={{ display: "flex", flexDirection: "column", gap: "2px", overflow: "hidden" }}>
              <span className="settings-label">Relay Server URL</span>
              <span
                style={{
                  fontSize: "12px",
                  color: "var(--text-secondary)",
                  whiteSpace: "nowrap",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                }}
              >
                {settings.relayServerUrl || `Default (${RELAY_SERVER_URL})`}
              </span>
            </div>
          </div>
          <Pencil size={15} color="var(--text-secondary)" />
        </div>

        {/* Relay Fallback IPs */}
        <div
          className="settings-row"
          style={{ cursor: "pointer" }}
          onClick={openFallbackModal}
        >
          <div style={{ display: "flex", alignItems: "center", gap: "10px", overflow: "hidden", marginRight: "12px" }}>
            <Route size={16} color="var(--accent-primary)" />
            <div style={{ display: "flex", flexDirection: "column", gap: "2px", overflow: "hidden" }}>
              <span className="settings-label">Relay Fallback IPs</span>
              <span
                style={{
                  fontSize: "12px",
                  color: "var(--text-secondary)",
                  whiteSpace: "nowrap",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                }}
              >
                {settings.relayFallbackIps || `Default (${DEFAULT_RELAY_FALLBACK_IPS.join(", ")})`}
              </span>
            </div>
          </div>
          <Pencil size={15} color="var(--text-secondary)" />
        </div>
      </div>

      {/* 5. About Section */}
      <h3 className="settings-section-title" style={{ marginTop: "24px", marginBottom: "8px" }}>About</h3>
      <div className="settings-card">
        <div className="settings-row" style={{ cursor: "pointer" }} onClick={() => navigate("/about")}>
          <div style={{ display: "flex", alignItems: "center", gap: "10px" }}>
            <Info size={16} color="var(--accent-primary)" />
            <div style={{ display: "flex", flexDirection: "column", gap: "2px" }}>
              <span className="settings-label">About Plenum</span>
              <span style={{ fontSize: "12px", color: "var(--text-secondary)" }}>
                Version, privacy, and support
              </span>
            </div>
          </div>
          <ChevronRight size={18} color="var(--text-secondary)" />
        </div>
      </div>

      {/* Rename */}
      {renameOpen && (
        <div className="modal-overlay" onClick={() => setRenameOpen(false)}>
          <div className="modal-card" onClick={(e) => e.stopPropagation()}>
            <h2>Rename your device</h2>
            <p className="modal-subtitle">
              Currently: <strong>{displayName}</strong>
            </p>
            <input
              ref={inputRef}
              className="modal-input"
              value={nameDraft}
              placeholder="Name your device"
              onChange={(e) => setNameDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") saveRename();
                if (e.key === "Escape") setRenameOpen(false);
              }}
            />
            <div className="modal-actions">
              <button className="modal-cancel" onClick={() => setRenameOpen(false)}>
                Cancel
              </button>
              <button className="modal-save" onClick={saveRename}>
                Save
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Edit Relay Server URL Modal */}
      {relayModalOpen && (
        <div className="modal-overlay" onClick={() => setRelayModalOpen(false)}>
          <div className="modal-card" onClick={(e) => e.stopPropagation()}>
            <h2>Relay Server URL</h2>
            <p className="modal-subtitle">
              Currently: <strong>{settings.relayServerUrl || `Default (${RELAY_SERVER_URL})`}</strong>
            </p>
            <input
              ref={relayInputRef}
              className="modal-input"
              value={relayDraft}
              placeholder={RELAY_SERVER_URL}
              onChange={(e) => setRelayDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") saveRelayUrl();
                if (e.key === "Escape") setRelayModalOpen(false);
              }}
            />
            <div className="modal-actions">
              {settings.relayServerUrl && (
                <button
                  type="button"
                  className="modal-cancel"
                  style={{ marginRight: "auto" }}
                  onClick={() => {
                    updateSettings({ relayServerUrl: "" });
                    setRelayModalOpen(false);
                  }}
                >
                  Reset Default
                </button>
              )}
              <button className="modal-cancel" onClick={() => setRelayModalOpen(false)}>
                Cancel
              </button>
              <button className="modal-save" onClick={saveRelayUrl}>
                Save
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Edit Fallback IPs Modal */}
      {fallbackModalOpen && (
        <div className="modal-overlay" onClick={() => setFallbackModalOpen(false)}>
          <div className="modal-card" onClick={(e) => e.stopPropagation()}>
            <h2>Relay Fallback IPs</h2>
            <p className="modal-subtitle">
              Currently: <strong>{settings.relayFallbackIps || `Default (${DEFAULT_RELAY_FALLBACK_IPS.join(", ")})`}</strong>
            </p>
            <input
              ref={fallbackInputRef}
              className="modal-input"
              value={fallbackIpsDraft}
              placeholder={DEFAULT_RELAY_FALLBACK_IPS.join(", ")}
              onChange={(e) => setFallbackIpsDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") saveFallbackIps();
                if (e.key === "Escape") setFallbackModalOpen(false);
              }}
            />
            {(() => {
              const invalid = getInvalidFallbackIps(fallbackIpsDraft);
              return invalid.length > 0 ? (
                <div style={{ fontSize: "12px", color: "var(--accent-danger, #f87171)", marginTop: "6px" }}>
                  Invalid IP address{invalid.length > 1 ? "es" : ""}: {invalid.join(", ")}
                </div>
              ) : null;
            })()}
            <div className="modal-actions">
              {settings.relayFallbackIps && (
                <button
                  type="button"
                  className="modal-cancel"
                  style={{ marginRight: "auto" }}
                  onClick={() => {
                    updateSettings({ relayFallbackIps: "" });
                    setFallbackModalOpen(false);
                  }}
                >
                  Reset Default
                </button>
              )}
              <button className="modal-cancel" onClick={() => setFallbackModalOpen(false)}>
                Cancel
              </button>
              <button className="modal-save" onClick={saveFallbackIps}>
                Save
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Pair New Device Modal */}
      {pairModalOpen && (
        <div
          style={{
            position: "fixed",
            inset: 0,
            backgroundColor: "rgba(0, 0, 0, 0.6)",
            zIndex: 300,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
          }}
          onClick={() => setPairModalOpen(false)}
        >
          <div
            style={{
              backgroundColor: "var(--bg-card)",
              border: "1px solid var(--border-color)",
              borderRadius: "12px",
              padding: "24px",
              minWidth: "340px",
              maxWidth: "420px",
              boxShadow: "0 8px 24px rgba(0,0,0,0.4)",
            }}
            onClick={(e) => e.stopPropagation()}
          >
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: "16px" }}>
              <div style={{ fontSize: "16px", fontWeight: 600, color: "var(--text-primary)" }}>
                Pair Device Manually
              </div>
              <button
                onClick={() => setPairModalOpen(false)}
                style={{ background: "none", border: "none", cursor: "pointer", color: "var(--text-secondary)" }}
              >
                <X size={18} />
              </button>
            </div>

            <form onSubmit={handleAddDeviceSubmit}>
              <div style={{ marginBottom: "14px" }}>
                <label style={{ display: "block", fontSize: "12px", fontWeight: 600, marginBottom: "6px", color: "var(--text-secondary)" }}>
                  Device Name *
                </label>
                <input
                  type="text"
                  className="input-field"
                  style={{ width: "100%", fontSize: "13px" }}
                  placeholder="e.g. My Phone"
                  value={newDeviceName}
                  onChange={(e) => setNewDeviceName(e.target.value)}
                  autoFocus
                  required
                />
              </div>

              <div style={{ marginBottom: "14px" }}>
                <label style={{ display: "block", fontSize: "12px", fontWeight: 600, marginBottom: "6px", color: "var(--text-secondary)" }}>
                  Public Key (Base58 / Hex, optional)
                </label>
                <input
                  type="text"
                  className="input-field"
                  style={{ width: "100%", fontSize: "13px" }}
                  placeholder="Paste remote peer identity key"
                  value={newDeviceKey}
                  onChange={(e) => setNewDeviceKey(e.target.value)}
                />
              </div>

              <div style={{ marginBottom: "14px" }}>
                <label style={{ display: "block", fontSize: "12px", fontWeight: 600, marginBottom: "6px", color: "var(--text-secondary)" }}>
                  Device Type
                </label>
                <select
                  className="pill-select"
                  style={{ width: "100%" }}
                  value={newDevicePlatform}
                  onChange={(e) => setNewDevicePlatform(e.target.value as any)}
                >
                  <option value="desktop">Desktop / Laptop</option>
                  <option value="mobile">Phone</option>
                  <option value="tablet">Tablet</option>
                </select>
              </div>

              <div style={{ marginBottom: "20px", display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                <div style={{ display: "flex", flexDirection: "column", gap: "2px" }}>
                  <span style={{ fontSize: "13px", fontWeight: 600, color: "var(--text-primary)" }}>
                    Auto-accept transfers
                  </span>
                  <span style={{ fontSize: "11px", color: "var(--text-secondary)" }}>
                    Receive files from this device automatically
                  </span>
                </div>
                <Toggle
                  on={newDeviceAutoAccept}
                  onClick={() => setNewDeviceAutoAccept(!newDeviceAutoAccept)}
                />
              </div>

              <div style={{ display: "flex", gap: "10px", justifyContent: "flex-end" }}>
                <button
                  type="button"
                  onClick={() => setPairModalOpen(false)}
                  style={{
                    padding: "8px 16px",
                    borderRadius: "8px",
                    border: "1px solid var(--border-color)",
                    backgroundColor: "transparent",
                    color: "var(--text-secondary)",
                    cursor: "pointer",
                    fontSize: "13px",
                  }}
                >
                  Cancel
                </button>
                <button
                  type="submit"
                  disabled={!newDeviceName.trim()}
                  style={{
                    padding: "8px 18px",
                    borderRadius: "8px",
                    border: "none",
                    backgroundColor: "var(--accent-primary)",
                    color: "white",
                    fontWeight: 600,
                    cursor: newDeviceName.trim() ? "pointer" : "not-allowed",
                    opacity: newDeviceName.trim() ? 1 : 0.6,
                    fontSize: "13px",
                  }}
                >
                  Save Device
                </button>
              </div>
            </form>
          </div>
        </div>
      )}

      {/* Forget Device Modal */}
      {forgetModalDevice && (
        <div
          style={{
            position: "fixed",
            inset: 0,
            backgroundColor: "rgba(0, 0, 0, 0.6)",
            zIndex: 300,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
          }}
          onClick={() => setForgetModalDevice(null)}
        >
          <div
            style={{
              backgroundColor: "var(--bg-card)",
              border: "1px solid var(--border-color)",
              borderRadius: "12px",
              padding: "24px",
              minWidth: "320px",
              maxWidth: "400px",
              boxShadow: "0 8px 24px rgba(0,0,0,0.4)",
            }}
            onClick={(e) => e.stopPropagation()}
          >
            <div style={{ fontSize: "16px", fontWeight: 600, color: "var(--text-primary)", marginBottom: "8px" }}>
              Forget Device?
            </div>
            <div style={{ fontSize: "13px", color: "var(--text-secondary)", lineHeight: "1.4", marginBottom: "20px" }}>
              Remove <strong>"{forgetModalDevice.name}"</strong> from your saved devices? You will be prompted to approve future incoming transfers from it.
            </div>
            <div style={{ display: "flex", gap: "10px", justifyContent: "flex-end" }}>
              <button
                type="button"
                onClick={() => setForgetModalDevice(null)}
                style={{
                  padding: "8px 16px",
                  borderRadius: "8px",
                  border: "1px solid var(--border-color)",
                  backgroundColor: "transparent",
                  color: "var(--text-secondary)",
                  cursor: "pointer",
                  fontSize: "13px",
                }}
              >
                Cancel
              </button>
              <button
                type="button"
                style={{
                  padding: "8px 18px",
                  borderRadius: "8px",
                  border: "none",
                  backgroundColor: "var(--accent-danger, #f87171)",
                  color: "white",
                  fontWeight: 600,
                  cursor: "pointer",
                  fontSize: "13px",
                }}
                onClick={() => {
                  removeSavedDevice(forgetModalDevice.id);
                  setForgetModalDevice(null);
                }}
              >
                Forget
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};

export default SettingsPage;
