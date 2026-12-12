// Barre de Quill : rangée d'onglets, barre d'adresse, panneaux d'historique et de réglages IA.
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
      if (currentPanel !== null) {
        run("set_panel", { panel: null });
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
    togglePanel("history");
  } else {
    return;
  }
  event.preventDefault();
});

// ---------------------------------------------------------------------------------------------
// Panneaux
// ---------------------------------------------------------------------------------------------
//
// Rust ouvre, change et ferme les panneaux (il agrandit ce webview et cache la page), puis
// envoie `{ panel: "history" | "settings" | null }`. Un seul panneau à la fois.

/** Panneau ouvert par Rust : `"history"`, `"settings"` ou `null`. */
let currentPanel = null;

/** Ouvre le panneau `name`, ou le ferme s'il est déjà ouvert. */
function togglePanel(name) {
  run("set_panel", { panel: currentPanel === name ? null : name });
}

/** Applique le panneau envoyé par Rust. */
function setPanel(name) {
  if (name === currentPanel) {
    return;
  }
  const previous = currentPanel;
  currentPanel = name;
  if (previous === "history") {
    closeHistory();
  } else if (previous === "settings") {
    closeSettings();
  }
  if (name === "history") {
    openHistory();
  } else if (name === "settings") {
    openSettings();
  }
}

// Échap : annule la confirmation affichée, sinon ferme le panneau.
document.addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || currentPanel === null) {
    return;
  }
  event.preventDefault();
  if (currentPanel === "history" && !confirmBox.hidden) {
    showConfirm(false);
  } else if (currentPanel === "settings" && !warningBox.hidden) {
    cancelEnable();
  } else {
    run("set_panel", { panel: null });
  }
});

// ---------------------------------------------------------------------------------------------
// Panneau d'historique
// ---------------------------------------------------------------------------------------------
//
// Les titres et URL viennent des pages visitées : ils sont posés avec `textContent`
// uniquement, et une entrée n'est pas un lien `<a href>` : un clic passe par la commande
// `navigate`, qui revalide l'adresse en Rust.

