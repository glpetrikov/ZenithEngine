import { useState, type FormEvent } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, type ProjectDescription } from "../api";
import { useHub } from "../hub";
import { errorText, storage } from "../format";
import { Modal } from "../components/Modal";

const LOCATION_KEY = "lastProjectLocation";

interface Props {
  onClose: () => void;
  onCreated: (project: ProjectDescription) => void;
  onGoToInstalls: () => void;
}

export function NewProjectModal({ onClose, onCreated, onGoToInstalls }: Props) {
  const { installed } = useHub();
  const [name, setName] = useState("New Project");
  const [location, setLocation] = useState(storage.get(LOCATION_KEY) ?? "");
  const [engine, setEngine] = useState(installed[0]?.version ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (installed.length === 0) {
    return (
      <Modal title="New project" onClose={onClose}>
        <div className="modal-body">
          <p>Install an engine version before creating a project.</p>
        </div>
        <footer className="modal-foot">
          <button className="btn" onClick={onClose}>
            Cancel
          </button>
          <button className="btn primary" onClick={onGoToInstalls}>
            Go to installs
          </button>
        </footer>
      </Modal>
    );
  }

  async function browse() {
    const dir = await open({ directory: true, multiple: false, title: "Where to create the project", defaultPath: location || undefined });
    if (typeof dir === "string") setLocation(dir);
  }

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const project = await api.createProject(name.trim(), location, engine);
      storage.set(LOCATION_KEY, location);
      onCreated(project);
    } catch (err) {
      setError(errorText(err));
      setBusy(false);
    }
  }

  const trimmed = name.trim();
  const separator = location.includes("\\") ? "\\" : "/";
  const target = location.replace(/[\\/]+$/, "") + separator + trimmed;
  const canCreate = trimmed !== "" && location !== "" && engine !== "" && !busy;

  return (
    <Modal title="New project" onClose={onClose}>
      <form onSubmit={submit}>
        <div className="modal-body">
          <label className="field">
            <span>Name</span>
            <input autoFocus value={name} onChange={(e) => setName(e.target.value)} onFocus={(e) => e.target.select()} />
          </label>

          <div className="field">
            <label htmlFor="location">Location</label>
            <div className="field-row">
              <input id="location" value={location} onChange={(e) => setLocation(e.target.value)} placeholder="Choose a folder" />
              <button type="button" className="btn" onClick={browse}>
                Browse
              </button>
            </div>
          </div>

          <label className="field">
            <span>Engine version</span>
            <select value={engine} onChange={(e) => setEngine(e.target.value)}>
              {installed.map((v) => (
                <option key={v.version} value={v.version}>
                  {v.version}
                </option>
              ))}
            </select>
          </label>

          {trimmed && location && <p className="hint">The project goes to {target}</p>}
          {error && (
            <p className="form-error" role="alert">
              {error}
            </p>
          )}
        </div>
        <footer className="modal-foot">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="btn primary" disabled={!canCreate}>
            {busy ? "Creating…" : "Create project"}
          </button>
        </footer>
      </form>
    </Modal>
  );
}
