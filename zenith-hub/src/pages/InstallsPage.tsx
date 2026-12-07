import { useCallback, useEffect, useMemo, useState } from "react";
import { api, type AvailableVersion } from "../api";
import { useHub } from "../hub";
import { errorText, storage } from "../format";
import type { Page } from "../components/Sidebar";
import { InstalledRow } from "./InstalledRow";
import { AvailableRow } from "./AvailableRow";

const PRERELEASE_KEY = "showPrereleases";

export function InstallsPage({ onNavigate }: { onNavigate: (page: Page) => void }) {
  const { installed, refreshInstalled } = useHub();
  const [available, setAvailable] = useState<AvailableVersion[] | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [showPre, setShowPre] = useState(storage.get(PRERELEASE_KEY) === "1");

  const loadAvailable = useCallback(async () => {
    setAvailable(null);
    setLoadError(null);
    try {
      setAvailable(await api.listAvailable());
    } catch (e) {
      setLoadError(errorText(e));
      setAvailable([]);
    }
  }, []);

  useEffect(() => {
    void loadAvailable();
    void refreshInstalled();
  }, [loadAvailable, refreshInstalled]);

  const installedSet = useMemo(() => new Set(installed.map((v) => v.version)), [installed]);
  const shown = (available ?? []).filter((v) => showPre || v.channel === "stable");
  const hiddenCount = (available ?? []).length - shown.length;

  function togglePre(value: boolean) {
    setShowPre(value);
    storage.set(PRERELEASE_KEY, value ? "1" : "0");
  }

  return (
    <section className="page">
      <header className="page-head">
        <h1>Installs</h1>
      </header>

      <h2 className="section-title">Installed</h2>
      {installed.length === 0 ? (
        <p className="placeholder">No versions installed. Pick one below.</p>
      ) : (
        <ul className="list">
          {installed.map((v) => (
            <InstalledRow key={v.version} version={v} />
          ))}
        </ul>
      )}

      <div className="section-head">
        <h2 className="section-title">Available</h2>
        <label className="toggle">
          <input type="checkbox" checked={showPre} onChange={(e) => togglePre(e.target.checked)} />
          Show beta and nightly
        </label>
      </div>

      {available === null ? (
        <p className="placeholder">Loading the version list…</p>
      ) : loadError ? (
        <div className="notice">
          <p>Couldn't load the version list: {loadError}</p>
          <div className="notice-actions">
            <button className="btn" onClick={loadAvailable}>
              Try again
            </button>
            <button className="btn" onClick={() => onNavigate("settings")}>
              Check the manifest URL
            </button>
          </div>
        </div>
      ) : shown.length === 0 ? (
        <p className="placeholder">
          {hiddenCount > 0 ? `Only beta and nightly builds are available (${hiddenCount}).` : "No builds for this platform yet."}
        </p>
      ) : (
        <ul className="list">
          {shown.map((v) => (
            <AvailableRow key={v.version} version={v} installed={installedSet.has(v.version)} />
          ))}
        </ul>
      )}
    </section>
  );
}
