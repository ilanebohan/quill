// Barre d'adresse de Quill.
//
// Envoie les actions à Rust (commandes Tauri) et affiche l'état de la page que Rust lui pousse
// via `window.quillUi.update(...)`. Les valeurs reçues viennent de la page visitée : elles sont
// posées avec `.value` / `.title`, jamais avec `innerHTML`.
"use strict";

/**
 * Appelle une commande Tauri.
 *
 * `__TAURI_INTERNALS__` est l'API interne que Tauri injecte toujours (c'est ce qu'utilise
 * `@tauri-apps/api`). Elle est isolée ici : à revérifier à chaque mise à jour de Tauri.
 */
function invoke(command, args) {
  const internals = window.__TAURI_INTERNALS__;
  if (!internals) {
    return Promise.reject(new Error("IPC Tauri indisponible"));
  }
  return internals.invoke(command, args);
}

const form = document.getElementById("address-form");
const field = document.getElementById("address");

function setInvalid(invalid) {
  field.setAttribute("aria-invalid", invalid ? "true" : "false");
}

form.addEventListener("submit", (event) => {
  event.preventDefault();
  setInvalid(false);
  invoke("navigate", { input: field.value })
    .then(() => {
      // Le champ perd le focus : la prochaine mise à jour d'URL pourra s'y afficher.
      field.blur();
    })
    .catch((error) => {
      setInvalid(true);
      console.warn("adresse refusée", error);
    });
});

field.addEventListener("input", () => setInvalid(false));

// Sélectionner tout le texte au clic, comme dans les autres navigateurs.
field.addEventListener("focus", () => field.select());

for (const [id, command] of [
  ["back", "go_back"],
  ["forward", "go_forward"],
  ["reload", "reload"],
]) {
  document.getElementById(id).addEventListener("click", () => {
    invoke(command).catch((error) => console.warn(command, error));
  });
}

window.quillUi = {
  /**
   * Reçoit l'état de la page envoyé par Rust : `{ url?, title?, loading? }`.
   */
  update(state) {
    if (typeof state.url === "string") {
      // Pas d'écrasement pendant que l'utilisateur tape. `activeElement` reste le champ quand
      // le focus part dans la page (autre webview) : `hasFocus()` dit si la barre l'a vraiment.
      const editing = document.hasFocus() && document.activeElement === field;
      if (!editing) {
        field.value = state.url === "about:blank" ? "" : state.url;
        setInvalid(false);
      }
    }
    if (typeof state.title === "string") {
      field.title = state.title;
    }
    if (typeof state.loading === "boolean") {
      document.body.classList.toggle("loading", state.loading);
    }
  },
};

field.focus();
