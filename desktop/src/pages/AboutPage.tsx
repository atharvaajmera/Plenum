import React, { useState, useEffect } from "react";
import { Wifi, Globe, Lock, ExternalLink, Mail, CodeXml } from "lucide-react";
import { getVersion } from "@tauri-apps/api/app";
import { openUrl } from "@tauri-apps/plugin-opener";

const InfoRow: React.FC<{ icon: React.ReactNode; title: string; subtitle: string; onClick?: () => void; isLink?: boolean }> = ({
  icon,
  title,
  subtitle,
  onClick,
  isLink,
}) => (
  <div
    className="settings-row"
    style={{
      justifyContent: "space-between",
      alignItems: "center",
      cursor: onClick ? "pointer" : "default",
    }}
    onClick={onClick}
  >
    <div style={{ display: "flex", gap: "12px", alignItems: "flex-start" }}>
      <div style={{ color: "var(--accent-primary)", flexShrink: 0, marginTop: "2px" }}>{icon}</div>
      <div style={{ display: "flex", flexDirection: "column", gap: "2px" }}>
        <span style={{ color: "var(--text-primary)", fontWeight: 500 }}>{title}</span>
        <span style={{ fontSize: "12px", color: "var(--text-secondary)", lineHeight: 1.4 }}>{subtitle}</span>
      </div>
    </div>
    {isLink && <ExternalLink size={16} color="var(--text-secondary)" style={{ flexShrink: 0 }} />}
  </div>
);

const AboutPage: React.FC = () => {
  const [version, setVersion] = useState<string>("…");

  useEffect(() => {
    getVersion().then(setVersion).catch(console.error);
  }, []);

  const handleLaunch = (url: string) => {
    openUrl(url).catch((err) => console.error("Could not open external URL", err));
  };

  return (
    <div className="settings-container">
      <h1 className="settings-title">About</h1>

      <div className="settings-card">
        <div className="settings-row" style={{ flexDirection: "column", alignItems: "flex-start", gap: "4px" }}>
          <span style={{ color: "var(--text-primary)", fontWeight: 700, fontSize: "18px" }}>Plenum</span>
          <span style={{ fontSize: "13px", color: "var(--text-secondary)" }}>
            High-performance, private peer-to-peer file transfer. No accounts required.
          </span>
        </div>
        <div className="settings-row">
          <span className="settings-label">Version</span>
          <span style={{ fontSize: "13px", color: "var(--text-secondary)" }}>v{version}</span>
        </div>
      </div>

      <h3 className="settings-section-title">Support &amp; Community</h3>
      <div className="settings-card">
        <InfoRow
          icon={<Mail size={20} />}
          title="Email Support"
          subtitle="Reach out directly at support@plenumonline.me"
          onClick={() => handleLaunch("mailto:support@plenumonline.me?subject=Plenum%20Desktop%20Support")}
          isLink
        />
        <InfoRow
          icon={<CodeXml size={20} />}
          title="Source Code"
          subtitle="github.com/atharvaajmera/Plenum"
          onClick={() => handleLaunch("https://github.com/atharvaajmera/Plenum")}
          isLink
        />
        <InfoRow
          icon={<Globe size={20} />}
          title="Official Website"
          subtitle="plenumonline.me"
          onClick={() => handleLaunch("https://plenumonline.me")}
          isLink
        />
      </div>

      <h3 className="settings-section-title">How it works</h3>
      <div className="settings-card">
        <InfoRow
          icon={<Wifi size={20} />}
          title="Unified Smart Routing"
          subtitle="Use a single room code or QR. Plenum automatically picks the fastest route: direct local Wi-Fi or secure internet P2P/relay as fallback."
        />
        <InfoRow
          icon={<Globe size={20} />}
          title="Any Device, Any Network"
          subtitle="Works across phones, tablets, and computers on the same network or across the globe without any manual configuration."
        />
        <InfoRow
          icon={<Lock size={20} />}
          title="End-to-End Encrypted"
          subtitle="Transfers are authenticated and encrypted peer-to-peer. Neither relays nor third parties can read your files."
        />
      </div>
    </div>
  );
};

export default AboutPage;
