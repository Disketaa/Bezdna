import { player } from "../core/ipc";
import { t } from "../core/i18n";
import { showTooltip } from "../core/tooltip";
import { animateModalReveal, createModalSectionHeader } from "./modal-content";
import { createModalButton, createModalCloseButton, ModalDialog } from "./modal-dialog";
import helpUrl from "../assets/icons/help.svg?url";
import keyUrl from "../assets/icons/key.svg?url";
import paperclipUrl from "../assets/icons/paperclip.svg?url";

export function openListenBrainzModal(connect: (token: string) => Promise<boolean>): void {
  const dialog = document.createElement("modal-dialog") as ModalDialog;
  dialog.setAttribute("heading", t("listenBrainzConnectTitle"));
  dialog.setAttribute("icon", paperclipUrl);
  document.body.appendChild(dialog);

  const form = document.createElement("form");
  form.className = "modal-page modal-form";
  form.noValidate = true;

  const sections = document.createElement("div");
  sections.className = "modal-sections";

  const intro = document.createElement("p");
  intro.className = "modal-intro";
  intro.textContent = t("listenBrainzConnectIntro");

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
    <li><span>${t("listenBrainzStepAccount", { link: `<a href="https://musicbrainz.org/register" data-page="register">${t("listenBrainzRegister")}</a>` })}</span></li>
    <li><span>${t("listenBrainzStepSettings", { link: `<a href="https://listenbrainz.org/settings/" data-page="settings">${t("listenBrainzSettingsLink")}</a>` })}</span></li>
    <li><span>${t("listenBrainzStepPaste")}</span></li>
  `;
  guideSection.append(guideHeader, steps);

  const tokenSection = document.createElement("section");
  tokenSection.className = "modal-section modal-action-section";
  const tokenHeader = createModalSectionHeader({
    title: t("listenBrainzTokenLabel"),
    icon: keyUrl,
    glintIndex: 1,
    htmlFor: "listenbrainz-modal-token",
  });
  const tokenRow = document.createElement("div");
  tokenRow.className = "modal-action-row";
  const input = document.createElement("input");
  input.className = "modal-input";
  input.id = "listenbrainz-modal-token";
  input.type = "password";
  input.autocomplete = "off";
  input.spellcheck = false;
  input.maxLength = 256;
  input.required = true;
  input.setAttribute("aria-describedby", "listenbrainz-token-error");
  input.placeholder = t("listenBrainzTokenPlaceholder");

  const error = document.createElement("p");
  error.className = "modal-status modal-status--error";
  error.id = "listenbrainz-token-error";
  error.setAttribute("role", "status");
  error.setAttribute("aria-live", "polite");
  error.hidden = true;

  const submit = createModalButton({
    label: t("connect"),
    variant: "primary",
    shortcut: "Enter",
    onClick: () => form.requestSubmit(),
  });
  const cancel = createModalCloseButton(dialog);
  tokenRow.append(input, submit, cancel);
  tokenSection.append(tokenHeader, tokenRow, error);

  sections.append(intro, guideSection, tokenSection);
  form.append(sections);

  let busy = false;

  input.addEventListener("input", () => {
    input.removeAttribute("data-tooltip");
    input.removeAttribute("aria-invalid");
    error.hidden = true;
  });

  form.querySelectorAll<HTMLAnchorElement>("a[data-page]").forEach((link) => {
    link.addEventListener("click", (event) => {
      event.preventDefault();
      const page = link.dataset.page === "register" ? "register" : "settings";
      if (!(window as unknown as { __TAURI__?: unknown }).__TAURI__) {
        window.open(link.href, "_blank", "noopener,noreferrer");
        return;
      }
      void player.listenBrainzOpenPage(page).catch(() => {
        error.hidden = false;
        error.textContent = t("browserError");
      });
    });
  });

  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const token = input.value.trim();
    if (busy) return;
    if (!token) {
      const message = t("listenBrainzEnterToken");
      input.dataset.tooltip = message;
      input.setAttribute("aria-invalid", "true");
      error.textContent = message;
      error.hidden = !document.documentElement.hasAttribute("data-no-tooltips");
      input.focus();
      showTooltip(input);
      return;
    }
    busy = true;
    input.disabled = true;
    submit.disabled = true;
    submit.textContent = t("listenBrainzSaving");
    error.hidden = true;
    void (async () => {
      try {
        const valid = await player.listenBrainzValidateToken(token);
        if (!dialog.hasAttribute("open")) return;
        if (!valid) {
          input.setAttribute("aria-invalid", "true");
          error.textContent = t("listenBrainzInvalidToken");
          error.hidden = false;
          return;
        }
        if (await connect(token)) dialog.close();
        else {
          error.textContent = t("saveError");
          error.hidden = false;
        }
      } catch {
        if (dialog.hasAttribute("open")) {
          error.textContent = t("listenBrainzValidateError");
          error.hidden = false;
        }
      } finally {
        busy = false;
        input.disabled = false;
        submit.disabled = false;
        submit.textContent = t("connect");
      }
    })();
  });

  dialog.addEventListener("modal-close", () => {
    input.value = "";
    window.setTimeout(() => dialog.remove(), 250);
  });
  dialog.setBody(form);
  dialog.open();
  animateModalReveal(dialog, sections.children);
}
