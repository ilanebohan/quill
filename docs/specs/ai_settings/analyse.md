# Analyse : branche `ilanebohan/feature/ai_settings`

> État : **gate 2 validée** (2026-12-12), test manuel interrompu après les critères 1 à 3 (choix d'Ilane). Gate 1 validée ("GO avec les recommandations", 2026-12-12, dont l'ajout de `keyring`). Taille **M** : un panneau de plus, des réglages sur disque, et
> la première manipulation de secrets (les clés API).
> Rédigée le 2026-12-12 à partir de `main` (`34cacd4`, historique mergé). Version et API de
> `keyring` vérifiées dans le code source de la 4.2.0 (crates.io, 2026-12-12).

## Objectif

Un panneau **Réglages IA** permet d'activer le module IA (désactivé par défaut), de choisir un
fournisseur (OpenAI, Anthropic, Gemini, Ollama en local) et un modèle, et d'enregistrer une clé API
**dans le trousseau du système** (Gestionnaire d'identification sous Windows). Cette branche ne fait
**aucun appel réseau** : l'envoi de questions arrive avec la branche suivante, `ai_search`.

**Terminé veut dire** (critères vérifiables) :
1. Au premier lancement, le module est désactivé. Aucune clé n'est demandée.
2. Un bouton "Réglages" dans la barre (engrenage) ouvre le panneau, comme celui de l'historique.
3. Activer le module affiche une fois un avertissement clair : "quand tu poses une question, son
   texte part chez le fournisseur choisi ; rien n'est envoyé sans action de ta part".
4. Le fournisseur se choisit dans une liste ; le modèle est un champ texte prérempli avec une
   valeur proposée par fournisseur. Les réglages survivent à un redémarrage.
5. Enregistrer une clé : elle apparaît dans le Gestionnaire d'identification Windows (cible
   `quill`, compte = fournisseur). Le champ se vide après l'enregistrement. Le panneau affiche
   seulement "clé enregistrée" ou "aucune clé" : **la clé ne revient jamais vers l'interface**.
6. "Supprimer la clé" l'efface du trousseau. Ollama n'a pas de clé (le champ est masqué).
7. La clé n'apparaît ni dans `settings.json`, ni dans les logs, ni dans un message d'erreur.
8. Les pages visitées n'ont aucun accès aux nouvelles commandes (test d'isolation IPC).
9. Les 4 vérifications, `cargo tauri build` et la CI passent.

## Ce qui existe

- Le panneau d'historique : `set_history_panel(open)` agrandit `ui` et cache l'onglet actif sous le
  `ViewLock`, avec un `AtomicBool` pour l'état ouvert. La commande `history_panel(open: bool)`.
- `app_data_dir()` sert déjà pour la base d'historique ; `serde_json` est déjà une dépendance.
- 11 commandes, toutes limitées au webview `ui`.

## Approche retenue

### 1. Dépendance : `keyring` 4.2 (feature par défaut `v1`), dans `src-tauri` seulement (à valider)

