import React from "react";
import { Wifi, Radio, Server } from "lucide-react";

interface Props {
  route: string;
  style?: React.CSSProperties;
}

export const TransferRouteBadge: React.FC<Props> = ({ route, style }) => {
  const lower = route.toLowerCase();
  const isLocal = lower.includes("local") || lower.includes("wi-fi") || lower.includes("lan");
  const isDirect = lower.includes("direct");
  const isRelay = lower.includes("relay");

  let Icon = Wifi;
  let bg = "color-mix(in srgb, var(--accent-primary) 12%, transparent)";
  let borderColor = "color-mix(in srgb, var(--accent-primary) 28%, transparent)";
  let textColor = "var(--accent-primary)";

  if (isLocal) {
    Icon = Wifi;
    bg = "color-mix(in srgb, var(--accent-primary) 12%, transparent)";
    borderColor = "color-mix(in srgb, var(--accent-primary) 28%, transparent)";
    textColor = "var(--accent-primary)";
  } else if (isDirect) {
    Icon = Radio;
    bg = "color-mix(in srgb, #38bdf8 12%, transparent)";
    borderColor = "color-mix(in srgb, #38bdf8 28%, transparent)";
    textColor = "#38bdf8";
  } else if (isRelay) {
    Icon = Server;
    bg = "color-mix(in srgb, #818cf8 12%, transparent)";
    borderColor = "color-mix(in srgb, #818cf8 28%, transparent)";
    textColor = "#a5b4fc";
  }

  return (
    <div
      style={{
        display: "inline-flex",
        alignItems: "center",
        gap: "5px",
        padding: "3px 10px",
        borderRadius: "20px",
        fontSize: "11.5px",
        fontWeight: 600,
        backgroundColor: bg,
        color: textColor,
        border: `1px solid ${borderColor}`,
        letterSpacing: "0.2px",
        ...style,
      }}
    >
      <Icon size={12} strokeWidth={2.2} style={{ flexShrink: 0 }} />
      <span>{route}</span>
    </div>
  );
};

