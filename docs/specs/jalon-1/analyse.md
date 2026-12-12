# Analyse du jalon 1 de Quill

> État : **gate 1 validée** par Ilane le 2026-12-12 ("Ok bon je suis toutes tes recommandations, ça
> me va"). Branche suivante : `ilanebohan/tech/ci`.
> Rédigée le 2026-12-12. Versions vérifiées sur crates.io et le dépôt Tauri à cette date.

## 1. Le besoin, reformulé

Obtenir un premier Quill utilisable au quotidien pour naviguer simplement, sur Windows d'abord :

1. **Onglets** : ouvrir, fermer, changer d'onglet, chacun avec son titre.
2. **Barre d'adresse** : taper une URL ou une recherche ; Quill devine lequel des deux. Boutons
   précédent, suivant, recharger.
3. **Historique** : les pages visitées sont enregistrées localement, consultables et effaçables.
4. **Module IA opt-in** : désactivé par défaut. L'utilisateur l'active, choisit un fournisseur
   (OpenAI, Anthropic, Gemini, Ollama en local), un modèle, et branche sa propre clé. Il peut alors
   envoyer une recherche à ce modèle et lire la réponse dans Quill.

Le dépôt ne contient aujourd'hui que `README.md`, `CLAUDE.md` et l'agent de relecture : tout est à
créer.

## 2. Choix du moteur : Tauri v2, confirmé avec une réserve

| Option | Pour | Contre | Verdict |
|---|---|---|---|
| **Tauri v2 + webview système** (WebView2 sur Windows) | Binaire léger, pas de Chromium embarqué, Rust, sécurité par capabilities, très actif (v2.13.0 du 28/11/2026) | Le multi-webview (indispensable pour les onglets) est derrière la feature `unstable` ; rendu différent selon l'OS | **Retenu** |
| Electron | Mature, Chromium identique partout | 100 à 200 Mo de RAM de base, JS/Node : contraire à l'objectif | Écarté |
| Tauri + CEF (Chromium embarqué, crate `cef` de tauri-apps) | Rendu identique partout | Expérimental, binaire de plus de 100 Mo, perd l'intérêt "sobre" | Écarté pour le jalon 1 |
| Servo | Moteur Rust, vision long terme | Pas encore assez complet pour du web quotidien | Plus tard |
| wry seul (la couche sous Tauri) | Moins de couches | On réécrit ce que Tauri donne (IPC sécurisé, capabilities, packaging) | Écarté |

**La réserve** : dans Tauri 2.13, `Window::add_child` (créer plusieurs webviews dans une fenêtre)
est compilé seulement avec `features = ["unstable"]`. "Unstable" veut dire que l'API peut changer
entre versions mineures, pas qu'elle plante : c'est ce qu'utilisent les navigateurs construits sur
Tauri. Parade : épingler la version exacte de Tauri (`=2.13.x`) et isoler tout le code qui manipule
les webviews dans un seul module, pour qu'un changement d'API ne touche qu'un fichier.

L'API Tauri contient déjà ce qu'il faut pour un navigateur (vérifié dans le code source) :
`on_navigation` (autoriser ou bloquer une navigation), `on_page_load`, `on_document_title_changed`,
`on_new_window` (popups), `on_download`, `navigate`, `reload`, `show`, `hide`, `set_bounds`,
`incognito`, `data_directory`.

## 3. Architecture proposée

### 3.1 Une fenêtre, plusieurs webviews

```
┌──────────────────────── Fenêtre "main" ─────────────────────────┐
│ webview "ui" : barre d'onglets + barre d'adresse (HTML local)   │  ← a des capabilities
├──────────────────────────────────────────────────────────────────┤
│ webview "tab-1" (visible)   │ "tab-2" (cachée) │ "tab-3" (cachée)│  ← AUCUNE capability
│ contenu web navigué         │                  │                 │
└──────────────────────────────────────────────────────────────────┘
```

- **`ui`** : l'interface de Quill, en fichiers locaux, seule autorisée à appeler les commandes Tauri.
- **Un webview enfant par onglet**, labels `tab-<n>`. Seul l'onglet actif est visible, les autres
  sont cachés (`hide`). Tous partagent le même dossier de données WebView2, donc le même processus
  navigateur : c'est ce qui garde la RAM basse par rapport à une fenêtre par onglet.
- **Pages internes** (historique, réglages IA, réponse IA) : affichées dans le webview `ui` (un
  panneau qui recouvre la zone de contenu), pas dans un onglet. Ainsi aucun onglet de contenu n'a
  jamais besoin d'une capability.
- Le Rust est la source de vérité de l'état des onglets ; l'UI reçoit des événements
  (`tab-updated`, `tab-closed`...) et envoie des commandes (`tab_open`, `tab_navigate`...).

### 3.2 Découpage du code

```
quill/
├── Cargo.toml              # workspace + [workspace.lints]
├── rust-toolchain.toml     # stable épinglée
├── clippy.toml, deny.toml
├── crates/quill-core/      # logique pure, testable sans webview ni réseau réel
│   ├── address.rs          # URL ou recherche ? normalisation
│   ├── tabs.rs             # modèle des onglets (ouvrir, fermer, activer, ordre)
│   ├── history.rs          # stockage SQLite de l'historique
│   └── ai/                 # fournisseurs IA : construction des requêtes, lecture des réponses
└── src-tauri/              # l'application : commandes Tauri fines qui appellent quill-core
    ├── capabilities/ui.json
    └── src/ (main.rs, commands/, webviews.rs)
ui/                         # HTML/CSS/JS de l'interface, sans framework
```

Séparer `quill-core` suit la règle "logique métier séparée des commandes Tauri" et prépare un
éventuel passage à Servo : seul `src-tauri` en dépend.

### 3.3 Interface : HTML/CSS/JS sans framework

Proposition : pas de React/Svelte, pas de Node ni de bundler. L'interface tient en quelques fichiers
(barre d'onglets, barre d'adresse, 3 panneaux). Avantages : aucune dépendance npm à auditer, CSP
stricte facile, build 100 % `cargo`. Inconvénient : plus de code DOM à la main si l'UI grossit. On
pourra réévaluer au jalon 2.

## 4. Les points à trancher

### 4.1 Barre d'adresse : URL ou recherche

Règles dans `quill-core/address.rs`, testées unitairement :
- schéma explicite `http`/`https` : URL ; tout autre schéma (`file:`, `javascript:`, `data:`...)
  est refusé au jalon 1 ;
- pas d'espace et forme de domaine (`exemple.fr`, `localhost:3000`, IP) : URL, `https://` ajouté ;
- sinon : recherche sur le moteur configuré.

Moteur par défaut : **DuckDuckGo** (décision 1, section 12).

### 4.2 Historique : SQLite via `rusqlite`

| Option | Verdict |
|---|---|
| **`rusqlite` 0.44 (feature `bundled`)** côté Rust | **Retenu** : requêtes indexées, pas besoin de tout charger en RAM, SQLite compilé dans le binaire |
| `tauri-plugin-sql` | Écarté : expose du SQL au JavaScript, contraire au "ne jamais faire confiance au frontend" |
| Fichier JSON | Écarté : il faut tout relire et réécrire à chaque visite, la RAM grossit avec l'historique |

- Base dans le dossier de données de l'application (`app_data_dir`).
- Une table `history_entries (id, url, title, visited_at)` avec index sur `visited_at`.
- Pas enregistré : pages internes, `about:blank`, rechargements successifs de la même URL. Le
  `user:motdepasse@` éventuel d'une URL est retiré avant écriture.
- Lecture paginée (`LIMIT`), recherche par texte, effacement total ou par entrée.
- Accès disque via `spawn_blocking` (règle async) ; connexion partagée dans un `Mutex`
  (un verrou qui garantit qu'un seul thread écrit à la fois).
- Rétention : purge automatique au-delà de 90 jours (décision 3, section 12).

### 4.3 Clés API : trousseau du système via `keyring`

- `keyring` 4.2 (feature par défaut `v1`, API simple `Entry::new(service, compte)`) : sur Windows
  c'est le Gestionnaire d'identification. Service `quill`, compte = nom du fournisseur.
- La clé ne repasse **jamais** vers le JavaScript : l'UI peut l'enregistrer, la remplacer, la
  supprimer, et savoir si elle existe. Elle ne peut pas la relire.
- Fournisseur, modèle et activation du module (pas secrets) dans un petit fichier de réglages
  `settings.json` du dossier de données.

### 4.4 Module IA

- **Désactivé par défaut**. Tant qu'il l'est, aucune commande IA ne fait d'appel réseau.
- Appels faits **en Rust** avec `reqwest` (TLS rustls), jamais depuis le JavaScript : la clé reste
  côté Rust et la CSP de l'UI n'a pas à autoriser de domaine externe.
- Un trait `AiProvider` (un "contrat" que chaque fournisseur implémente) avec 4 implémentations :
  OpenAI, Anthropic (Messages API), Gemini (clé en en-tête `x-goog-api-key`, pas dans l'URL),
  Ollama (`http://localhost:11434`, sans clé, hôte limité à la boucle locale au jalon 1).
- Le modèle est saisi par l'utilisateur (champ texte avec une valeur proposée par fournisseur).
- Déclenchement **explicite** uniquement : un bouton "Demander à l'IA" à côté de la barre
  d'adresse envoie le texte tapé. Jamais d'envoi automatique, jamais d'envoi du contenu d'une page.
- Réponse affichée en **texte brut** (pas de HTML interprété) dans le panneau IA, avec le nom du
  fournisseur et du modèle. Pas de streaming au jalon 1.
- Erreurs typées (`thiserror`) : clé absente, clé refusée, quota, réseau, réponse illisible. Le
  message affiché ne contient ni la clé ni le corps brut de la réponse.
- Tests : construction de requête et lecture de réponse testées avec des JSON d'exemple, sans
  réseau.

## 5. Sécurité (section 6 de CLAUDE.md)

- `capabilities/ui.json` lié au seul webview `ui`, permissions listées une par une. Aucun fichier
  de capability pour `tab-*`, aucun bloc `remote`, aucun `"*"`.
- `on_navigation` des onglets bloque toute navigation vers l'origine locale de Quill
  (`tauri://localhost`, `http://tauri.localhost`) et les schémas non web : une page hostile ne peut
  pas se faire passer pour l'UI.
- **Test d'isolation obligatoire** dès la première branche qui ouvre un onglet : une page de test
  appelle `window.__TAURI_INTERNALS__.invoke(...)` et l'appel doit échouer.
- Popups (`on_new_window`) : ouverts dans un nouvel onglet Quill, jamais dans une fenêtre
  avec IPC. Téléchargements (`on_download`) : refusés au jalon 1.
- CSP de l'UI : `default-src 'self'`, aucun script distant.
- Commandes : toutes les entrées validées en Rust (URL analysée par `url`, longueur bornée,
  id d'onglet existant).
- Logs `tracing` : jamais d'URL complète (au plus le domaine en debug), jamais de clé.
- Aucun appel réseau émis par Quill lui-même hors navigation et IA explicite.

## 6. Mémoire et performance

- Onglets inactifs cachés, pas détruits, au jalon 1. La mise en veille des onglets (détruire le
  webview, garder l'URL) est notée pour le jalon 2.
- Historique jamais chargé en entier en RAM.
- **Mesure de référence** à la fin du jalon : RAM totale des processus Quill + WebView2 avec 1 puis
  10 onglets ouverts sur les mêmes sites, comparée à Edge. Script PowerShell fourni avec le jalon.
  Pas d'objectif chiffré inventé avant cette première mesure.

## 7. Dépendances proposées (validées une par une à la gate de chaque branche)

| Crate | Version | Rôle | Remarque |
|---|---|---|---|
| `tauri` (feature `unstable`) | 2.13 | App, webviews, IPC | Épinglée exactement |
| `tauri-build` | 2.x | Build | Imposé par Tauri |
| `serde`, `serde_json` | 1.x | Sérialiser commandes et réglages | Déjà tirés par Tauri |
| `thiserror` / `anyhow` | 2.x / 1.x | Erreurs (module / app) | Imposés par CLAUDE.md |
| `tracing`, `tracing-subscriber` | 0.1 / 0.3 | Logs | Imposés par CLAUDE.md |
| `url` | 2.x | Analyse d'URL | Déjà tirée par Tauri |
| `rusqlite` (`bundled`) | 0.44 | Historique | Compile SQLite (C), +1 Mo environ |
| `keyring` | 4.2 | Clés API | Branche IA seulement |
| `reqwest` (`rustls`, `json`) | 0.13 | Appels IA | Branche IA seulement |

Outils à installer sur le PC (pas des dépendances du projet) : `rustup` (stable, édition 2024),
Build Tools Visual Studio (MSVC), `cargo install tauri-cli --version "^2"`, `cargo install
cargo-deny`. WebView2 est déjà présent sur Windows 11. Node n'est pas nécessaire.

## 8. Découpage en branches

Chaque branche aura sa propre analyse courte et ses deux gates, comme le veut CLAUDE.md. Ordre
proposé, chaque étape laisse un navigateur qui se lance :

| # | Branche | Contenu | Taille |
|---|---|---|---|
| 1 | `ilanebohan/tech/bootstrap` | Workspace, toolchain, lints, `clippy.toml`, `deny.toml`, app Tauri qui ouvre une fenêtre vide, `quill-core` vide avec un test | M |
| 2 | `ilanebohan/tech/ci` | GitHub Actions : fmt, clippy, tests, `cargo deny` sur Windows et Linux | S/M |
| 3 | `ilanebohan/feature/address_bar` | Webview `ui` + **un** webview de contenu, barre d'adresse (URL/recherche), précédent/suivant/recharger, titre. Test d'isolation IPC | L |
| 4 | `ilanebohan/feature/tabs` | Plusieurs onglets : ouvrir, fermer, activer, popups en onglet, redimensionnement | M/L |
| 5 | `ilanebohan/feature/history` | SQLite, enregistrement des visites, panneau historique, recherche, effacement | M |
| 6 | `ilanebohan/feature/ai_settings` | Panneau réglages IA : activer, fournisseur, modèle, clé dans le trousseau | M |
| 7 | `ilanebohan/feature/ai_search` | Bouton "Demander à l'IA", 4 fournisseurs, panneau réponse | L |
| 8 | `ilanebohan/tests/memory_baseline` | Script de mesure RAM et premier relevé | S |

La branche 3 sert aussi de **preuve de concept** : si le multi-webview pose un problème bloquant sur
Windows (focus clavier, redimensionnement), on le découvre là, avant d'avoir construit le reste.

Les branches 5 et 6 ne dépendent pas l'une de l'autre et peuvent être faites dans n'importe quel
ordre.

## 9. Risques

| Risque | Impact | Parade |
|---|---|---|
| API `unstable` du multi-webview change | Moyen | Version de Tauri épinglée, code webview isolé dans un module |
| Raccourcis clavier (Ctrl+T, Ctrl+L) captés par la page quand elle a le focus | Moyen | Hors jalon 1 sauf via menu natif ; étudié à part |
| Bugs de focus WebView2 avec plusieurs webviews (issue wry #583) | Moyen | Découvert dès la branche 3 |
| Linux (WebKitGTK) se comporte autrement | Faible pour l'instant | CI Linux compile et teste `quill-core` ; tests manuels Windows seulement |
| Fuite d'IPC vers une page web | Critique | Pas de capability pour `tab-*`, blocage de l'origine locale, test d'isolation |
| Fuite de clé API (log, erreur, JS) | Critique | Clé jamais renvoyée au JS, erreurs nettoyées, pas de log du corps des requêtes |
| Apprentissage de Rust | Moyen | Code simple, idiomes expliqués, petites branches |

## 10. Comment ce sera vérifié

- Par branche : `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D
  warnings`, `cargo test --all-features`, `cargo deny check`, et `cargo tauri build` pour les
  branches qui touchent la config. Lancés en Remote Control sur le PC, sorties montrées.
- Logique (`address`, `tabs`, `history`, `ai`) couverte par des tests unitaires ; historique testé
  sur une base SQLite en mémoire.
- Une checklist de test manuel par branche (ouvrir tel site, fermer l'onglet actif, etc.).
- Relecture en 3 passes avec `quill-reviewer` à la fin de chaque branche.

## 11. Hors périmètre du jalon 1

Favoris, téléchargements, extensions, bloqueur de pubs, synchronisation, navigation privée,
mise en veille des onglets, glisser-déposer des onglets, raccourcis clavier complets, favicons,
autocomplétion de la barre d'adresse, réponse IA en streaming, résumé de page par l'IA, liste
automatique des modèles d'un fournisseur, installeur signé, mises à jour automatiques, macOS.

## 12. Décisions prises (gate 1, 2026-12-12)

Ilane a retenu toutes les recommandations :

1. Moteur de recherche par défaut : **DuckDuckGo**, changeable plus tard dans les réglages.
2. Interface **HTML/CSS/JS sans framework**, sans Node.
3. Historique **purgé automatiquement au-delà de 90 jours**, plus effacement manuel.
4. **Découpage en 8 branches** dans l'ordre de la section 8.
5. Cette analyse est commitée sur la première branche, `ilanebohan/tech/bootstrap`.

## 13. Piste notée pour plus tard : "connecter son compte" au lieu d'une clé API

Souhait d'Ilane : à terme, l'utilisateur connecte son compte Claude, ChatGPT ou Gemini au lieu de
coller une clé. État vérifié le 2026-12-12 :

| Fournisseur | Connexion par compte possible ? | Source |
|---|---|---|
| ChatGPT | **Oui** depuis octobre 2026 : "Sign in with ChatGPT" avec usage du forfait Plus/Pro. Ouvert sans validation aux outils open source qui tournent en local. OAuth 2.0 + PKCE, redirection en boucle locale (`127.0.0.1`), API Responses, plafond hebdomadaire réglé par l'utilisateur | Sources secondaires (WorkOS, Flavio Copes) ; article d'aide OpenAI non lu |
| Claude | **Non** : depuis février 2026, Anthropic interdit d'utiliser l'authentification d'un abonnement Pro/Max dans une application tierce. Clé API seulement | Presse (The Register, WinBuzzer, 02/2026) |
| Gemini | **Partiel** : l'API Gemini accepte OAuth Google, mais ça consomme un quota de projet Google Cloud, pas l'abonnement Gemini grand public (à confirmer) | Doc `ai.google.dev/gemini-api/docs/oauth` |

Conséquence pour le jalon 1 : rien ne change. Le trait `AiProvider` sépare déjà "comment on
s'authentifie" de "comment on appelle le modèle", donc "Sign in with ChatGPT" pourra s'ajouter
comme une deuxième méthode d'authentification pour OpenAI au jalon 2, avec repli sur la clé API.