const historyPanel = document.getElementById("history-panel");
const historyToggle = document.getElementById("history-toggle");
const search = document.getElementById("history-search");
const historyList = document.getElementById("history-list");
const historyStatus = document.getElementById("history-status");
const moreButton = document.getElementById("history-more");
const clearButton = document.getElementById("history-clear");
const confirmBox = document.getElementById("history-confirm");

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
      .then(() => run("set_panel", { panel: null }))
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
      if (number !== requestNumber || currentPanel !== "history") {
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

/** Affiche le panneau d'historique (ouvert par Rust) et charge la première page. */
function openHistory() {
  historyPanel.hidden = false;
  historyToggle.setAttribute("aria-expanded", "true");
  showConfirm(false);
  clearTimeout(searchTimer);
  // Toute réponse encore en route est périmée.
  requestNumber += 1;
  search.value = "";
  loadEntries(true);
  search.focus();
}

/** Cache le panneau d'historique. Rien n'est gardé une fois le panneau fermé. */
function closeHistory() {
  historyPanel.hidden = true;
  historyToggle.setAttribute("aria-expanded", "false");
  showConfirm(false);
  clearTimeout(searchTimer);
  requestNumber += 1;
  historyList.replaceChildren();
  nextCursor = null;
  moreButton.hidden = true;
  setStatus("");
}

historyToggle.addEventListener("click", () => togglePanel("history"));
document.getElementById("history-close").addEventListener("click", () => {
  run("set_panel", { panel: null });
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

// ---------------------------------------------------------------------------------------------
// Panneau des réglages IA
// ---------------------------------------------------------------------------------------------
//
// Rust ne renvoie jamais une clé : seulement, par fournisseur, si une clé est enregistrée
// (`has_key`). Le champ de clé ne sert qu'à en envoyer une (`ai_key_set`) ; il est vidé juste
// après l'envoi, réussi ou non, et à la fermeture du panneau.

const settingsPanel = document.getElementById("settings-panel");
const settingsToggle = document.getElementById("settings-toggle");
const enabledBox = document.getElementById("ai-enabled");
const warningBox = document.getElementById("ai-warning");
const providerSelect = document.getElementById("ai-provider");
const modelField = document.getElementById("ai-model");
const keySection = document.getElementById("ai-key-section");
const keyStatus = document.getElementById("ai-key-status");
const keyForm = document.getElementById("ai-key-form");
const keyField = document.getElementById("ai-key");
const keyDelete = document.getElementById("ai-key-delete");
const localNote = document.getElementById("ai-local-note");
const settingsStatus = document.getElementById("settings-status");

/** Dernier état reçu de Rust : `{ enabled, provider, model, providers, keyring_available }`. */
let settings = null;

/** Message sous les réglages ; `error` : affiché en rouge. */
function setSettingsStatus(text, error) {
  settingsStatus.textContent = text;
  settingsStatus.classList.toggle("error", Boolean(error));
}

/** Texte d'erreur pour une erreur de commande `{ kind, reason? }`. */
function settingsErrorText(error) {
  const reasons = {
    model_length: "Le nom du modèle doit faire de 1 à 100 caractères.",
    model_character: "Le nom du modèle contient un caractère interdit.",
    key_length: "La clé doit faire de 8 à 512 caractères.",
    key_character: "La clé contient un caractère interdit (espace, accent...).",
    key_not_needed: "Ce fournisseur n'utilise pas de clé.",
  };
  if (error && error.kind === "invalid_setting") {
    return reasons[error.reason] ?? "Réglage refusé.";
  }
  if (error && error.kind === "keyring") {
    return "Le trousseau du système est indisponible.";
  }
  return "Les réglages n'ont pas pu être enregistrés.";
}

/** Informations du fournisseur `name` envoyées par Rust, ou `undefined`. */
function providerInfo(name) {
  return settings?.providers?.find((item) => item.provider === name);
}

/** Met à jour la partie « clé » selon le fournisseur choisi dans la liste. */
function renderKey() {
  const info = providerInfo(providerSelect.value);
  const needsKey = info ? info.needs_key : true;
  keySection.hidden = !needsKey;
  localNote.hidden = needsKey;
  if (!needsKey) {
    return;
  }
  if (settings && !settings.keyring_available) {
    keyStatus.textContent = "trousseau indisponible";
    keyDelete.hidden = true;
    return;
  }
  const hasKey = Boolean(info?.has_key);
  keyStatus.textContent = hasKey ? "clé enregistrée" : "aucune clé";
  keyDelete.hidden = !hasKey;
}

/** Recopie l'état reçu de Rust dans le formulaire. */
function renderSettings() {
  enabledBox.checked = settings.enabled;
  providerSelect.value = settings.provider;
  modelField.value = settings.model;
  modelField.setAttribute("aria-invalid", "false");
  renderKey();
}

/** Recharge l'état depuis Rust (à l'ouverture et après un changement de clé). */
function loadSettings() {
  return invoke("ai_settings_get")
    .then((view) => {
      if (currentPanel !== "settings") {
        return;
      }
      settings = view;
      renderSettings();
      if (!view.keyring_available) {
        setSettingsStatus("Le trousseau du système est indisponible.", true);
      }
    })
    .catch((error) => setSettingsStatus(settingsErrorText(error), true));
}

/** Envoie les réglages du formulaire à Rust (`enabled` : valeur à enregistrer). */
function saveSettings(enabled) {
  // État pas encore reçu : enregistrer maintenant écraserait les réglages par des valeurs
  // incomplètes (le module pourrait être désactivé à tort).
  if (settings === null) {
    return Promise.resolve();
  }
  const wanted = { enabled, provider: providerSelect.value, model: modelField.value };
  return invoke("ai_settings_set", wanted)
    .then(() => {
      // Panneau fermé entre-temps (`settings` remis à `null`) : rien à afficher.
      if (currentPanel !== "settings" || settings === null) {
        return;
      }
      // Rust a validé et enregistré : `model` est accepté tel que tapé (espaces retirés).
      settings = { ...settings, ...wanted, model: wanted.model.trim() };
      renderSettings();
      setSettingsStatus("Réglages enregistrés.");
    })
    .catch((error) => {
      if (currentPanel !== "settings" || settings === null) {
        return;
      }
      if (error && error.kind === "invalid_setting") {
        modelField.setAttribute("aria-invalid", "true");
      }
      // Le formulaire revient au dernier état enregistré, sauf le modèle à corriger.
      enabledBox.checked = Boolean(settings?.enabled);
      setSettingsStatus(settingsErrorText(error), true);
    });
}

/** Affiche ou cache l'avertissement d'activation. */
function showWarning(visible) {
  warningBox.hidden = !visible;
  enabledBox.disabled = visible;
  if (visible) {
    document.getElementById("ai-warning-no").focus();
  }
}

/** Annule l'activation en cours (avertissement refusé). */
function cancelEnable() {
  showWarning(false);
  enabledBox.checked = false;
}

/** Affiche le panneau des réglages (ouvert par Rust) et charge l'état. */
function openSettings() {
  settingsPanel.hidden = false;
  settingsToggle.setAttribute("aria-expanded", "true");
  showWarning(false);
  setSettingsStatus("");
  keyField.value = "";
  loadSettings();
  enabledBox.focus();
}

/** Cache le panneau des réglages. Le champ de clé est vidé. */
function closeSettings() {
  settingsPanel.hidden = true;
  settingsToggle.setAttribute("aria-expanded", "false");
  showWarning(false);
  keyField.value = "";
  settings = null;
  setSettingsStatus("");
}

settingsToggle.addEventListener("click", () => togglePanel("settings"));
document.getElementById("settings-close").addEventListener("click", () => {
  run("set_panel", { panel: null });
});

enabledBox.addEventListener("change", () => {
  if (enabledBox.checked) {
    // Activer : l'avertissement d'abord, l'enregistrement seulement après « Activer ».
    showWarning(true);
  } else {
    // Désactiver : immédiat. Les clés restent dans le trousseau.
    saveSettings(false);
  }
});
document.getElementById("ai-warning-yes").addEventListener("click", () => {
  showWarning(false);
  saveSettings(true);
});
document.getElementById("ai-warning-no").addEventListener("click", cancelEnable);

providerSelect.addEventListener("change", () => {
  // Nouveau fournisseur : son modèle proposé.
  modelField.value = providerInfo(providerSelect.value)?.default_model ?? "";
  renderKey();
  saveSettings(Boolean(settings?.enabled));
});
modelField.addEventListener("input", () => modelField.setAttribute("aria-invalid", "false"));
modelField.addEventListener("change", () => saveSettings(Boolean(settings?.enabled)));

keyForm.addEventListener("submit", (event) => {
  event.preventDefault();
  const provider = providerSelect.value;
  const key = keyField.value;
  // Vidé tout de suite : la clé ne reste pas affichée (même masquée) pendant l'envoi.
  keyField.value = "";
  if (!key) {
    return;
  }
  invoke("ai_key_set", { provider, key })
    .then(() => {
      setSettingsStatus("Clé enregistrée dans le trousseau du système.");
      return loadSettings();
    })
    .catch((error) => setSettingsStatus(settingsErrorText(error), true));
});

keyDelete.addEventListener("click", () => {
  invoke("ai_key_delete", { provider: providerSelect.value })
    .then(() => {
      setSettingsStatus("Clé supprimée.");
      return loadSettings();
    })
    .catch((error) => setSettingsStatus(settingsErrorText(error), true));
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
   * - le panneau ouvert `{ panel: "history" | "settings" | null }`.
   */
  update(state) {
    if ("panel" in state) {
      setPanel(state.panel === "history" || state.panel === "settings" ? state.panel : null);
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
