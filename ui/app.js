// Barre de Quill : rangée d'onglets, barre d'adresse et panneau d'historique.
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
      // La page demandée s'ouvre derrière le panneau : on le ferme pour la montrer.
      if (panelOpen) {
        run("history_panel", { open: false });
      }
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
  } else if (key === "h" && !event.shiftKey) {
    run("history_panel", { open: !panelOpen });
  } else {
    return;
  }
  event.preventDefault();
});

// ---------------------------------------------------------------------------------------------
// Panneau d'historique
// ---------------------------------------------------------------------------------------------
//
// Rust ouvre et ferme le panneau (il agrandit ce webview et cache la page), puis envoie
// `{ panel: true|false }`. Les titres et URL viennent des pages visitées : ils sont posés avec
// `textContent` uniquement, et une entrée n'est pas un lien `<a href>` : un clic passe par la
// commande `navigate`, qui revalide l'adresse en Rust.

const panel = document.getElementById("history-panel");
const panelToggle = document.getElementById("history-toggle");
const search = document.getElementById("history-search");
const historyList = document.getElementById("history-list");
const historyStatus = document.getElementById("history-status");
const moreButton = document.getElementById("history-more");
const clearButton = document.getElementById("history-clear");
const confirmBox = document.getElementById("history-confirm");

/** Vrai quand Rust a ouvert le panneau. */
let panelOpen = false;
/** Curseur de la page suivante (renvoyé tel quel à Rust), `null` s'il n'y en a pas. */
let nextCursor = null;
/** Numéro de la dernière requête : une réponse plus ancienne arrivée en retard est ignorée. */
let requestNumber = 0;
/** Minuteur de la recherche (on attend une courte pause dans la frappe). */
let searchTimer = null;

const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "short", timeStyle: "short" });

/** Message affiché au-dessus de la liste (vide : rien). */
function setStatus(text) {
  historyStatus.textContent = text;
}

/** Texte d'erreur pour une erreur de commande `{ kind }`. */
function historyErrorText(error) {
  return error && error.kind === "history_unavailable"
    ? "Historique indisponible : la base n'a pas pu être ouverte."
    : "L'historique n'a pas pu exécuter l'action.";
}

/** Crée l'élément d'une entrée : `{ id, url, title, visited_at }`. */
function createEntryElement(entry) {
  const item = document.createElement("li");
  item.className = "history-entry";

  const open = document.createElement("button");
  open.type = "button";
  open.className = "history-open";
  const title = document.createElement("span");
  title.className = "entry-title";
  title.textContent = entry.title || entry.url;
  const url = document.createElement("span");
  url.className = "entry-url";
  url.textContent = entry.url;
  const time = document.createElement("span");
  time.className = "entry-time";
  time.textContent = dateFormat.format(new Date(entry.visited_at));
  open.append(title, url, time);
  open.title = entry.url;
  open.addEventListener("click", () => {
    invoke("navigate", { input: entry.url })
      .then(() => run("history_panel", { open: false }))
      .catch((error) => {
        console.warn("navigate", error);
        setStatus("Cette page n'a pas pu être ouverte.");
      });
  });

  const remove = document.createElement("button");
  remove.type = "button";
  remove.className = "history-delete";
  remove.textContent = "×";
  remove.title = "Supprimer de l'historique";
  remove.setAttribute("aria-label", "Supprimer de l'historique");
  remove.addEventListener("click", () => {
    invoke("history_delete", { id: entry.id })
      .then(() => {
        item.remove();
        if (historyList.childElementCount === 0 && nextCursor === null) {
          setStatus(emptyText());
        }
      })
      .catch((error) => setStatus(historyErrorText(error)));
  });

  item.append(open, remove);
  return item;
}

/** Message d'une liste vide, selon qu'une recherche est en cours. */
function emptyText() {
  return search.value.trim() ? "Aucun résultat." : "Aucune page dans l'historique.";
}

/**
 * Charge une page d'entrées. `reset` : repart du début (nouvelle recherche, ouverture),
 * sinon ajoute la page suivante à la liste.
 */
