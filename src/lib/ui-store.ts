import { create } from 'zustand';

const SIDEBAR_KEY = 'diffity-sidebar-collapsed';
const FLAT_KEY = 'diffity-sidebar-flat';
const PROJECT_NAMES_KEY = 'diffity-project-names';

export type SettingsSection = 'general' | 'agents' | 'tasks' | 'github' | 'terminal' | 'editor' | 'shortcuts' | 'data' | 'about';

interface UiState {
  settingsOpen: boolean;
  settingsSection: SettingsSection;
  pullRequestsOpen: boolean;
  shortcutsOpen: boolean;
  whatsNewOpen: boolean;
  commentsOpen: boolean;
  focusThreadId: string | null;
  sidebarCollapsed: boolean;
  sidebarFlat: boolean;
  projectNames: boolean;
}

export const useUi = create<UiState>(() => ({
  settingsOpen: false,
  settingsSection: 'general',
  pullRequestsOpen: false,
  shortcutsOpen: false,
  whatsNewOpen: false,
  commentsOpen: false,
  focusThreadId: null,
  sidebarCollapsed: readSidebarCollapsed(),
  sidebarFlat: readFlag(FLAT_KEY),
  projectNames: readFlag(PROJECT_NAMES_KEY),
}));

function readFlag(key: string) {
  try {
    return localStorage.getItem(key) === '1';
  } catch {
    return false;
  }
}

export function setSidebarFlat(flat: boolean) {
  useUi.setState({ sidebarFlat: flat });
  try {
    localStorage.setItem(FLAT_KEY, flat ? '1' : '0');
  } catch {
    return;
  }
}

function readSidebarCollapsed() {
  try {
    return localStorage.getItem(SIDEBAR_KEY) === '1';
  } catch {
    return false;
  }
}

export function setSidebarCollapsed(collapsed: boolean) {
  useUi.setState({ sidebarCollapsed: collapsed });
  try {
    localStorage.setItem(SIDEBAR_KEY, collapsed ? '1' : '0');
  } catch {
    return;
  }
}

export function setProjectNames(shown: boolean) {
  useUi.setState({ projectNames: shown });
  try {
    localStorage.setItem(PROJECT_NAMES_KEY, shown ? '1' : '0');
  } catch {
    return;
  }
}

export function toggleProjectNames() {
  setProjectNames(!useUi.getState().projectNames);
}

export function toggleSidebar() {
  setSidebarCollapsed(!useUi.getState().sidebarCollapsed);
}

export function openSettings() {
  useUi.setState({ settingsOpen: true });
}

export function openSettingsAt(section: SettingsSection) {
  useUi.setState({ settingsOpen: true, settingsSection: section });
}

export function setSettingsSection(section: SettingsSection) {
  useUi.setState({ settingsSection: section });
}

export function openPullRequests() {
  useUi.setState({ pullRequestsOpen: true });
}

export function closePullRequests() {
  useUi.setState({ pullRequestsOpen: false });
}

export function closeSettings() {
  useUi.setState({ settingsOpen: false });
}

export function openShortcuts() {
  useUi.setState({ shortcutsOpen: true });
}

export function closeShortcuts() {
  useUi.setState({ shortcutsOpen: false });
}

export function openWhatsNew() {
  useUi.setState({ whatsNewOpen: true, settingsOpen: false });
}

export function closeWhatsNew() {
  useUi.setState({ whatsNewOpen: false });
}

export function openComments() {
  useUi.setState({ commentsOpen: true });
}

export function closeComments() {
  useUi.setState({ commentsOpen: false });
}

export function toggleComments() {
  useUi.setState((state) => ({ commentsOpen: !state.commentsOpen }));
}

/** Thread the user just navigated to; collapsed sections that hold it expand. */
export function setFocusThread(threadId: string | null) {
  useUi.setState({ focusThreadId: threadId });
}
