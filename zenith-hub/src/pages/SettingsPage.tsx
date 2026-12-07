import { useEffect, useState, type FormEvent } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { api, type Settings } from "../api";
import { useHub } from "../hub";
import { errorText } from "../format";
import { Icon } from "../components/Icon";

export function SettingsPage() {
  const { notify } = useHub();
  const [settings, setSettings] = useState<Settings | null>(null);
  const [url, setUrl] = useState("");
  const [hubVersion, setHubVersion] = useState("");

  useEffect(() => {
    api
      .getSettings()
      .then((s) => {
        setSettings(s);
        setUrl(s.manifestUrl);
      })
      .catch((e) => notify(errorText(e), "error"));
    getVersion().then(setHubVersion, () => setHubVersion(""));
  }, [notify]);

  async function save(e: FormEvent) {
    e.preventDefault();
    try {
      await api.setManifestUrl(url);
      setSettings((s) => (s ? { ...s, manifestUrl: url.trim() } : s));
      notify("Saved the manifest URL");
    } catch (err) {
      notify(errorText(err), "error");
    }
  }

  if (!settings) return <p className="placeholder page">Loading settings…</p>;
  const changed = url.trim() !== settings.manifestUrl;

  return (
    <section className="page">
      <header className="page-head">
        <h1>Settings</h1>
      </header>

      <form className="setting" onSubmit={save}>
        <label htmlFor="manifest-url">Manifest URL</label>
        <p className="hint">Where the hub reads the list of engine versions from.</p>
        <div className="field-row">
          <input id="manifest-url" value={url} onChange={(e) => setUrl(e.target.value)} spellCheck={false} />
          <button type="submit" className="btn primary" disabled={!changed || url.trim() === ""}>
            Save
          </button>
        </div>
      </form>

      <div className="setting">
        <span className="setting-label">Data folder</span>
        <p className="hint">Installed versions, the project list and settings live here.</p>
        <div className="field-row">
          <input value={settings.dataDir} readOnly aria-label="Data folder" />
          <button className="btn" onClick={() => api.openDataDir().catch((e) => notify(errorText(e), "error"))}>
            <Icon name="external" />
            Open
          </button>
        </div>
      </div>

      {hubVersion && <p className="hint about">Zenith Hub {hubVersion}</p>}
    </section>
  );
}
