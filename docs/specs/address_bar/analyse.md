# Analyse : branche `ilanebohan/feature/address_bar`

> État : **gate 1 validée** ("go", 2026-12-12), **gate 2 validée** ("GO avec les 2 durcissements",
> 2026-12-12). Taille **L** : première vraie fonctionnalité, nouvelle
> architecture (plusieurs webviews), première commande Tauri et première capability.
> Rédigée le 2026-12-12, API vérifiées dans le code source de Tauri 2.13.0 (tag `tauri-v2.13.0`).

## Objectif

Quill devient un navigateur à **un seul onglet** : une barre en haut (précédent, suivant,
recharger, champ d'adresse) et la page web en dessous. Taper une URL l'ouvre, taper du texte lance
une recherche DuckDuckGo. Cette branche sert aussi de **preuve de concept** du multi-webview sur
Windows, avant de construire les onglets.

**Terminé veut dire** (critères vérifiables) :
1. `exemple.fr`, `https://exemple.fr/chemin` et `localhost:3000` ouvrent la bonne URL ; `chat
   noir` ouvre la recherche DuckDuckGo ; `javascript:alert(1)` et `file:///C:/` sont refusés
   (testé unitairement, puis vérifié à la main).
2. Le champ d'adresse affiche l'URL réelle après chaque navigation, y compris après un clic sur un
   lien ; le titre de la fenêtre devient `<titre de la page> - Quill`.
3. Précédent, suivant et recharger fonctionnent.
4. Redimensionner la fenêtre garde la barre en haut à hauteur fixe et la page en dessous.
5. **Test d'isolation IPC** : depuis la page web (console des devtools en build debug),
   `window.__TAURI_INTERNALS__.invoke('navigate', { input: 'x' })` est **refusé**. Une page qui
   tente d'aller sur l'origine de Quill (`http://tauri.localhost`) est bloquée.
6. Les 4 vérifications et `cargo tauri build` passent ; la CI est verte.

## Architecture

```
Fenêtre "main" (créée en Rust)
├── webview "ui"     : index.html local, hauteur fixe 44 px logiques  ← capability ui.json
└── webview "tab-1"  : la page web, tout le reste de la fenêtre        ← AUCUNE capability
```

- La fenêtre n'est plus déclarée dans `tauri.conf.json` : elle est construite dans `setup()` avec
  `WindowBuilder` puis `Window::add_child` (feature `unstable`, cf. analyse du jalon). Tout le code
  qui touche à ces API est isolé dans **un seul module**, `src-tauri/src/browser.rs`.
- Le label `tab-1` prépare la branche `tabs` (labels `tab-<n>`).
- Page de départ : `about:blank` (aucun appel réseau au lancement).
- Redimensionnement : sur `WindowEvent::Resized`, `set_bounds` sur les deux webviews
  (`auto_resize` étire proportionnellement, ce qui déformerait la barre).

### Barre d'adresse → Rust : 4 commandes Tauri

| Commande | Rôle |
|---|---|
| `navigate(input: String)` | Analyse le texte avec `quill-core`, puis `tab-1.navigate(url)` |
| `go_back()` / `go_forward()` | `history.back()` / `history.forward()` exécuté dans `tab-1` (Tauri n'a pas d'API native pour ça) |
| `reload()` | `Webview::reload()` |

- Chaque commande est ajoutée à `APP_COMMANDS` dans `build.rs` **et** autorisée une par une dans
  `src-tauri/capabilities/ui.json`, liée au seul webview `"ui"` (champ `webviews`, pas `windows`).
- Toute entrée est validée en Rust (longueur max 2 048 caractères, schéma). Les erreurs renvoyées
  au JS sont un enum sérialisable (`AddressError`), sans URL ni chemin.

### Rust → barre d'adresse : `eval` d'un JSON

Quand la page change, Rust appelle dans le webview `ui` : `window.quillUi.update(<json>)`, où
`<json>` est produit par `serde_json` (URL et titre sont donc correctement échappés). Côté JS,
les valeurs sont posées avec `.value` / `.textContent`, jamais `innerHTML`.

Alternative écartée : les événements Tauri (`emit` / `listen`). Sans npm, le JS de l'UI n'a pas
la bibliothèque `@tauri-apps/api` ; `withGlobalTauri: true` la fournirait, mais Tauri l'injecte
alors **aussi dans les pages web visitées** (vérifié dans `manager/webview.rs`), ce qui élargit la
surface exposée au contenu hostile. `eval` n'a besoin d'aucune permission supplémentaire.

Pour appeler les commandes, `ui/app.js` utilise `window.__TAURI_INTERNALS__.invoke`, que Tauri
injecte toujours (c'est ce qu'utilise `@tauri-apps/api` en interne), via une petite fonction
`invoke` de 5 lignes.

### Événements de la page (`tab-1`)

| Hook Tauri | Ce que fait Quill |
|---|---|
| `on_navigation` | Autorise seulement `http`, `https` et `about:blank`. Bloque l'origine de Quill (`tauri.localhost`, `tauri://`) et tout autre schéma |
| `on_page_load` | Envoie l'URL courante à la barre ; état "chargement" pendant `Started` |
| `on_document_title_changed` | Titre de la fenêtre et de la barre |
| `on_new_window` (popups, `target=_blank`) | **Refusé** dans cette branche (log debug avec le domaine seul). La branche `tabs` les ouvrira en onglet |
| `on_download` | **Refusé** (téléchargements hors jalon 1) |

## Logique pure : `quill-core/src/address.rs`

```rust
pub fn resolve(input: &str, engine: SearchEngine) -> Result<Url, AddressError>
```

Règles, dans l'ordre :
1. Texte nettoyé (`trim`). Vide ou plus de 2 048 caractères : erreur.
2. Contient `://` ou commence par un schéma connu (`javascript:`, `file:`, `data:`...) :
   accepté seulement si `http` ou `https`, sinon `AddressError::SchemeNotAllowed`.
3. Pas d'espace et ressemble à un hôte : `localhost[:port]`, une IPv4/IPv6, ou un nom avec un
   point dont le dernier morceau est alphabétique (`exemple.fr`, pas `1.5`) : URL avec `https://`,
   sauf `localhost` et `127.0.0.1` en `http://` (serveurs de dev sans TLS).
4. Sinon : recherche `https://duckduckgo.com/?q=<texte encodé>`.

`SearchEngine` est un enum avec une seule valeur (`DuckDuckGo`) pour préparer les réglages.
Environ 20 tests unitaires couvrent ces cas.

## Fichiers touchés

| Fichier | Changement |
|---|---|
| `crates/quill-core/Cargo.toml` | + `url`, `thiserror`, `serde` |
| `crates/quill-core/src/lib.rs`, `address.rs` | Module `address` + tests |
| `src-tauri/Cargo.toml` | `tauri` avec feature `unstable` ; + `serde`, `serde_json`, `thiserror`, `url` |
| `src-tauri/build.rs` | `APP_COMMANDS` = les 4 commandes |
| `src-tauri/capabilities/ui.json` | Nouveau : webview `ui`, 4 permissions `allow-*` |
| `src-tauri/tauri.conf.json` | Retrait du bloc `windows` (fenêtre créée en Rust) |
| `src-tauri/src/main.rs` | `setup()` qui appelle `browser::open_main_window`, enregistrement des commandes |
| `src-tauri/src/browser.rs` | Nouveau : fenêtre, 2 webviews, hooks, redimensionnement, envoi d'état à l'UI |
| `src-tauri/src/commands.rs` | Nouveau : les 4 commandes, fines, qui appellent `quill-core` et `browser` |
| `ui/index.html`, `ui/style.css`, `ui/app.js` | Barre : 3 boutons + champ d'adresse |
| `README.md` | Statut et capture mis à jour |

## Dépendances ajoutées (à valider)

| Crate | Où | Pourquoi | Poids |
|---|---|---|---|
| `url` 2 | core, app | Analyse d'URL fiable (WHATWG) | Déjà dans l'arbre via Tauri |
| `thiserror` 2 | core, app | Types d'erreur (CLAUDE.md) | Déjà dans l'arbre |
| `serde` 1 (derive) | core, app | Sérialiser les erreurs et l'état envoyé à l'UI | Déjà dans l'arbre |
| `serde_json` 1 | app | Encoder l'état pour `eval` | Déjà dans l'arbre |

Aucune crate nouvelle dans `Cargo.lock` : toutes y sont déjà via Tauri.

## Risques

| Risque | Parade |
|---|---|
| Focus clavier WebView2 entre deux webviews (cliquer dans la barre ne donne pas le focus) | C'est l'objet de la preuve de concept ; si bloquant, `set_focus` explicite au clic, sinon arrêt et rapport |
| Une page hostile redéfinit `history.back` : le bouton précédent ne fait plus rien | Gênant, pas dangereux ; noté, à revoir si Tauri expose une API native |
| Les changements d'URL des sites « SPA » (`pushState`) ne déclenchent pas `on_page_load` : la barre peut afficher une URL en retard | Accepté pour cette branche, noté pour plus tard |
| `__TAURI_INTERNALS__` est une API interne de Tauri | Utilisée seulement dans `ui/app.js`, isolée dans une fonction ; à surveiller à chaque mise à jour de Tauri |
| Fuite d'URL dans les logs | Seul le domaine est logué, en `debug` |

## Vérification

En Remote Control sur le PC (`G:\Projects\quill`) : `fmt`, `clippy -D warnings`, `test`, `deny`,
`cargo tauri build`, puis `cargo tauri dev` avec une checklist manuelle (critères 1 à 5) et des
captures d'écran. Puis relecture en 3 passes et gate 2. La CI doit être verte sur la PR.

## Hors périmètre

Plusieurs onglets, popups en onglet, historique, raccourcis clavier (Ctrl+L, Alt+←), autocomplétion,
favicons, indicateur HTTPS, bouton stop, page d'accueil, réglage du moteur de recherche, détection
`pushState`.

## Écarts validés (gate 2)

- `src-tauri` n'ajoute pas la crate `url` : le code utilise `tauri::Url`, réexport du même type
  (`url` 2.5.9, déjà dans l'arbre).
- Le filtre de navigation de `tab-1` bloque **tous** les sous-domaines `*.localhost` (Tauri y sert
  l'interface, `tauri.localhost`, et l'IPC, `ipc.localhost`). `localhost` lui-même reste autorisé.
- `user@hôte` n'est pas pris pour une adresse : il part en recherche (domaines déguisés).
- Les fichiers `src-tauri/permissions/autogenerated/*.toml`, générés par `tauri-build`, sont
  commités.
- Durcissement : le titre (512 caractères) et l'URL (2 048 caractères) envoyés par la page sont
  tronqués avant d'aller vers la fenêtre et la barre (`MAX_TITLE_CHARS`, `MAX_URL_CHARS`, coupe
  sur une frontière de caractère).
- Durcissement : le webview `ui` a son propre `on_navigation`, qui n'autorise que l'interface
  locale de Quill (`http(s)://tauri.localhost`, `tauri://localhost`, et `devUrl` en build debug).