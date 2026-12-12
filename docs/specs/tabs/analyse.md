# Analyse : branche `ilanebohan/feature/tabs`

> État : **gate 1 validée** ("Go", 2026-12-12, avec les 4 recommandations), **gate 2 validée** (2026-12-12). Taille **M/L** : pas de nouvelle dépendance ni de nouveau
> concept de sécurité, mais l'état des onglets devient partagé entre Rust et l'interface.
> Rédigée le 2026-12-12 à partir de `main` (`cfab156`, barre d'adresse mergée). API vérifiées dans
> le code source de Tauri 2.13.0 (tag `tauri-v2.13.0`).

## Objectif

Quill passe d'un onglet unique à **plusieurs onglets** : une barre d'onglets au-dessus de la barre
d'adresse, un bouton `+`, une croix par onglet, et les liens qui demandent une nouvelle fenêtre
(`target=_blank`, `window.open`, clic molette) s'ouvrent dans un nouvel onglet.

**Terminé veut dire** (critères vérifiables) :
1. `+` ouvre un onglet vide, actif, curseur dans la barre d'adresse.
2. Cliquer un onglet l'active : sa page s'affiche, la barre d'adresse montre **son** URL, le titre
   de la fenêtre devient le sien. Les autres pages restent chargées (cachées, pas rechargées).
3. La croix (ou le clic molette sur l'onglet) ferme l'onglet. Fermer l'onglet actif active son
   voisin de droite, sinon celui de gauche. Fermer le dernier onglet en rouvre un vide (décision 1).
4. Chaque onglet affiche le titre de sa page, mis à jour même quand il est caché, et un indicateur
   de chargement.
5. Un lien `target=_blank`, un `window.open(...)` et un clic molette sur un lien ouvrent l'URL dans
   un nouvel onglet placé juste après l'onglet d'origine (décision 3). Les URL non web restent
   refusées (même filtre que la navigation).
6. Au-delà de **100 onglets**, l'ouverture est refusée (décision 2) : une page qui appelle
   `window.open` en boucle ne peut pas saturer la RAM.
7. Redimensionner la fenêtre replace correctement la page active et les pages cachées.
8. **Test d'isolation IPC refait sur un onglet créé après le lancement** (`tab-2`) et sur un onglet
   ouvert par `window.open` : `__TAURI_INTERNALS__.invoke('tab_close', ...)` est refusé.
9. Les 4 vérifications, `cargo tauri build` et la CI passent.

## Ce qui existe (branche `address_bar`)

- `src-tauri/src/browser.rs` crée la fenêtre `main`, le webview `ui` (44 px) et **un** webview
  `tab-1` en constante. Les hooks de la page (`on_page_load`, `on_document_title_changed`) poussent
  l'état vers la barre via `eval(window.quillUi.update(<json>))`.
- `on_new_window` répond `Deny` (avec un commentaire qui renvoie à cette branche).
- 4 commandes (`navigate`, `go_back`, `go_forward`, `reload`) qui visent `tab-1`.

## Approche retenue

### 1. Le modèle des onglets dans `quill-core` (logique pure, testée sans webview)

Nouveau module `crates/quill-core/src/tabs.rs` :

```rust
pub struct TabId(u32);            // newtype : un id d'onglet n'est pas un entier quelconque
pub struct Tab { id, url, title, loading }
pub struct Tabs { tabs: Vec<Tab>, active: TabId, next_id: u32 }
```

| Opération | Règle |
|---|---|
| `open(after: Option<TabId>)` | Crée un onglet `about:blank`, après `after` (popups) ou à la fin (`+`). Renvoie `TooManyTabs` au-delà de 100. Les id ne sont **jamais réutilisés** (un vieux message d'un onglet fermé ne peut pas viser un nouvel onglet) |
| `close(id)` | Retire l'onglet. S'il était actif, le voisin de droite devient actif, sinon celui de gauche. Si c'était le dernier, le dit à l'appelant (qui en rouvre un) |
| `activate(id)` | Change l'onglet actif. `UnknownTab` si l'id n'existe pas |
| `set_url / set_title / set_loading` | Mise à jour depuis les hooks de la page. Ignorée si l'onglet a été fermé entre-temps |

Toutes les erreurs sont un enum `TabsError` (`thiserror`), sérialisable vers l'interface.

### 2. L'état partagé côté Tauri : `Mutex<Tabs>`

- Un seul `Tabs`, rangé dans l'état de l'application (`app.manage(...)`) derrière un
  `std::sync::Mutex`. *Idiome* : plusieurs threads (hooks des pages, commandes) lisent et modifient
  la liste ; le `Mutex` garantit qu'un seul le fait à la fois. On garde le verrou le moins longtemps
  possible : on calcule le changement, on relâche le verrou, **puis** on appelle les webviews.
- Rust reste la seule source de vérité (choix du jalon) : l'interface ne fait qu'afficher ce qu'on
  lui envoie et renvoyer des clics.
- Labels des webviews : `tab-<id>`. Un hook retrouve son onglet en lisant le label de son webview
  (`tab-7` donne `TabId(7)`), fonction testée.

### 3. Créer un webview sans bloquer Windows

Vérifié dans le code source : la doc de `Window::add_child` dit qu'**il bloque définitivement
(deadlock) sous Windows s'il est appelé depuis une commande synchrone ou un gestionnaire
d'événement** (bug WebView2). Donc :
- `tab_open` est une commande `async` (Tauri l'exécute alors hors du thread principal) ;
- dans `on_new_window`, on répond `Deny` à WebView2, puis on lance la création de l'onglet dans une
  tâche async séparée (`tauri::async_runtime::spawn`), qui sort du gestionnaire d'événement.

*Idiome* : `async fn` veut dire "fonction qui peut attendre sans bloquer le thread". Ici on ne
s'en sert que pour que Tauri l'exécute ailleurs que sur le thread de l'interface.

### 4. Popups : `Deny` + nouvel onglet, pas `NewWindowResponse::Create`

`NewWindowResponse::Create` (qui garderait le lien `window.opener` entre les deux pages) exige une
**fenêtre complète** (`WebviewWindow`), pas un webview enfant : impossible d'en faire un onglet.
On refuse donc la fenêtre et on ouvre l'URL dans un nouvel onglet.

Conséquence assumée : la page ouverte n'a pas de `window.opener`. C'est plus sûr (une page ne peut
pas piloter l'autre), mais les connexions "en popup" (bouton "Se connecter avec Google" de certains
sites, qui renvoie le résultat à la page d'origine) peuvent ne pas aboutir. La plupart des sites
retombent sur une redirection classique. À surveiller pendant les tests manuels ; une vraie fenêtre
popup est notée pour le jalon 2 si ça gêne.

### 5. Commandes Tauri

| Commande | Rôle | Nouvelle ? |
|---|---|---|
| `tab_open()` | Ouvre un onglet vide à la fin et l'active (`async`) | Oui |
| `tab_close(id: u32)` | Ferme l'onglet `id` (id validé côté Rust) | Oui |
| `tab_activate(id: u32)` | Active l'onglet `id` | Oui |
| `navigate`, `go_back`, `go_forward`, `reload` | Inchangées pour l'interface, mais visent **l'onglet actif** au lieu de `tab-1` | Non |

- Les 3 nouvelles commandes vont dans `APP_COMMANDS` (`build.rs`) et sont autorisées une par une
  dans `capabilities/ui.json` (toujours `"webviews": ["ui"]`). C'est la seule modification de
  capability : elle reste liée au seul webview `ui`.
- `CommandError` gagne deux cas sans détail : `unknown_tab` et `too_many_tabs`.

### 6. Rust → interface

Deux sortes de messages, toujours en JSON produit par `serde_json` (titres et URL échappés) :
- `{"tabs":[{"id":1,"title":"...","loading":false},...],"active":1}` : la liste complète, envoyée
  quand un onglet est ouvert, fermé ou activé (rare, et 100 onglets maximum).
- `{"tab":3,"title":"..."}` / `{"tab":3,"loading":true}` : mise à jour d'un seul onglet.
- L'URL de la barre d'adresse et le titre de la fenêtre ne suivent que **l'onglet actif** ; à
  l'activation, Rust renvoie l'URL de l'onglet choisi.
- Les plafonds de la branche précédente (titre 512 caractères, URL 2 048) s'appliquent avant
  stockage dans le modèle : rien de plus gros n'est gardé en mémoire.

### 7. Interface

- Le webview `ui` passe de 44 px à **80 px** : une rangée d'onglets (36 px) au-dessus de la barre
  d'adresse (44 px). La page prend le reste.
- Barre d'onglets en HTML/CSS/JS sans framework, construite avec `textContent` (jamais
  `innerHTML` : les titres viennent des pages visitées). Titres coupés par CSS (ellipse), largeur
  des onglets qui rétrécit quand il y en a beaucoup, défilement horizontal au-delà.
- Raccourcis **quand le focus est dans la barre de Quill** : Ctrl+T (nouvel onglet), Ctrl+W
  (fermer), Ctrl+Tab / Ctrl+Maj+Tab (suivant / précédent). Quand le focus est dans la page, la page
  capte les touches : ces raccourcis-là sont hors périmètre (risque déjà noté dans l'analyse du
  jalon, il faut un menu natif ou un hook clavier global).

### 8. Fichiers touchés

| Fichier | Changement |
|---|---|
| `crates/quill-core/src/tabs.rs` | **Nouveau** : modèle + tests |
| `crates/quill-core/src/lib.rs` | `pub mod tabs;` |
| `src-tauri/src/browser.rs` | Onglets multiples : création/fermeture/activation des webviews, hooks par onglet, popups, relayout de tous les onglets, hauteur 80 px |
| `src-tauri/src/commands.rs` | 3 commandes, commandes existantes sur l'onglet actif, 2 cas d'erreur |
| `src-tauri/src/main.rs` | `manage(Mutex<Tabs>)`, 3 commandes dans `generate_handler!` |
| `src-tauri/build.rs` | 3 commandes dans `APP_COMMANDS` |
| `src-tauri/capabilities/ui.json` | 3 permissions `allow-tab-*` |
| `src-tauri/permissions/autogenerated/` | 3 fichiers générés par le build |
| `ui/index.html`, `ui/style.css`, `ui/app.js` | Barre d'onglets, raccourcis |
| `docs/images/tabs.png` | Capture pour le README |
| `README.md` | Ligne "Onglets" dans l'état du projet |

Aucune nouvelle dépendance.

## Alternative écartée

**Un seul webview de page, et on recharge l'URL à chaque changement d'onglet.** Moins de RAM, mais
on perd le défilement, les formulaires remplis, l'audio, et chaque changement d'onglet refait un
appel réseau. Le jalon a déjà tranché : onglets cachés, pas détruits ; la mise en veille des
onglets inactifs est prévue au jalon 2, après la mesure de référence.

## Décisions à valider

| # | Question | Recommandation |
|---|---|---|
| 1 | Fermer le dernier onglet | **Rouvre un onglet vide** (Quill reste ouvert). Alternative : fermer Quill, comme Chrome |
| 2 | Plafond d'onglets | **100**. Protège contre une page qui ouvre des popups en boucle ; largement au-dessus d'un usage normal |
| 3 | Position d'un onglet ouvert par un lien | **Juste après l'onglet d'origine** (comme Firefox et Chrome). `+` ouvre toujours à la fin |
| 4 | Onglet ouvert par un lien : actif ou en arrière-plan ? | **Actif pour `target=_blank` et `window.open`**, comme les autres navigateurs. Le clic molette en arrière-plan demanderait de distinguer les deux cas, ce que l'API de Tauri ne donne pas : hors périmètre |

## Risques

| Risque | Impact | Parade |
|---|---|---|
| Deadlock WebView2 à la création d'un webview | Bloquant | Commande `async` et tâche séparée depuis `on_new_window` (doc Tauri vérifiée). Testé à la main en premier |
| Une page ouvre des popups en boucle | Moyen (RAM) | Plafond de 100 onglets, refus silencieux au-delà (log `debug`) |
| Un hook d'un onglet fermé arrive après sa fermeture | Faible | Ids jamais réutilisés, mises à jour d'un id inconnu ignorées (testé) |
| Pages cachées qui continuent à tourner (vidéo, son, JS) | Moyen (RAM, CPU) | Accepté au jalon 1 ; mise en veille au jalon 2 après mesure |
| Fuite d'IPC vers un onglet créé à l'exécution | Critique | Aucun changement de capability hors des 3 commandes sur `ui` ; test d'isolation refait sur `tab-2` et sur un popup |
| Focus clavier perdu au changement d'onglet | Moyen | Activation = page visible et focus sur la page ; `+` = focus sur la barre d'adresse. Vérifié à la main |
| API `unstable` | Moyen | Tout reste dans `browser.rs` |

## Comment ce sera vérifié

- Tests unitaires `quill-core::tabs` : ouverture (fin / après un onglet), fermeture de l'actif
  (droite puis gauche), du dernier, d'un id inconnu, activation, plafond 100, ids non réutilisés,
  mise à jour d'un onglet fermé ignorée.
- Tests `browser.rs` : label ↔ id (`tab-7`, `tab-x` refusé, `ui` refusé), mise en page à 80 px,
  JSON envoyé à l'interface avec un titre hostile.
- Sur le PC (Remote Control, `G:\Projects\quill`) : les 4 commandes de vérification,
  `cargo tauri build`, puis les critères 1 à 8 à la main avec Ilane (dont une page de test locale
  pour `target=_blank`, `window.open` et la boucle de popups).
- CI verte sur la PR.

## Hors périmètre

- Raccourcis clavier quand le focus est dans la page, menu natif.
- Glisser-déposer pour réordonner les onglets, épingler, dupliquer, rouvrir un onglet fermé.
- Mise en veille des onglets inactifs, sessions (rouvrir les onglets au redémarrage).
- Vraies fenêtres popup avec `window.opener` (connexions "en popup").
- Plusieurs fenêtres Quill.
- Historique (branche suivante).

## Écarts validés

- Popups limités à 1 par seconde et par onglet, et seul l'onglet actif peut en ouvrir (option
  recommandée par Claude après la relecture, retenue par Ilane : « Go », 2026-12-12). Conséquence :
  une page qui ouvre des popups en boucle n'en ouvre qu'un ; le plafond de 100 onglets est couvert par
  les tests unitaires.
- Test manuel : l'indicateur de chargement n'a pas été observé (page de test locale chargée
  instantanément).

## Proposition pour `CLAUDE.md` (à la fin de la branche, à valider)

> Une commande Tauri ajoutée au code doit aussi être ajoutée à `APP_COMMANDS` (`src-tauri/build.rs`)
> et autorisée dans la capability voulue, sinon elle échappe aux capabilities.
