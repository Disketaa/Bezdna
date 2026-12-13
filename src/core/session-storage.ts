import type { Track } from "./ipc";

export type TabId = "dive" | "settings";

const SESSION_KEY = "bezdna:session";
const DOCK_QUEUE_COLLAPSED_KEY = "bezdna:dockQueueCollapsed";

interface SessionState {
  track: Track | null;
  entryId: string | null;
  historyIds: string[];
  positionMs: number;
  repeat: boolean;
  activeTab: TabId;
  volume: number;
  muted: boolean;
}

interface SavedSession extends SessionState {
  queue: Track[];
  queueIndex: number;
  history: number[];
}

export function loadDockQueueCollapsed(): boolean {
  try {
    return localStorage.getItem(DOCK_QUEUE_COLLAPSED_KEY) === "1";
  } catch {
    return false;
  }
}

export function saveDockQueueCollapsed(collapsed: boolean): void {
  try {
    localStorage.setItem(DOCK_QUEUE_COLLAPSED_KEY, collapsed ? "1" : "0");
  } catch {
    // Keep the dock usable when local storage is unavailable.
  }
}

export function loadSavedSession(): SavedSession | null {
  try {
    const raw = localStorage.getItem(SESSION_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<SavedSession>;
    if (!parsed || typeof parsed !== "object") return null;
    const tab: TabId =
      parsed.activeTab === "dive" || parsed.activeTab === "settings" ? parsed.activeTab : "dive";
    return {
      track: parsed.track && typeof parsed.track.id === "string" ? parsed.track : null,
      entryId: typeof parsed.entryId === "string" ? parsed.entryId : null,
      historyIds: Array.isArray(parsed.historyIds)
        ? parsed.historyIds.slice(-100).filter((id): id is string => typeof id === "string")
        : [],
      queue: Array.isArray(parsed.queue) ? parsed.queue : [],
      queueIndex: typeof parsed.queueIndex === "number" ? parsed.queueIndex : -1,
      history: Array.isArray(parsed.history)
        ? parsed.history.filter(
            (n): n is number => typeof n === "number" && Number.isInteger(n) && n >= 0,
          )
        : [],
      positionMs:
        typeof parsed.positionMs === "number" && Number.isFinite(parsed.positionMs)
          ? Math.max(0, parsed.positionMs)
          : 0,
      repeat: Boolean(parsed.repeat),
      activeTab: tab,
      volume:
        typeof parsed.volume === "number" && Number.isFinite(parsed.volume)
          ? Math.max(0, Math.min(1, parsed.volume))
          : 0.7,
      muted: Boolean(parsed.muted),
    };
  } catch {
    return null;
  }
}

export function saveSessionState(session: SessionState): void {
  try {
    localStorage.setItem(SESSION_KEY, JSON.stringify(session));
  } catch {
    // Ignore storage quota errors
  }
}
