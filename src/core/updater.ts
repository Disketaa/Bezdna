import { onUpdateProgress, updater, type UpdateInfo, type UpdateProgress } from "./ipc";
import { modalState } from "./modal-state";

export class UpdateState extends EventTarget {
  info: UpdateInfo | null = null;
  progress: UpdateProgress | null = null;
  error: string | null = null;
  private checkInFlight = false;
  private unlistenProgress: (() => void) | null = null;

  async check(): Promise<boolean> {
    if (this.checkInFlight) return false;
    this.checkInFlight = true;
    try {
      this.info = await updater.check();
      if (!this.info || modalState.isOpen) return false;
      modalState.request("update", this.info);
      this.dispatchEvent(new Event("update-available"));
      return true;
    } catch {
      return false;
    } finally {
      this.checkInFlight = false;
    }
  }

  async install(): Promise<void> {
    if (!this.info) return;
    this.unlistenProgress?.();
    this.error = null;
    this.unlistenProgress = onUpdateProgress((progress) => {
      this.progress = progress;
      this.dispatchEvent(new Event("update-progress"));
    });
    try {
      await updater.install(this.info.downloadUrl);
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      if (!message.toLowerCase().includes("cancelled")) this.error = message;
    } finally {
      this.unlistenProgress?.();
      this.unlistenProgress = null;
    }
  }

  async cancel(): Promise<void> {
    await updater.cancel();
  }
}

export const updateState = new UpdateState();
export const checkForUpdates = (): Promise<boolean> => updateState.check();
