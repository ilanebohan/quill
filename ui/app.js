// Barre de Quill : rangée d'onglets et barre d'adresse.
//
// Envoie les actions à Rust (commandes Tauri) et affiche l'état que Rust lui pousse via
// `window.quillUi.update(...)`. Rust reste la seule source de vérité : cette page ne fait
// qu'afficher et renvoyer des clics. Les titres et URL reçus viennent des pages visitées : ils
// sont posés avec `.value` / `.title` / `.textContent`, jamais avec `innerHTML`.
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

/** Appelle une commande et journalise l'erreur éventuelle (rien à afficher de plus). */
function run(command, args) {
  invoke(command, args).catch((error) => console.warn(command, error));
}

// ---------------------------------------------------------------------------------------------
// Barre d'adresse
// ---------------------------------------------------------------------------------------------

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
  document.getElementById(id).addEventListener("click", () => run(command));
}

/**
 * Met à jour la barre d'adresse avec l'état de l'onglet actif : `{ url?, title?, loading? }`.
 *
 * `force` : écrase le champ même si l'utilisateur est en train d'y taper (changement d'onglet).
 */
function updateAddressBar(state, force) {
  if (typeof state.url === "string") {
    // Pas d'écrasement pendant que l'utilisateur tape. `activeElement` reste le champ quand
    // le focus part dans la page (autre webview) : `hasFocus()` dit si la barre l'a vraiment.
    const editing = document.hasFocus() && document.activeElement === field;
    if (force || !editing) {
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
}

// ---------------------------------------------------------------------------------------------
// Onglets
// ---------------------------------------------------------------------------------------------

const tabList = document.getElementById("tabs");

/** Ids des onglets dans l'ordre d'affichage, tels que Rust les a envoyés. */
let tabIds = [];
/** Id de l'onglet actif (`null` tant que Rust n'a rien envoyé). */
let activeId = null;
/** Élément de chaque onglet, par id. */
const tabElements = new Map();

/** Texte affiché pour un titre de page (vide pour une page sans titre). */
function displayTitle(title) {
  return title && title !== "about:blank" ? title : "Nouvel onglet";
}

/** Crée l'élément d'un onglet : `{ id, title, loading }`. */
function createTabElement(tab) {
  const element = document.createElement("div");
  element.className = "tab";
  element.setAttribute("role", "tab");
  element.dataset.id = String(tab.id);

  const title = document.createElement("span");
  title.className = "title";

  const close = document.createElement("button");
  close.type = "button";
  close.className = "close";
  close.textContent = "×";
  close.title = "Fermer l'onglet (Ctrl+W)";
  close.setAttribute("aria-label", "Fermer l'onglet");
  close.addEventListener("click", (event) => {
    // Sans ça, le clic remonterait à l'onglet et l'activerait juste avant de le fermer.
    event.stopPropagation();
    run("tab_close", { id: tab.id });
  });

  element.append(title, close);
  element.addEventListener("click", () => {
    if (tab.id !== activeId) {
      run("tab_activate", { id: tab.id });
    }
  });
  // Clic molette : `mousedown` empêche le défilement automatique, `auxclick` ferme l'onglet.
  element.addEventListener("mousedown", (event) => {
    if (event.button === 1) {
      event.preventDefault();
    }
  });
  element.addEventListener("auxclick", (event) => {
    if (event.button === 1) {
      event.preventDefault();
      run("tab_close", { id: tab.id });
    }
  });
  fillTabElement(element, tab);
  return element;
}

/** Recopie le titre et l'état de chargement dans l'élément d'un onglet. */
function fillTabElement(element, tab) {
  if (typeof tab.title === "string") {
    const text = displayTitle(tab.title);
    element.querySelector(".title").textContent = text;
    element.title = text;
  }
  if (typeof tab.loading === "boolean") {
    element.classList.toggle("loading", tab.loading);
  }
}

/** Reconstruit la rangée d'onglets à partir de la liste complète envoyée par Rust. */
function renderTabs(tabs, active) {
  tabElements.clear();
  const elements = tabs.map((tab) => {
    const element = createTabElement(tab);
    const selected = tab.id === active;
    element.setAttribute("aria-selected", selected ? "true" : "false");
    tabElements.set(tab.id, element);
    return element;
  });
  tabList.replaceChildren(...elements);
  tabIds = tabs.map((tab) => tab.id);
  activeId = active;
  tabElements.get(active)?.scrollIntoView({ block: "nearest", inline: "nearest" });
}

/** Active l'onglet voisin de l'onglet actif (`step` = 1 : suivant, -1 : précédent). */
function activateNeighbour(step) {
  const index = tabIds.indexOf(activeId);
  if (index === -1 || tabIds.length < 2) {
    return;
  }
  const next = tabIds[(index + step + tabIds.length) % tabIds.length];
  run("tab_activate", { id: next });
}

document.getElementById("new-tab").addEventListener("click", () => run("tab_open"));

// Raccourcis, actifs quand le focus est dans la barre de Quill (dans la page, la page capte
// les touches : hors périmètre de cette branche).
document.addEventListener("keydown", (event) => {
  if (!event.ctrlKey || event.altKey || event.metaKey) {
    return;
  }
  const key = event.key.toLowerCase();
  if (key === "t" && !event.shiftKey) {
    run("tab_open");
  } else if (key === "w" && !event.shiftKey) {
    if (activeId !== null) {
      run("tab_close", { id: activeId });
    }
  } else if (event.key === "Tab") {
    activateNeighbour(event.shiftKey ? -1 : 1);
  } else {
    return;
  }
  event.preventDefault();
});

// ---------------------------------------------------------------------------------------------
// Messages de Rust
// ---------------------------------------------------------------------------------------------

window.quillUi = {
  /**
   * Reçoit l'état envoyé par Rust, sous deux formes :
   * - liste complète `{ tabs: [{ id, title, loading }], active, url?, title?, loading?, focus? }`
   *   (l'URL, le titre et le chargement sont ceux de l'onglet actif) ;
   * - un seul onglet `{ tab, url?, title?, loading? }`.
   */
  update(state) {
    if (Array.isArray(state.tabs)) {
      const switched = state.active !== activeId;
      renderTabs(state.tabs, state.active);
      updateAddressBar(state, switched);
      if (state.focus === true) {
        field.focus();
        field.select();
      }
      return;
    }
    if (typeof state.tab === "number") {
      const element = tabElements.get(state.tab);
      if (element) {
        fillTabElement(element, state);
      }
      // La barre d'adresse ne suit que l'onglet actif.
      if (state.tab === activeId) {
        updateAddressBar(state, false);
      }
    }
  },
};

field.focus();
