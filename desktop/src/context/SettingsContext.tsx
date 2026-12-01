import React, { createContext, useContext, useState, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { SavedDeviceDto, TrustBadgeLevel } from "../types/rust";

export interface ReceiveSettings {
  autoAccept: boolean; 
  requirePin: boolean;
}

export interface SettingsState {
  themeIndex: number; // 0=System, 1=Dark, 2=Light
  deviceName: string; 
  relayServerUrl: string;
  relayFallbackIps: string;
  receive: ReceiveSettings;
  customReceiveFolder: string;
  savedDevices: SavedDeviceDto[];
  quarantinedFiles: string[];
}

export interface SettingsContextType {
  settings: SettingsState;
  updateSettings: (newSettings: Partial<SettingsState>) => void;
  addSavedDevice: (device: SavedDeviceDto) => void;
  removeSavedDevice: (id: string) => void;
  updateDeviceAutoAccept: (id: string, autoAccept: boolean) => void;
  getTrustStatus: (name?: string, publicKey?: string) => {
    trustState: TrustBadgeLevel;
    sameNameNewKey: boolean;
    autoAccept: boolean;
  };
  dismissQuarantineAlert: () => void;
}

const defaultSettings: SettingsState = {
  themeIndex: 0,
  deviceName: "",
  relayServerUrl: "",
  relayFallbackIps: "",
  receive: {
    autoAccept: false,
    requirePin: false,
  },
  customReceiveFolder: "",
  savedDevices: [],
  quarantinedFiles: [],
};

const SettingsContext = createContext<SettingsContextType | null>(null);

export const useSettings = () => {
  const context = useContext(SettingsContext);
  if (!context) {
    throw new Error("useSettings must be used within a SettingsProvider");
  }
  return context;
};

export const applyThemeToDom = (settings: SettingsState) => {
  const doc = document.documentElement;

  // Apply Theme
  let isDark = true;
  if (settings.themeIndex === 2) isDark = false; // Light
  else if (settings.themeIndex === 0) { // System
    isDark = window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches;
  }
  doc.setAttribute("data-theme", isDark ? "dark" : "light");
  doc.removeAttribute("data-color");
};

export const SettingsProvider: React.FC<{ children: React.ReactNode }> = ({ children }) => {
  const [settings, setSettings] = useState<SettingsState>(() => {
    try {
      const stored = localStorage.getItem("plenum-settings");
      if (stored) {
        const parsed = JSON.parse(stored);
        return {
          ...defaultSettings,
          themeIndex: parsed.themeIndex ?? defaultSettings.themeIndex,
          deviceName: parsed.deviceName ?? "",
          relayServerUrl: parsed.relayServerUrl ?? "",
          relayFallbackIps: parsed.relayFallbackIps ?? "",
          receive: {
            autoAccept: parsed.receive?.autoAccept ?? parsed.receive?.quickSave ?? false,
            requirePin: parsed.receive?.requirePin ?? false,
          },
          customReceiveFolder: parsed.customReceiveFolder ?? "",
          savedDevices: Array.isArray(parsed.savedDevices) ? parsed.savedDevices : [],
          quarantinedFiles: [],
        };
      }
      return defaultSettings;
    } catch {
      return defaultSettings;
    }
  });

  // Apply to DOM on initial mount
  useEffect(() => {
    applyThemeToDom(settings);
  }, []);

  // Check trust store quarantine on mount
  useEffect(() => {
    invoke<string[]>("check_trust_store_quarantine_command")
      .then((files) => {
        if (files && files.length > 0) {
          setSettings((prev) => ({ ...prev, quarantinedFiles: files }));
        }
      })
      .catch(() => {});
  }, []);

  // Sync relay fallback IPs to Rust core
  useEffect(() => {
    try {
      const raw = settings.relayFallbackIps || "";
      const ips = raw
        .split(/[,;\s]+/)
        .map((s) => s.trim())
        .filter(Boolean);
      invoke("set_relay_fallback_ips_command", { fallbackIps: ips }).catch(() => {});
    } catch {}
  }, [settings.relayFallbackIps]);

  // Re-apply on OS theme flips while in System mode (no restart needed).
  useEffect(() => {
    if (settings.themeIndex !== 0) return;
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    const handler = () => applyThemeToDom(settings);
    mq.addEventListener('change', handler);
    return () => mq.removeEventListener('change', handler);
  }, [settings.themeIndex]);

  const updateSettings = (newSettings: Partial<SettingsState>) => {
    setSettings((prev) => {
      const next = { ...prev, ...newSettings };
      localStorage.setItem("plenum-settings", JSON.stringify({
        ...next,
        quarantinedFiles: undefined, // Do not persist transient quarantine alerts to localStorage
      }));
      applyThemeToDom(next);
      return next;
    });
  };

  const addSavedDevice = (device: SavedDeviceDto) => {
    setSettings((prev) => {
      const existing = prev.savedDevices.filter((d) => d.id !== device.id && d.name.toLowerCase() !== device.name.toLowerCase());
      const nextDevices = [device, ...existing];
      const next = { ...prev, savedDevices: nextDevices };
      localStorage.setItem("plenum-settings", JSON.stringify(next));
      return next;
    });
  };

  const removeSavedDevice = (id: string) => {
    setSettings((prev) => {
      const nextDevices = prev.savedDevices.filter((d) => d.id !== id);
      const next = { ...prev, savedDevices: nextDevices };
      localStorage.setItem("plenum-settings", JSON.stringify(next));
      return next;
    });
  };

  const updateDeviceAutoAccept = (id: string, autoAccept: boolean) => {
    setSettings((prev) => {
      const nextDevices = prev.savedDevices.map((d) => (d.id === id ? { ...d, autoAccept } : d));
      const next = { ...prev, savedDevices: nextDevices };
      localStorage.setItem("plenum-settings", JSON.stringify(next));
      return next;
    });
  };

  const getTrustStatus = (name?: string, publicKey?: string) => {
    if (!name && !publicKey) {
      return { trustState: "unverified" as TrustBadgeLevel, sameNameNewKey: false, autoAccept: false };
    }

    const trimmedName = name?.trim().toLowerCase();

    if (publicKey) {
      const matchedByKey = settings.savedDevices.find(
        (d) => d.publicKey && d.publicKey.toLowerCase() === publicKey.toLowerCase()
      );
      if (matchedByKey) {
        return {
          trustState: matchedByKey.trustState as TrustBadgeLevel,
          sameNameNewKey: false,
          autoAccept: matchedByKey.autoAccept,
        };
      }
    }

    // check for spoofing
    if (trimmedName) {
      const matchedByName = settings.savedDevices.find((d) => d.name.trim().toLowerCase() === trimmedName);
      if (matchedByName) {
        const isDifferentKey = publicKey && matchedByName.publicKey && publicKey.toLowerCase() !== matchedByName.publicKey.toLowerCase();
        return {
          trustState: "unverified" as TrustBadgeLevel,
          sameNameNewKey: Boolean(isDifferentKey || !publicKey),
          autoAccept: false,
        };
      }
    }

    return {
      trustState: "unverified" as TrustBadgeLevel,
      sameNameNewKey: false,
      autoAccept: settings.receive.autoAccept,
    };
  };

  const dismissQuarantineAlert = () => {
    setSettings((prev) => ({ ...prev, quarantinedFiles: [] }));
  };

  return (
    <SettingsContext.Provider
      value={{
        settings,
        updateSettings,
        addSavedDevice,
        removeSavedDevice,
        updateDeviceAutoAccept,
        getTrustStatus,
        dismissQuarantineAlert,
      }}
    >
      {children}
    </SettingsContext.Provider>
  );
};

