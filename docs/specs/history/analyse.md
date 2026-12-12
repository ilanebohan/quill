# Analyse : branche `ilanebohan/feature/history`

> État : **gate 1 validée** ("go", 2026-12-12, avec les 4 recommandations, dont l'ajout de `rusqlite`).
> **Gate 2 validée** (2026-12-12), sans test manuel complet (choix d'Ilane) : voir « Écarts validés ». Taille **M/L** : première dépendance qui compile du C
> (SQLite) et premières données écrites sur le disque de l'utilisateur.
> Rédigée le 2026-12-12 à partir de `main` (`ba76236`, onglets mergés). Version de `rusqlite`
> vérifiée sur crates.io le 2026-12-12.

## Objectif

Quill garde un **historique local** des pages visitées, consultable et effaçable, et ne l'envoie
nulle part. L'utilisateur l'ouvre depuis la barre, cherche dedans, rouvre une page, supprime une
entrée ou tout l'historique. Au-delà de 90 jours, les entrées sont purgées toutes seules (décision du
jalon).

**Terminé veut dire** (critères vérifiables) :
1. Chaque page `http`/`https` chargée dans un onglet crée une entrée (URL, titre, date). Le titre
   arrive après le chargement : il complète l'entrée déjà créée.
2. Ne sont **pas** enregistrés : `about:blank`, les rechargements de la même URL dans le même
   onglet, les navigations refusées. Le `utilisateur:motdepasse@` éventuel d'une URL est retiré
   avant écriture.
3. Un bouton "Historique" dans la barre (et Ctrl+H quand le focus est dans la barre) ouvre un
   panneau qui recouvre la zone de page : liste de la plus récente à la plus ancienne, par
   paquets de 50 ("Afficher plus").
4. Un champ de recherche filtre sur l'URL et le titre (sans tenir compte de la casse, `%` et `_`
   traités comme du texte).
5. Cliquer une entrée l'ouvre dans l'onglet actif et ferme le panneau. Échap ou le bouton ferme le
   panneau et réaffiche la page, sans la recharger.
6. Une croix supprime une entrée ; "Tout effacer" vide l'historique après une confirmation **dans
   le panneau** (pas de `confirm()` du navigateur). Après effacement, les données ne restent pas
   lisibles dans le fichier de la base (`secure_delete`).
7. Au démarrage, les entrées de plus de 90 jours sont supprimées.
8. Si la base ne peut pas être ouverte (fichier corrompu, disque plein), Quill démarre quand même :
   l'historique est désactivé et le panneau le dit.
9. Les pages visitées n'ont toujours aucun accès à l'IPC : `invoke('history_list')` depuis un onglet
   est refusé.
10. Les 4 vérifications, `cargo tauri build` et la CI passent.

## Ce qui existe

- `browser.rs` : `on_tab_page_load` reçoit chaque chargement (`Started` / `Finished`) avec l'URL ;
  `on_tab_title_changed` reçoit le titre. L'état des onglets est dans `Mutex<Tabs>`, et un
  `ViewLock` sérialise les changements de vue.
- La barre (`ui`, 80 px) est un webview **dessous** les onglets : un panneau HTML dans `ui` ne
  peut pas passer par-dessus une page, il faut agrandir `ui` et cacher l'onglet actif.
- 7 commandes, toutes limitées au webview `ui` par `capabilities/ui.json` et `APP_COMMANDS`.

## Approche retenue

### 1. Dépendance : `rusqlite` 0.44 avec la feature `bundled` (à valider)