| Point | Valeur |
|---|---|
| Version | 4.2.0 (29/08/2026), Rust 1.88 minimum, licence MIT OR Apache-2.0, 48 millions de téléchargements, maintenu par l'Open Source Cooperative |
| API utilisée | `Entry::new("quill", fournisseur)`, `set_password`, `get_password` (pour savoir si une clé existe), `delete_credential`. C'est tout |
| Ce qu'elle tire | `keyring-core` + le magasin de chaque OS : `windows-native-keyring-store` sous Windows, `zbus-secret-service-keyring-store` sous Linux (compilé seulement par la CI), Keychain sous macOS |
| `unsafe` | Dans les crates du trousseau (appels à l'API Windows), pas dans les nôtres |

Alternative écartée : `keyring-core` + `windows-native-keyring-store` directement. Le README de
`keyring` le conseille aux applications qui veulent choisir leurs magasins, et ça éviterait `zbus`
sous Linux. Mais il faudrait écrire nous-mêmes l'initialisation de chaque magasin par OS ; `v1`
le fait en une ligne, et Linux n'est pour l'instant compilé que par la CI. On pourra y revenir si
Quill vise Linux.

### 2. La logique dans `quill-core` : `ai_settings.rs` (pas de dépendance nouvelle)

```rust
pub enum Provider { OpenAi, Anthropic, Gemini, Ollama }   // sérialisé "openai", "anthropic"...
pub struct AiSettings { enabled: bool, provider: Provider, model: Model }  // enabled = false par défaut
pub struct Model(String);   // newtype validé : 1 à 100 caractères, lettres, chiffres, . _ - : /
pub struct ApiKey(String);  // newtype validé : 8 à 512 caractères imprimables, sans espace
```

- `ApiKey` n'implémente **ni `Debug` affichant la valeur, ni `Serialize`** : impossible de l'écrire
  par erreur dans un log, un JSON ou un message d'erreur. Son `Debug` affiche `ApiKey(***)`.
  *Idiome* : en Rust, on peut écrire soi-même `impl Debug` au lieu de le dériver ; c'est ce qui
  permet de masquer la valeur.
- Le stockage des clés passe par un **trait** `SecretStore` (`set`, `has`, `delete`). *Idiome* : un
  trait est un contrat ; le vrai trousseau l'implémente dans `src-tauri`, et les tests utilisent une
  fausse version en mémoire. Ainsi les tests ne touchent jamais au vrai trousseau (ni sur le PC, ni
  en CI).
- Modèle proposé par fournisseur : une constante par fournisseur, **à vérifier sur la doc de chaque
  fournisseur pendant le dev** (les noms de modèles changent souvent), simple valeur par défaut que
  l'utilisateur peut changer.
- Ollama n'a pas de clé : `Provider::needs_key()` le dit.

### 3. Réglages sur disque : `settings.json`

- Dans `app_data_dir()`, à côté de `history.sqlite3`. Contenu : `enabled`, `provider`, `model`.
  **Jamais de clé.**
- Écriture **atomique** : on écrit `settings.json.tmp` puis on le renomme, pour qu'un arrêt brutal
  ne laisse pas un fichier à moitié écrit.
- Fichier absent, illisible ou invalide : on repart des valeurs par défaut (module désactivé) et on
  logue un `warn` sans chemin. Par sécurité, un fichier invalide ne peut jamais activer le module.
- Lecture au démarrage, gardée en mémoire dans un `Mutex<AiSettings>` ; disque et trousseau toujours
  via `spawn_blocking`.

### 4. Panneaux : un seul mécanisme pour l'historique et les réglages

Le `AtomicBool history_panel` devient un enum `Panel { None, History, Settings }` (dans un
`Mutex`, sous le `ViewLock` existant), et la commande `history_panel(open)` est remplacée par
**`set_panel(panel: "history" | "settings" | null)`**. Ouvrir un panneau remplace l'autre ;
changer d'onglet ferme le panneau, comme aujourd'hui. C'est un petit refactor du code d'historique,
fait pour ne pas dupliquer la logique d'affichage.

### 5. Commandes Tauri

| Commande | Rôle |
|---|---|
| `set_panel(panel)` | Remplace `history_panel` (voir 4) |
| `ai_settings_get()` | Renvoie `enabled`, `provider`, `model`, et pour chaque fournisseur `has_key: bool`. **Jamais la clé** |
| `ai_settings_set(enabled, provider, model)` | Valide puis enregistre `settings.json` |
| `ai_key_set(provider, key)` | Valide puis range la clé dans le trousseau |
| `ai_key_delete(provider)` | Supprime la clé du trousseau |

- La clé voyage **une seule fois** de l'interface vers Rust (au moment où l'utilisateur la colle),
  par l'IPC local de Quill. Rust ne la renvoie jamais. Il n'existe aucune commande pour la lire.
- Les 4 nouvelles commandes vont dans `APP_COMMANDS` et dans `capabilities/ui.json` une par une
  (toujours `"webviews": ["ui"]`) ; `allow-history-panel` est remplacée par `allow-set-panel`.
- `CommandError` gagne `invalid_setting` (avec la raison : modèle trop long, caractère interdit...)
  et `keyring` (trousseau indisponible ou refus), sans détail système.

### 6. Interface

- Bouton engrenage dans la barre ; panneau construit avec `textContent`.
- Champ de clé de type `password`, `autocomplete="off"`, vidé après l'envoi, jamais rempli par Rust.
- Interrupteur "Activer l'IA" avec l'avertissement du critère 3 la première fois.

### 7. Fichiers touchés

