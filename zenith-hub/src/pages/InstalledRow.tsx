import { useEffect, useState } from "react";
import { api, type InstalledVersion } from "../api";
import { useHub } from "../hub";
import { errorText } from "../format";
import { Icon } from "../components/Icon";

export function InstalledRow({ version: v }: { version: InstalledVersion }) {
  const { notify, refreshInstalled } = useHub();
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);

  // The "click again" state goes away on its own.
  useEffect(() => {
    if (!confirming) return;
    const timer = setTimeout(() => setConfirming(false), 3000);
    return () => clearTimeout(timer);
  }, [confirming]);

  async function remove() {
    if (!confirming) {
      setConfirming(true);
      return;
    }
    setBusy(true);
    try {
      await api.uninstall(v.version);
      notify(`Removed ${v.version}`);
      await refreshInstalled();
    } catch (e) {
      notify(errorText(e), "error");
      setBusy(false);
      setConfirming(false);
    }
  }

  return (
    <li className="row version-row">
      <div className="row-main">
        <span className="row-title">{v.version}</span>
        <span className="row-sub" title={v.path}>
          {v.path}
        </span>
      </div>
      <div className="row-actions">
        <button className="btn" onClick={() => api.revealProject(v.path).catch((e) => notify(errorText(e), "error"))}>
          <Icon name="external" />
          Show in folder
        </button>
        <button className={`btn${confirming ? " danger" : ""}`} onClick={remove} disabled={busy}>
          <Icon name="trash" />
          {busy ? "Removing…" : confirming ? "Click again to remove" : "Remove"}
        </button>
      </div>
    </li>
  );
}
