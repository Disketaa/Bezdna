import "../components/update-modal";
import type { UpdateModal } from "../components/update-modal";
import { onUpdateProgress, updater, type UpdateInfo } from "./ipc";

let checkInFlight = false;
let unlistenProgress: (() => void) | null = null;

function getOrCreateUpdateModal(): UpdateModal {
  let modal = document.querySelector<UpdateModal>("update-modal");
  if (!modal) {
    modal = document.createElement("update-modal") as UpdateModal;
    document.body.appendChild(modal);
  }
  return modal;
}

function stopProgressListener(): void {
  if (unlistenProgress) {
    unlistenProgress();
    unlistenProgress = null;
  }
}

async function installRelease(modal: UpdateModal, info: UpdateInfo): Promise<void> {
  stopProgressListener();
  modal.setState("downloading", { progress: 0 });

  unlistenProgress = onUpdateProgress((progress) => {
    if (progress.stage === "installing") {
      modal.setState("installing", { progress: 100 });
    } else {
      modal.setDownloadProgress(
        progress.downloadedBytes,
        progress.totalBytes || info.sizeBytes,
        progress.percent,
      );
    }
  });

  try {
    await updater.install(info.downloadUrl);
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    if (!message.toLowerCase().includes("cancelled")) {
      modal.setState("error", { error: message });
    }
  } finally {
    stopProgressListener();
  }
}

export async function checkForUpdates(): Promise<boolean> {
  if (checkInFlight) return false;
  checkInFlight = true;

  try {
    const info = await updater.check();
    if (!info) return false;
    if (document.querySelector("modal-dialog[open]")) return false;

    const modal = getOrCreateUpdateModal();
    modal.showAvailable(
      {
        version: info.version,
        sizeMb: info.sizeMb,
        date: info.date,
      },
      () => {
        void installRelease(modal, info);
      },
      () => {
        void updater.cancel().catch(() => {});
      },
    );
    return true;
  } catch {
    // Silent background check: ignore network/offline errors.
    return false;
  } finally {
    checkInFlight = false;
  }
}