| Fichier | Changement |
|---|---|
| `src-tauri/Cargo.toml`, `Cargo.lock` | `keyring = "4.2"` |
| `crates/quill-core/src/ai_settings.rs` | **Nouveau** : types validés, trait `SecretStore`, lecture/écriture des réglages, tests |
| `crates/quill-core/src/lib.rs` | `pub mod ai_settings;` |
| `src-tauri/src/ai_settings.rs` | **Nouveau** : trousseau réel, chargement au démarrage, `spawn_blocking` |
| `src-tauri/src/browser.rs` | `Panel` au lieu de `history_panel: AtomicBool` |
| `src-tauri/src/commands.rs`, `main.rs`, `build.rs`, `capabilities/ui.json` | Commandes (5 avec `set_panel`, une retirée) |
| `src-tauri/permissions/autogenerated/` | Fichiers générés (un retiré, cinq ajoutés) |
| `ui/index.html`, `ui/style.css`, `ui/app.js` | Bouton, panneau, appel à `set_panel` |
| `README.md` | Ligne Réglages IA |

## Décisions à valider

| # | Question | Recommandation |
|---|---|---|
| 1 | Ajouter `keyring` 4.2 (`v1`) | **Oui** (section 1) |
| 2 | Désactiver le module efface-t-il les clés ? | **Non** : les clés restent dans le trousseau, chacune a son bouton "Supprimer". Désactiver garantit qu'aucun appel ne part |
| 3 | Tester la clé auprès du fournisseur à l'enregistrement ? | **Non dans cette branche** (ça demande un appel réseau et `reqwest`) : une clé refusée sera signalée à la première question, branche `ai_search` |
| 4 | Remplacer `history_panel` par `set_panel` | **Oui**, petit refactor pour un seul mécanisme de panneau |

## Risques

| Risque | Impact | Parade |
|---|---|---|
| Clé qui fuit (log, JSON, erreur, interface) | Critique | `ApiKey` sans `Serialize` ni `Debug` lisible ; aucune commande de lecture ; erreurs sans détail ; test qui sérialise les réglages et vérifie l'absence de la clé ; relecture passe 3 ciblée |
| Une page appelle `ai_key_set` / `ai_settings_get` | Critique | Capability `ui` seulement ; test d'isolation refait à la main |
| Clé restée en mémoire | Faible | La `String` de la clé vit le temps de l'appel puis est libérée. L'effacer explicitement demanderait `zeroize` (nouvelle crate) : noté, pas fait (le JS l'a de toute façon eue en mémoire) |
| `settings.json` corrompu ou modifié à la main | Faible | Valeurs par défaut, module désactivé |
| Trousseau indisponible (Linux sans Secret Service, profil Windows bloqué) | Faible | Erreur `keyring` affichée dans le panneau ; Quill continue |
| Refactor du panneau qui casse l'historique | Moyen | Tests existants + test manuel des deux panneaux |

## Comment ce sera vérifié

- Tests `quill-core::ai_settings` : valeurs par défaut (désactivé), aller-retour JSON, JSON invalide
  → défauts, `Model` et `ApiKey` (longueurs, caractères), `Debug` de `ApiKey` masqué, réglages
  sérialisés sans clé, `SecretStore` en mémoire (set, has, delete, Ollama sans clé).
- Sur le PC (Remote Control) : les 4 commandes de vérification, `cargo tauri build`, puis à la main
  avec toi : critères 1 à 8, avec une fausse clé (`sk-test-...`, pas une vraie), vérification dans
  le Gestionnaire d'identification Windows, lecture de `settings.json` et des logs, test d'isolation.
- CI verte sur la PR.

## Hors périmètre

- Tout appel réseau, `reqwest`, le bouton "Demander à l'IA", le panneau de réponse (branche
  `ai_search`).
- Connexion par compte ("Sign in with ChatGPT") : jalon 2.
- Ollama sur un autre hôte que la machine locale, liste des modèles récupérée chez le fournisseur.
- Effacement mémoire de la clé (`zeroize`).

## Écarts validés

- `serde_json` ajouté en dev-dependency de `quill-core`, pour les tests (aller-retour JSON, réglages sérialisés sans clé).
- L'avertissement s'affiche à chaque activation du module, pas une seule fois.
- Sous Windows, la cible du trousseau est `<fournisseur>.quill` (format de nom de `keyring`).
- Modèles proposés par défaut : `gpt-6.2-sol`, `claude-sonnet-5-5`, `gemini-3.8-flash`, `llama3.2`, vérifiés le 2026-12-12 sur la doc de chaque fournisseur (liens dans `Provider::default_model_name`).
- Non vérifié à la main : critères 4 à 8 (redémarrage, clé dans le Gestionnaire d'identification, suppression, Ollama, isolation IPC) et l'historique après le refactor `set_panel`. Couverts seulement par les tests et la relecture.
