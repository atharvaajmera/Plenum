// Relay/NAT-traversal configuration for internet transfers.

import { IceServer } from "./types/rust";

export const RELAY_SERVER_URL = "wss://relay.plenumonline.me/ws";
export const DEFAULT_RELAY_FALLBACK_IPS = ["13.232.226.146"];

export function getRelayServerUrl(customUrl?: string): string {
  if (customUrl && customUrl.trim()) {
    return customUrl.trim();
  }
  return RELAY_SERVER_URL;
}

export const DEFAULT_ICE_SERVERS: IceServer[] = [
  { urls: ["stun:relay.plenumonline.me:3478"] },
];

