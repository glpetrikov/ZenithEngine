import { useHub } from "../hub";
import { Icon, type IconName } from "./Icon";

export type Page = "projects" | "installs" | "settings";

const items: { page: Page; label: string; icon: IconName }[] = [
  { page: "projects", label: "Projects", icon: "folder" },
  { page: "installs", label: "Installs", icon: "box" },
  { page: "settings", label: "Settings", icon: "gear" },
];

export function Sidebar({ page, onNavigate }: { page: Page; onNavigate: (page: Page) => void }) {
  const { progress } = useHub();
  const running = Object.keys(progress).length;

  return (
    <nav className="sidebar" aria-label="Main">
      <div className="brand">
        <BrandMark />
        <span className="brand-name">Zenith</span>
      </div>
      <ul className="nav">
        {items.map((item) => (
          <li key={item.page}>
            <button
              className={`nav-item${page === item.page ? " active" : ""}`}
              aria-current={page === item.page ? "page" : undefined}
              onClick={() => onNavigate(item.page)}
            >
              <Icon name={item.icon} size={18} />
              <span>{item.label}</span>
              {item.page === "installs" && running > 0 && (
                <span className="nav-badge" aria-label={`${running} installing`}>
                  {running}
                </span>
              )}
            </button>
          </li>
        ))}
      </ul>
    </nav>
  );
}

/// Horizon arc with a star straight overhead: the zenith.
function BrandMark() {
  return (
    <svg className="brand-mark" width="36" height="36" viewBox="0 0 36 36" aria-hidden="true">
      <path d="M4 30 A 14 14 0 0 1 32 30" fill="none" stroke="var(--line-strong)" strokeWidth="1.5" />
      <line x1="2" y1="30" x2="34" y2="30" stroke="var(--line-strong)" strokeWidth="1.5" />
      <line x1="18" y1="30" x2="18" y2="12" stroke="var(--line-strong)" strokeWidth="1.2" strokeDasharray="2 2.5" />
      <path d="M18 2 L19.6 6.4 L24 8 L19.6 9.6 L18 14 L16.4 9.6 L12 8 L16.4 6.4 Z" fill="var(--star)" />
    </svg>
  );
}