| Point | Valeur |
|---|---|
| Version | 0.44.0, publiée le 2026-12-10, Rust 1.89 minimum (on est en 1.100) |
| Licence | MIT (`rusqlite` et `libsqlite3-sys` 0.41) ; SQLite lui-même est dans le domaine public |
| Maintenance | Projet très actif (sortie toutes les 2 à 4 semaines), 187 millions de téléchargements |
| Nouvelles crates | `rusqlite`, `libsqlite3-sys`, `fallible-iterator`, `fallible-streaming-iterator`, `smallvec`, `bitflags` (déjà là via Tauri), et `cc` à la compilation |
| `bundled` | Compile SQLite (C) dans le binaire : même version partout, rien à installer. Coût : environ 1 Mo de binaire et 20 à 30 s de première compilation. Le compilateur C est déjà là (MSVC sur le PC, gcc en CI) |
| `unsafe` | Dans `rusqlite` seulement (c'est une liaison vers du C) ; notre `unsafe_code = "forbid"` ne s'applique qu'à nos crates et reste intact |

Alternative écartée, déjà tranchée au jalon : `tauri-plugin-sql` (donne du SQL au JavaScript) et un
fichier JSON (tout relire à chaque visite).

### 2. Le stockage dans `quill-core` : `history.rs`

Le module reste testable sans webview : les tests utilisent une base **en mémoire**
(`Connection::open_in_memory`), et l'heure est passée en paramètre (pas d'horloge réelle dans les
tests, comme pour la limite des popups).

```sql
CREATE TABLE history_entries (
  id         INTEGER PRIMARY KEY,
  url        TEXT    NOT NULL,
  title      TEXT    NOT NULL DEFAULT '',
  visited_at INTEGER NOT NULL          -- millisecondes depuis 1970 (UTC)
);
CREATE INDEX history_by_date ON history_entries (visited_at DESC, id DESC);
PRAGMA user_version = 1;               -- version du schéma, pour les migrations futures
```

| Fonction | Rôle |
|---|---|
| `History::open(path)` / `open_in_memory()` | Ouvre la base, crée le schéma, active `secure_delete` |
| `record(url, now) -> EntryId` | Ajoute une visite (URL déjà nettoyée et plafonnée) |
| `set_title(id, title)` | Complète le titre d'une entrée |
| `list(query, before, limit)` | Page de résultats, la plus récente d'abord. `before` = curseur (date, id) de la dernière entrée vue : pas de `OFFSET`, la page suivante reste rapide même avec beaucoup d'entrées |
| `delete(id)`, `clear()` | Suppression d'une entrée, de tout |
| `purge_older_than(cutoff)` | Purge des entrées trop vieilles |

- Toutes les requêtes ont des **paramètres liés** (`?1`, `?2`) : jamais de texte collé dans du SQL.
- Recherche : `LIKE ?1 ESCAPE '\'` sur l'URL et le titre, avec `%`, `_` et `\` échappés dans le texte
  tapé. Requête bornée à 200 caractères, page bornée à 50 entrées, côté Rust.
- Nettoyage d'URL (`sanitize_url`, testé) : seuls `http`/`https`, identifiants `user:pass@` retirés,
  plafond de 2 048 caractères comme pour les onglets. Le reste (chemin, paramètres, `#ancre`) est
  gardé, comme dans les autres navigateurs.
- Erreurs : `HistoryError` (`thiserror`), jamais de chemin ni d'URL dans le message envoyé à
  l'interface.

### 3. Branchement côté Tauri