function loadEntries(reset) {
  requestNumber += 1;
  const number = requestNumber;
  const query = search.value.trim();
  const before = reset ? null : nextCursor;
  if (reset) {
    // L'ancien curseur appartient à l'ancienne recherche : plus de « Afficher plus » d'ici la
    // réponse.
    nextCursor = null;
    moreButton.hidden = true;
  }
  moreButton.disabled = true;
  invoke("history_list", { query: query || null, before })
    .then((page) => {
      if (number !== requestNumber || !panelOpen) {
        return;
      }
      const elements = page.entries.map(createEntryElement);
      if (reset) {
        historyList.replaceChildren(...elements);
      } else {
        historyList.append(...elements);
      }
      nextCursor = page.next ?? null;
      moreButton.hidden = nextCursor === null;
      setStatus(historyList.childElementCount === 0 ? emptyText() : "");
    })
    .catch((error) => {
      if (number !== requestNumber) {
        return;
      }
      if (reset) {
        historyList.replaceChildren();
        nextCursor = null;
        moreButton.hidden = true;
      }
      setStatus(historyErrorText(error));
    })
    .finally(() => {
      // Une réponse périmée ne réactive pas le bouton d'une requête plus récente.
      if (number === requestNumber) {
        moreButton.disabled = false;
      }
    });
}

/** Affiche ou cache la confirmation de « Tout effacer ». */
function showConfirm(visible) {
  confirmBox.hidden = !visible;
  clearButton.disabled = visible;
  if (visible) {
    document.getElementById("history-confirm-no").focus();
  }
}

/** Applique l'état du panneau envoyé par Rust. */
function setPanel(open) {
  if (open === panelOpen) {
    return;
  }
  panelOpen = open;
  panel.hidden = !open;
  panelToggle.setAttribute("aria-expanded", open ? "true" : "false");
  showConfirm(false);
  clearTimeout(searchTimer);
  // Toute réponse encore en route est périmée.
  requestNumber += 1;
  if (open) {
    search.value = "";
    loadEntries(true);
    search.focus();
  } else {
    // Rien n'est gardé une fois le panneau fermé.
    historyList.replaceChildren();
    nextCursor = null;
    moreButton.hidden = true;
    setStatus("");
  }
}

panelToggle.addEventListener("click", () => run("history_panel", { open: !panelOpen }));
document.getElementById("history-close").addEventListener("click", () => {
  run("history_panel", { open: false });
});
moreButton.addEventListener("click", () => loadEntries(false));
search.addEventListener("input", () => {
  clearTimeout(searchTimer);
  // Pendant l'attente, la page suivante de l'ancienne recherche n'a plus de sens.
  requestNumber += 1;
  nextCursor = null;
  moreButton.hidden = true;
  searchTimer = setTimeout(() => loadEntries(true), 200);
});
clearButton.addEventListener("click", () => showConfirm(true));
document.getElementById("history-confirm-no").addEventListener("click", () => showConfirm(false));
document.getElementById("history-confirm-yes").addEventListener("click", () => {
  invoke("history_clear")
    .then(() => {
      showConfirm(false);
      loadEntries(true);
    })
    .catch((error) => {
      showConfirm(false);
      setStatus(historyErrorText(error));
    });
});

// Échap : annule la confirmation si elle est affichée, sinon ferme le panneau.
document.addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || !panelOpen) {
    return;
  }
  event.preventDefault();
  if (!confirmBox.hidden) {
    showConfirm(false);
  } else {
    run("history_panel", { open: false });
  }
});

// ---------------------------------------------------------------------------------------------
// Messages de Rust
// ---------------------------------------------------------------------------------------------

window.quillUi = {
  /**
   * Reçoit l'état envoyé par Rust, sous deux formes :
   * - liste complète `{ tabs: [{ id, title, loading }], active, url?, title?, loading?, focus? }`
   *   (l'URL, le titre et le chargement sont ceux de l'onglet actif) ;
   * - un seul onglet `{ tab, url?, title?, loading? }` ;
   * - l'état du panneau d'historique `{ panel }`.
   */
  update(state) {
    if (typeof state.panel === "boolean") {
      setPanel(state.panel);
      return;
    }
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
