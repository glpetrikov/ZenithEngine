import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { api, onInstallProgress, type InstallProgress, type InstalledVersion } from "./api";
import { errorText } from "./format";
import { Toasts, type Toast } from "./components/Toasts";

/// State shared by all pages: installed versions, running installs, notifications.
interface Hub {
  installed: InstalledVersion[];
  refreshInstalled: () => Promise<void>;
  progress: Record<string, InstallProgress>;
  install: (version: string) => Promise<void>;
  notify: (text: string, kind?: Toast["kind"]) => void;
}

const HubContext = createContext<Hub | null>(null);

export function useHub(): Hub {
  const hub = useContext(HubContext);
  if (!hub) throw new Error("useHub must be used inside HubProvider");
  return hub;
}

export function HubProvider({ children }: { children: ReactNode }) {
  const [installed, setInstalled] = useState<InstalledVersion[]>([]);
  const [progress, setProgress] = useState<Record<string, InstallProgress>>({});
  const [toasts, setToasts] = useState<Toast[]>([]);
  // Late events of a finished install must not bring its progress back.
  const active = useRef(new Set<string>());

  const dismiss = useCallback((id: number) => setToasts((all) => all.filter((t) => t.id !== id)), []);

  const notify = useCallback(
    (text: string, kind: Toast["kind"] = "info") => {
      const id = Date.now() + Math.random();
      setToasts((all) => [...all, { id, text, kind }]);
      setTimeout(() => dismiss(id), kind === "error" ? 7000 : 3500);
    },
    [dismiss],
  );

  const refreshInstalled = useCallback(async () => {
    try {
      setInstalled(await api.listInstalled());
    } catch (e) {
      notify(errorText(e), "error");
    }
  }, [notify]);

  useEffect(() => {
    void refreshInstalled();
  }, [refreshInstalled]);

  useEffect(() => {
    const unlisten = onInstallProgress((p) => {
      if (active.current.has(p.version)) setProgress((all) => ({ ...all, [p.version]: p }));
    });
    return () => void unlisten.then((stop) => stop());
  }, []);

  const install = useCallback(
    async (version: string) => {
      active.current.add(version);
      setProgress((all) => ({ ...all, [version]: { version, stage: "downloading", downloaded: 0, total: 0 } }));
      try {
        await api.install(version);
        notify(`Installed ${version}`);
        await refreshInstalled();
      } catch (e) {
        notify(`Couldn't install ${version}: ${errorText(e)}`, "error");
      } finally {
        active.current.delete(version);
        setProgress((all) => {
          const next = { ...all };
          delete next[version];
          return next;
        });
      }
    },
    [notify, refreshInstalled],
  );

  const value = useMemo(
    () => ({ installed, refreshInstalled, progress, install, notify }),
    [installed, refreshInstalled, progress, install, notify],
  );

  return (
    <HubContext.Provider value={value}>
      {children}
      <Toasts toasts={toasts} onDismiss={dismiss} />
    </HubContext.Provider>
  );
}
