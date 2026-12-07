import { useState } from "react";
import { HubProvider } from "./hub";
import { Sidebar, type Page } from "./components/Sidebar";
import { ProjectsPage } from "./pages/ProjectsPage";
import { InstallsPage } from "./pages/InstallsPage";
import { SettingsPage } from "./pages/SettingsPage";

export default function App() {
  const [page, setPage] = useState<Page>("projects");

  return (
    <HubProvider>
      <div className="shell">
        <Sidebar page={page} onNavigate={setPage} />
        <main className="content">
          {page === "projects" && <ProjectsPage onNavigate={setPage} />}
          {page === "installs" && <InstallsPage onNavigate={setPage} />}
          {page === "settings" && <SettingsPage />}
        </main>
      </div>
    </HubProvider>
  );
}