- **Emplacement** : `app_data_dir()/history.sqlite3`. Sous Windows c'est
  `%APPDATA%\io.github.ilanebohan.quill\` : c'est le dossier de données de l'utilisateur, pas
  celui du projet, donc sur C:. Le fichier reste petit (quelques Mo pour des milliers de visites).
- **Partage** : une seule connexion dans `Mutex<Option<History>>` géré par Tauri (`None` si la base
  n'a pas pu s'ouvrir, critère 8). *Idiome* : `Option` dit "peut-être absente" sans valeur
  spéciale ; le `Mutex` garantit qu'un seul thread utilise la connexion à la fois.
- **Jamais sur le thread principal ni dans un hook** : chaque accès disque passe par
  `tauri::async_runtime::spawn_blocking` (règle async de CLAUDE.md). Les hooks de page ne font que
  lancer la tâche, ils n'attendent pas.
- **Enregistrement** : sur `PageLoadEvent::Finished` d'un onglet, si l'URL est `http`/`https` et
  différente de la dernière URL enregistrée **pour cet onglet** (pas de doublon au rechargement).
  L'id de l'entrée est gardé dans le modèle de l'onglet (`Tab::last_visit`), pour que
  `on_tab_title_changed` complète le bon titre. Le titre déjà connu au moment du chargement est
  écrit tout de suite.
- **Purge à 90 jours** : une fois au démarrage, dans une tâche `spawn_blocking` (ne retarde pas
  l'ouverture de la fenêtre).
- **Limite connue** : les sites qui changent d'URL sans recharger la page (`history.pushState`,
  certaines applications web) ne déclenchent pas `on_page_load` : ces changements ne sont pas
  enregistrés au jalon 1.

### 4. Le panneau d'historique

Décidé au jalon : les pages internes s'affichent dans le webview `ui`, jamais dans un onglet de
contenu (aucun onglet n'a besoin d'une capability).

- Ouvrir le panneau : Rust agrandit `ui` à toute la fenêtre et cache l'onglet actif (sous le
  `ViewLock`, comme un changement d'onglet). Fermer : `ui` reprend ses 80 px et l'onglet actif
  réapparaît, sans rechargement. Changer d'onglet ferme le panneau. Le redimensionnement de la
  fenêtre respecte l'état ouvert/fermé.
- HTML/CSS/JS sans framework, construit avec `textContent` (titres et URL viennent des pages
  visitées). Les URL affichées ne sont pas des liens `<a href>` : un clic appelle `navigate`, qui
  revalide l'adresse en Rust.
- Date affichée en heure locale (`Intl.DateTimeFormat` du navigateur, rien à ajouter).

### 5. Commandes Tauri

| Commande | Rôle |
|---|---|
| `history_panel(open: bool)` | Ouvre ou ferme le panneau (`async`, touche aux webviews) |
| `history_list(query: Option<String>, before: Option<Cursor>)` | Une page de 50 entrées au plus (`async` + `spawn_blocking`) |
| `history_delete(id: i64)` | Supprime une entrée |
| `history_clear()` | Vide l'historique |

- Les 4 vont dans `APP_COMMANDS` (`build.rs`) et sont autorisées une par une dans
  `capabilities/ui.json`, toujours `"webviews": ["ui"]`.
- Rouvrir une entrée réutilise la commande `navigate` existante (pas de nouvelle commande).
- `CommandError` gagne `history_unavailable` (base non ouverte) et `history` (échec d'une requête),
  sans détail.

### 6. Fichiers touchés

| Fichier | Changement |
|---|---|
| `Cargo.toml` de `quill-core`, `Cargo.lock` | `rusqlite = { version = "0.44", features = ["bundled"] }` |
| `crates/quill-core/src/history.rs` | **Nouveau** : stockage, nettoyage d'URL, tests |
| `crates/quill-core/src/tabs.rs` | `last_visit` par onglet |
| `crates/quill-core/src/lib.rs` | `pub mod history;` |
| `src-tauri/src/history.rs` | **Nouveau** : ouverture de la base, purge, enregistrement des visites hors thread principal |
| `src-tauri/src/browser.rs` | Appel de l'enregistrement dans les hooks, ouverture/fermeture du panneau, mise en page |
| `src-tauri/src/commands.rs`, `main.rs`, `build.rs`, `capabilities/ui.json` | 4 commandes |
| `src-tauri/permissions/autogenerated/` | 4 fichiers générés |
| `ui/index.html`, `ui/style.css`, `ui/app.js` | Bouton, panneau, recherche, confirmation |
| `deny.toml` | Seulement si `cargo deny` refuse une licence (normalement non) |
| `README.md`, `docs/images/history.png` | Ligne Historique, capture |

## Décisions à valider

| # | Question | Recommandation |
|---|---|---|
| 1 | Ajouter `rusqlite` 0.44 (`bundled`) | **Oui**, déjà prévu au jalon ; détails section 1 |
| 2 | Que garder de l'URL | **Tout sauf `user:pass@`** : les paramètres sont utiles (une recherche DuckDuckGo se retrouve dans l'historique, comme ailleurs) |
| 3 | Quand purger les 90 jours | **Au démarrage seulement** : simple, et Quill est rarement ouvert plus d'un jour d'affilée |
| 4 | Confirmation de "Tout effacer" | **Oui, dans le panneau** (deux clics) |

## Risques

| Risque | Impact | Parade |
|---|---|---|
| Accès disque qui gèle l'interface | Moyen | `spawn_blocking` partout, jamais d'accès dans un hook ni sur le thread principal |
| Injection SQL par une URL ou un titre hostile | Critique | Paramètres liés uniquement ; test avec un titre `'); DROP TABLE ...` |
| Titre ou URL hostile affiché dans le panneau | Critique | `textContent` seulement, pas de `<a href>` ; test manuel avec une page au titre `<img onerror>` |
| Fuite d'IPC vers une page | Critique | Capability inchangée hors des 4 commandes sur `ui` ; test d'isolation refait |
| Historique effacé mais lisible sur le disque | Moyen (vie privée) | `PRAGMA secure_delete = ON` ; journal SQLite par défaut (pas de WAL, dont le fichier garde des copies) |
| Base corrompue au démarrage | Moyen | Quill démarre sans historique, log `warn` sans chemin, panneau "historique indisponible" |
| Panneau et changement d'onglet simultanés | Moyen | Même `ViewLock` que les onglets |
| Compilation de SQLite plus lente en CI | Faible | Cache `rust-cache` déjà en place |
| RAM | Faible | Lecture par pages de 50, rien n'est gardé en mémoire côté Rust ; cache SQLite par défaut (2 Mo max) |

