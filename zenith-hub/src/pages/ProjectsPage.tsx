import { useCallback, useEffect, useMemo, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, type ProjectDescription } from "../api";
import { useHub } from "../hub";
import { errorText } from "../format";
import { Icon } from "../components/Icon";
import type { Page } from "../components/Sidebar";
import { ProjectRow } from "./ProjectRow";
import { NewProjectModal } from "./NewProjectModal";
import { EngineModal } from "./EngineModal";

export function ProjectsPage({ onNavigate }: { onNavigate: (page: Page) => void }) {
  const { installed, notify } = useHub();
  const [projects, setProjects] = useState<ProjectDescription[] | null>(null);
  const [query, setQuery] = useState("");
  const [creating, setCreating] = useState(false);
  const [changingEngine, setChangingEngine] = useState<ProjectDescription | null>(null);

  const refresh = useCallback(async () => {
    try {
      setProjects(await api.listProjects());
    } catch (e) {
      notify(errorText(e), "error");
      setProjects([]);
    }
  }, [notify]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const installedSet = useMemo(() => new Set(installed.map((v) => v.version)), [installed]);

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!projects || !q) return projects ?? [];
    return projects.filter((p) => p.name.toLowerCase().includes(q) || p.path.toLowerCase().includes(q));
  }, [projects, query]);

  async function addExisting() {
    const dir = await open({ directory: true, multiple: false, title: "Add a project folder" });
    if (typeof dir !== "string") return;
    try {
      const project = await api.addProject(dir);
      notify(`Added ${project.name}`);
      await refresh();
    } catch (e) {
      notify(errorText(e), "error");
    }
  }

  return (
    <section className="page">
      <header className="page-head">
        <h1>Projects</h1>
        <div className="page-actions">
          {projects && projects.length > 0 && (
            <label className="search">
              <Icon name="search" />
              <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search" aria-label="Search projects" />
            </label>
          )}
          <button className="btn" onClick={addExisting}>
            <Icon name="folder" />
            Add existing
          </button>
          <button className="btn primary" onClick={() => setCreating(true)}>
            <Icon name="plus" />
            New project
          </button>
        </div>
      </header>

      {projects === null ? (
        <p className="placeholder">Loading projects…</p>
      ) : projects.length === 0 ? (
        <div className="empty">
          <h2>No projects yet</h2>
          {installed.length === 0 ? (
            <>
              <p>Install an engine version first, then create a project with it.</p>
              <button className="btn primary" onClick={() => onNavigate("installs")}>
                Go to installs
              </button>
            </>
          ) : (
            <p>Create a new project, or add a folder you already have.</p>
          )}
        </div>
      ) : visible.length === 0 ? (
        <p className="placeholder">Nothing matches “{query}”.</p>
      ) : (
        <ul className="list">
          {visible.map((p) => (
            <ProjectRow
              key={p.path}
              project={p}
              engineInstalled={installedSet.has(p.engine)}
              onChanged={refresh}
              onChangeEngine={() => setChangingEngine(p)}
            />
          ))}
        </ul>
      )}

      {creating && (
        <NewProjectModal
          onClose={() => setCreating(false)}
          onGoToInstalls={() => onNavigate("installs")}
          onCreated={(p) => {
            setCreating(false);
            notify(`Created ${p.name}`);
            void refresh();
          }}
        />
      )}
      {changingEngine && (
        <EngineModal
          project={changingEngine}
          onClose={() => setChangingEngine(null)}
          onChanged={() => {
            setChangingEngine(null);
            void refresh();
          }}
        />
      )}
    </section>
  );
}
