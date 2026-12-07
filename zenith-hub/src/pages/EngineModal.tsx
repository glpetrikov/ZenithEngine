import { useState, type FormEvent } from "react";
import { api, type ProjectDescription } from "../api";
import { useHub } from "../hub";
import { errorText } from "../format";
import { Modal } from "../components/Modal";

interface Props {
  project: ProjectDescription;
  onClose: () => void;
  onChanged: () => void;
}

/// Pins a project to another installed engine version.
export function EngineModal({ project, onClose, onChanged }: Props) {
  const { installed, notify } = useHub();
  const current = installed.some((v) => v.version === project.engine) ? project.engine : (installed[0]?.version ?? "");
  const [engine, setEngine] = useState(current);
  const [busy, setBusy] = useState(false);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    try {
      await api.setProjectEngine(project.path, engine);
      notify(`${project.name} now uses ${engine}`);
      onChanged();
    } catch (err) {
      notify(errorText(err), "error");
      setBusy(false);
    }
  }

  return (
    <Modal title={`Engine version for ${project.name}`} onClose={onClose}>
      <form onSubmit={submit}>
        <div className="modal-body">
          {installed.length === 0 ? (
            <p>No engine versions are installed.</p>
          ) : (
            <label className="field">
              <span>Version</span>
              <select value={engine} onChange={(e) => setEngine(e.target.value)}>
                {installed.map((v) => (
                  <option key={v.version} value={v.version}>
                    {v.version}
                    {v.version === project.engine ? " (current)" : ""}
                  </option>
                ))}
              </select>
            </label>
          )}
          <p className="hint">Opening a project with a newer engine can upgrade its files.</p>
        </div>
        <footer className="modal-foot">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="btn primary" disabled={busy || !engine || engine === project.engine}>
            Use {engine || "version"}
          </button>
        </footer>
      </form>
    </Modal>
  );
}