## Comment ce sera vérifié

- Tests `quill-core::history` (base en mémoire) : enregistrement et ordre, titre complété,
  pagination par curseur sans doublon ni trou, recherche insensible à la casse, `%`/`_` traités
  comme du texte, titre hostile stocké tel quel sans casser la table, suppression, effacement,
  purge à 90 jours (heure passée en paramètre), version du schéma, `sanitize_url` (identifiants
  retirés, schémas refusés, plafond).
- Tests `tabs.rs` : `last_visit` (pas de doublon au rechargement, remis à zéro sur nouvelle URL).
- Sur le PC (Remote Control, `G:\Projects\quill`) : les 4 commandes de vérification,
  `cargo tauri build`, puis les critères 1 à 9 à la main avec toi, dont une page de test locale au
  titre hostile et le test d'isolation IPC.
- CI verte sur la PR.

## Écarts validés

Constatés pendant le dev et la relecture, validés à la gate 2 :

- **Écrivain de titre par onglet** : la relecture (passe justesse) a trouvé un bloquant, une page qui
  change de titre en boucle lançait une tâche et une écriture disque à chaque changement. Correction :
  un seul écrivain par onglet, qui écrit le titre actuel au plus une fois toutes les 500 ms. Ajout de
  `VisitNumber` (numéro de visite par onglet) pour ne pas mélanger deux visites de la même URL
  (A, puis B, puis A).
- **Dépendances réelles** : en plus de celles listées en section 1, la feature `cache` de `rusqlite`
  (active par défaut) ajoute `hashlink`, `hashbrown` et `foldhash` ; à la compilation, `vcpkg` et
  `pkg-config`. `sqlite-wasm-rs` et `rsqlite-vfs` sont dans le `Cargo.lock` mais ne sont pas compilés
  sous Windows. `cargo deny check` passe.
- **Non vérifié à la main** (seulement par les tests unitaires ou la relecture) : isolation IPC
  (`invoke('history_list')` depuis un onglet), page au titre hostile, « Tout effacer » dans l'app,
  base corrompue au démarrage, purge réelle à 90 jours. Pas de capture `docs/images/history.png`.
- **Limites connues** : la recherche n'ignore la casse que pour l'ASCII (« été » ne trouve pas
  « ÉTÉ ») ; pas de plafond sur le nombre d'entrées (seule la purge à 90 jours borne la base).

## Hors périmètre

- Suggestions de l'historique dans la barre d'adresse pendant la frappe (bonne prochaine étape).
- Navigation privée, favoris, nombre de visites, favicons, import depuis un autre navigateur.
- Enregistrement des changements d'URL sans rechargement (`pushState`).
- Réglage de la durée de conservation (fixée à 90 jours).
