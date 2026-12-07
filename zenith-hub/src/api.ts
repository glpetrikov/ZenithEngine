import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Channel = "stable" | "beta" | "nightly";
export type InstallStage = "downloading" | "verifying" | "extracting" | "done";

export interface AvailableVersion {
  version: string;
  channel: Channel;
  released: string;
  size: number;
}

export interface InstalledVersion {
  version: string;
  path: string;
}

export interface ProjectDescription {
  name: string;
  path: string;
  engine: string;
  lastOpened: number;
  missing: boolean;
}

export interface InstallProgress {
  version: string;
  stage: InstallStage;
  downloaded: number;
  total: number;
}

export interface Settings {
  manifestUrl: string;
  dataDir: string;
}

export const api = {
  listAvailable: () => invoke<AvailableVersion[]>("list_available"),
  listInstalled: () => invoke<InstalledVersion[]>("list_installed"),
  install: (version: string) => invoke<void>("install", { version }),
  uninstall: (version: string) => invoke<void>("uninstall", { version }),

  listProjects: () => invoke<ProjectDescription[]>("list_projects"),
  createProject: (name: string, location: string, engine: string) =>
    invoke<ProjectDescription>("create_project", { name, location, engine }),
  addProject: (path: string) => invoke<ProjectDescription>("add_project", { path }),
  openProject: (path: string) => invoke<void>("open_project", { path }),
  removeProject: (path: string) => invoke<void>("remove_project", { path }),
  setProjectEngine: (path: string, engine: string) =>
    invoke<ProjectDescription>("set_project_engine", { path, engine }),
  revealProject: (path: string) => invoke<void>("reveal_project", { path }),

  getSettings: () => invoke<Settings>("get_settings"),
  setManifestUrl: (url: string) => invoke<void>("set_manifest_url", { url }),
  openDataDir: () => invoke<void>("open_data_dir"),
};

export function onInstallProgress(cb: (p: InstallProgress) => void): Promise<UnlistenFn> {
  return listen<InstallProgress>("install-progress", (e) => cb(e.payload));
}
