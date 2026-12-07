import { useState } from "react";
import { api, type ProjectDescription } from "../api";
import { useHub } from "../hub";
import { errorText, timeAgo } from "../format";
import { Icon } from "../components/Icon";
import { Menu } from "../components/Menu";

interface Props {
  project: ProjectDescription;
  engineInstalled: boolean;
  onChanged: () => Promise<void>;
  onChangeEngine: () => void;
}

export function ProjectRow({ project: p, engineInstalled, onChanged, onChangeEngine }: Props) {
  const { notify } = useHub();
  const [opening, setOpening] = useState(false);
  const canOpen = !p.missing && engineInstalled && !opening;

  async function run(action: () => Promise<void>) {
    try {
      await action();
    } catch (e) {
      notify(errorText(e), "error");
    }
  }

  async function openProject() {
    if (!canOpen) return;
    setOpening(true);
    await run(async () => {
      await api.openProject(p.path);
      await onChanged();
    });
    // The editor takes a moment to show up; keep the button calm meanwhile.
    setTimeout(() => setOpening(false), 1500);
  }

  const remove = () =>
    run(async () => {
      await api.removeProject(p.path);
      notify(`Removed ${p.name} from the list`);
      await onChanged();
    });

  return (
    <li className={`row project-row${p.missing ? " missing" : ""}`} onDoubleClick={openProject}>
      <div className="row-main">
        <span className="row-title">{p.name}</span>
        <span className="row-sub" title={p.path}>
          {p.path}
        </span>
      </div>

      <div className="row-meta">
        {p.missing ? (
          <span className="tag warn">
            <Icon name="alert" size={14} />
            Folder not found
          </span>
        ) : (
          <button
            className={`tag version${engineInstalled ? "" : " warn"}`}
            onClick={onChangeEngine}
            title={engineInstalled ? "Change engine version" : `${p.engine} is not installed. Click to pick another version`}
          >
            {!engineInstalled && <Icon name="alert" size={14} />}
            {p.engine}
          </button>
        )}
      </div>

      <div className="row-time">{timeAgo(p.lastOpened)}</div>

      <div className="row-actions">
        {p.missing ? (
          <button className="btn" onClick={remove}>
            Remove
          </button>
        ) : (
          <button className="btn" disabled={!canOpen} onClick={openProject}>
            {opening ? "Opening…" : "Open"}
          </button>
        )}
        <Menu
          label={`More actions for ${p.name}`}
          items={[
            { label: "Show in folder", onSelect: () => run(() => api.revealProject(p.path)), disabled: p.missing },
            { label: "Change engine version", onSelect: onChangeEngine, disabled: p.missing },
            { label: "Remove from list", onSelect: remove, danger: true },
          ]}
        />
      </div>
    </li>
  );
}
