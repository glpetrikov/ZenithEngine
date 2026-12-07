import type { AvailableVersion, InstallProgress } from "../api";
import { useHub } from "../hub";
import { formatBytes } from "../format";
import { Icon } from "../components/Icon";

export function AvailableRow({ version: v, installed }: { version: AvailableVersion; installed: boolean }) {
  const { progress, install } = useHub();
  const running = progress[v.version];

  return (
    <li className="row available-row">
      <div className="row-main">
        <span className="row-title">
          {v.version}
          {v.channel !== "stable" && <span className={`tag channel ${v.channel}`}>{v.channel}</span>}
        </span>
        <span className="row-sub">
          Released {v.released}, {formatBytes(v.size)}
        </span>
      </div>
      <div className="row-actions">
        {installed ? (
          <span className="tag ok">
            <Icon name="check" size={14} />
            Installed
          </span>
        ) : running ? (
          <ProgressBar progress={running} />
        ) : (
          <button className="btn" onClick={() => void install(v.version)}>
            <Icon name="download" />
            Install
          </button>
        )}
      </div>
    </li>
  );
}

function ProgressBar({ progress: p }: { progress: InstallProgress }) {
  const downloading = p.stage === "downloading";
  const percent = downloading ? (p.total ? Math.min(100, (p.downloaded / p.total) * 100) : 0) : 100;
  const label = downloading
    ? p.total
      ? `${formatBytes(p.downloaded)} of ${formatBytes(p.total)}`
      : "Starting download"
    : p.stage === "verifying"
      ? "Checking the download"
      : p.stage === "extracting"
        ? "Unpacking"
        : "Finishing";

  return (
    <div className="progress" role="progressbar" aria-valuenow={Math.round(percent)} aria-valuemin={0} aria-valuemax={100} aria-label={`Installing ${p.version}`}>
      <div className={`progress-track${downloading ? "" : " busy"}`}>
        <div className="progress-fill" style={{ width: `${percent}%` }} />
      </div>
      <span className="progress-label">{label}</span>
    </div>
  );
}
