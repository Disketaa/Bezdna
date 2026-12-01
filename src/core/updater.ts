import "../components/update-modal";
import type { UpdateModal, UpdateReleaseInfo } from "../components/update-modal";
import { APP_VERSION } from "./version";

let checkInFlight = false;

function getNextPreviewVersion(current: string): string {
  const [majorStr, minorStr] = current.split(".");
  const major = Number.parseInt(majorStr ?? "", 10);
  const minor = Number.parseInt(minorStr ?? "", 10);
  if (Number.isFinite(major) && Number.isFinite(minor)) {
    return `${major}.${minor + 1}`;
  }
  return "0.2";
}

function getOrCreateUpdateModal(): UpdateModal {
  let modal = document.querySelector<UpdateModal>("update-modal");
  if (!modal) {
    modal = document.createElement("update-modal") as UpdateModal;
    document.body.appendChild(modal);
  }
  return modal;
}

/**
 * Simulates a silent background update check and opens `<update-modal>`
 * only after an update is found.
 */
export function runPreviewUpdateCheck(): void {
  if (checkInFlight) return;
  checkInFlight = true;

  window.setTimeout(() => {
    checkInFlight = false;
    if (document.querySelector("modal-dialog[open]")) return;

    const release: UpdateReleaseInfo = {
      version: getNextPreviewVersion(APP_VERSION),
      sizeMb: 15.4,
      date: "2026-12-01",
    };

    const modal = getOrCreateUpdateModal();
    modal.showAvailable(release, () => modal.startPreviewInstall());
  }, 450);
}
