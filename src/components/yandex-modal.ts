import { player, type YandexAuthStatus } from "../core/ipc";
import { t } from "../core/i18n";
import { animateRiseIn } from "../core/page-transition";
import {
  animateModalReveal,
  createModalSectionHeader,
  prefersReducedMotion,
} from "./modal-content";
import { createModalButton, createModalCloseButton, ModalDialog } from "./modal-dialog";
import helpUrl from "../assets/icons/help.svg?url";
import keyUrl from "../assets/icons/key.svg?url";
import paperclipUrl from "../assets/icons/paperclip.svg?url";
import "./yandex-modal.css";

export function openYandexModal(onStatus: (status: YandexAuthStatus) => void): void {
  const dialog = document.createElement("modal-dialog") as ModalDialog;
  dialog.setAttribute("heading", t("yandexConnectTitle"));
  dialog.setAttribute("icon", paperclipUrl);
  document.body.appendChild(dialog);

  const page = document.createElement("div");
  page.className = "modal-page modal-form";

  const sections = document.createElement("div");
  sections.className = "modal-sections";

  const intro = document.createElement("p");
  intro.className = "modal-intro";
  intro.textContent = t("yandexConnectIntro");

  const guideSection = document.createElement("section");
  guideSection.className = "modal-section";
  const guideHeader = createModalSectionHeader({
    title: t("listenBrainzInstructions"),
    icon: helpUrl,
    glintIndex: 0,
  });
  const steps = document.createElement("ol");
  steps.className = "modal-numbered-list";
  steps.innerHTML = `
    <li><span>${t("yandexStepCopy")}</span></li>
    <li><span>${t("yandexStepOpen", { link: `<a href="#" data-yandex-link>${t("yandexSignInLink")}</a>` })}</span></li>
    <li><span>${t("yandexStepConfirm")}</span></li>
  `;
  guideSection.append(guideHeader, steps);

  const codeSection = document.createElement("section");
  codeSection.className = "modal-section modal-action-section";
  const codeHeader = createModalSectionHeader({
    title: t("yandexCodeLabel"),
    icon: keyUrl,
    glintIndex: 1,
  });
  const codeRow = document.createElement("div");
  codeRow.className = "modal-action-row";
  const codeEl = document.createElement("code");
  codeEl.className = "yandex-modal__code yandex-modal__code--loading cover-loading";
  codeEl.setAttribute("aria-label", t("authStarting"));

  const statusEl = document.createElement("p");
  statusEl.className = "modal-status";
  statusEl.setAttribute("role", "status");
  statusEl.setAttribute("aria-live", "polite");
  statusEl.hidden = true;

  let pollTimer: ReturnType<typeof setTimeout> | undefined;
  let copyResetTimer: ReturnType<typeof setTimeout> | undefined;
  let disposed = false;
  let connected = false;
  let currentCode = "";

  const copyBtn = createModalButton({
    label: t("copy"),
    variant: "primary",
    shortcut: "Enter | Space",
    onClick: () => void copyCode(),
  });
  copyBtn.disabled = true;
  const closeBtn = createModalCloseButton(dialog);
  codeRow.append(codeEl, copyBtn, closeBtn);
  codeSection.append(codeHeader, codeRow, statusEl);

  sections.append(intro, guideSection, codeSection);
  page.append(sections);

  const link = steps.querySelector<HTMLAnchorElement>("[data-yandex-link]");
  link?.addEventListener("click", (event) => {
    event.preventDefault();
    void player.yandexAuthOpenBrowser().catch(() => {
      statusEl.textContent = t("browserError");
      statusEl.classList.add("modal-status--error");
      statusEl.hidden = false;
    });
  });

  async function copyCode(): Promise<void> {
    if (!currentCode) return;
    try {
      await navigator.clipboard.writeText(currentCode);
      copyBtn.textContent = t("copied");
      codeEl.classList.add("yandex-modal__code--copied");
      clearTimeout(copyResetTimer);
      copyResetTimer = setTimeout(() => {
        if (!disposed) {
          copyBtn.textContent = t("copy");
          codeEl.classList.remove("yandex-modal__code--copied");
        }
      }, 2000);
      statusEl.hidden = true;
    } catch {
      const selection = window.getSelection();
      if (selection) {
        const range = document.createRange();
        range.selectNodeContents(codeEl);
        selection.removeAllRanges();
        selection.addRange(range);
      }
      statusEl.textContent = t("copyError");
      statusEl.classList.add("modal-status--error");
      statusEl.hidden = false;
    }
  }

  function applyStatus(status: YandexAuthStatus): void {
    onStatus(status);
    if (disposed || !dialog.hasAttribute("open")) return;
    if (status.status === "connected") {
      connected = true;
      dialog.close();
      return;
    }

    if (status.user_code && currentCode !== status.user_code) {
      currentCode = status.user_code;
      codeEl.textContent = currentCode;
      codeEl.dataset.text = currentCode;
      codeEl.setAttribute("aria-label", t("verificationCode"));
      codeEl.classList.remove("yandex-modal__code--loading", "cover-loading");
      codeEl.classList.add("glint-text");
      if (!prefersReducedMotion()) animateRiseIn(codeEl, 6, 220);
      clearTimeout(copyResetTimer);
      copyBtn.textContent = t("copy");
      codeEl.classList.remove("yandex-modal__code--copied");
    } else if (!status.user_code) {
      currentCode = "";
      codeEl.textContent = "";
      delete codeEl.dataset.text;
      codeEl.setAttribute("aria-label", t("authStarting"));
      codeEl.classList.remove("glint-text");
      codeEl.classList.add("yandex-modal__code--loading", "cover-loading");
    }
    copyBtn.disabled = !currentCode;
    if (link) link.href = status.verification_url ?? "#";

    if (status.status === "error") {
      statusEl.textContent = status.message;
      statusEl.classList.add("modal-status--error");
      statusEl.hidden = false;
    } else {
      statusEl.hidden = true;
    }

    clearTimeout(pollTimer);
    if (status.status === "starting" || status.status === "pending") {
      pollTimer = setTimeout(() => void poll(), 1500);
    }
  }

  async function poll(): Promise<void> {
    try {
      const status = await player.yandexAuthStatus();
      applyStatus(status);
    } catch {
      applyStatus({
        status: "error",
        message: t("authError"),
        verification_url: null,
        user_code: null,
      });
    }
  }

  dialog.addEventListener("modal-close", () => {
    disposed = true;
    clearTimeout(pollTimer);
    clearTimeout(copyResetTimer);
    if (!connected) {
      void player
        .yandexAuthDisconnect()
        .then(onStatus)
        .catch(() => {});
    }
    window.setTimeout(() => dialog.remove(), 250);
  });

  dialog.setBody(page);
  dialog.open();
  animateModalReveal(dialog, sections.children);

  void player
    .yandexAuthStart()
    .then(applyStatus)
    .catch(() => {
      applyStatus({
        status: "error",
        message: t("authError"),
        verification_url: null,
        user_code: null,
      });
    });
}
