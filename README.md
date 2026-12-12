# Quill 🪶

[![CI](https://github.com/ilanebohan/quill/actions/workflows/ci.yml/badge.svg)](https://github.com/ilanebohan/quill/actions/workflows/ci.yml)

Navigateur web open source, rapide et sobre en mémoire, construit avec [Tauri v2](https://v2.tauri.app/)
(Rust + webview du système). Aucune IA native : un module IA optionnel, désactivé par défaut, où chacun branche sa propre clé.

> Statut : une barre en haut (précédent, suivant, recharger, champ d'adresse) et la page web en
> dessous. Taper une adresse l'ouvre, taper du texte lance une recherche DuckDuckGo.
>
> Onglets : rangée d'onglets au-dessus de la barre, `+` (Ctrl+T) pour en ouvrir un, croix ou clic
> molette (Ctrl+W) pour fermer, Ctrl+Tab / Ctrl+Maj+Tab pour passer de l'un à l'autre. Les liens
> `target=_blank` et `window.open` s'ouvrent dans un nouvel onglet. 100 onglets au plus.
>
> Historique : bouton horloge (Ctrl+H) pour ouvrir le panneau, recherche, clic pour rouvrir une
> page, croix pour supprimer une entrée, « Tout effacer » avec confirmation. Gardé 90 jours, en
> local uniquement (`history.sqlite3` dans le dossier de données de Quill), jamais envoyé.
>
> Réglages IA : bouton engrenage pour ouvrir le panneau. Le module IA est désactivé par défaut ;
> on y choisit un fournisseur (OpenAI, Anthropic, Gemini, ou Ollama en local) et un modèle, et on
> enregistre sa propre clé API, rangée dans le trousseau du système (Gestionnaire
> d'identification sous Windows), jamais dans un fichier ni renvoyée à l'interface. Les réglages
> (sans clé) sont dans `settings.json`. Aucun appel au fournisseur pour l'instant.
>
> ![Quill : onglets, barre d'adresse et page](docs/images/tabs.png)

## Prérequis (Windows)

- [rustup](https://rustup.rs/) : la version de Rust est épinglée dans `rust-toolchain.toml`
  (1.100.1), rustup l'installe automatiquement au premier `cargo`.
- Visual Studio 2022 ou Build Tools avec la charge de travail « Développement Desktop en C++ »
  (compilateur MSVC et Windows SDK).
- WebView2 Runtime (déjà présent sur Windows 10/11 à jour).
- Les outils cargo du projet :

  ```sh
  cargo install tauri-cli --version "^2" --locked
  cargo install cargo-deny --locked
  ```

Pas de Node ni de npm : l'interface est en HTML/CSS statique dans `ui/`.

## Structure

| Dossier | Rôle |
|---|---|
| `crates/quill-core` | Logique pure de Quill, testable sans webview |
| `src-tauri` | Application Tauri (fenêtre, webviews, commandes, capabilities, icônes) |
| `ui` | Onglets, barre d'adresse, panneaux d'historique et de réglages IA de Quill (HTML/CSS/JS local, aucun script distant) |

## Lancer en développement

```sh
cargo tauri dev
```

Le niveau de logs se règle avec `RUST_LOG` (par défaut `info`), par exemple `RUST_LOG=debug`.

## Vérifications

À lancer avant chaque PR. La CI GitHub (`.github/workflows/ci.yml`) lance ces quatre vérifications
à chaque PR vers `main` (clippy et tests sur Windows et Linux, fmt et cargo deny sur Linux).
`cargo tauri build` reste manuel :

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo deny check
```

## Build

```sh
cargo tauri build
```

L'exécutable et les installateurs sont produits dans `target/release/` et `target/release/bundle/`.

## Licence

Au choix, sous l'une des deux licences suivantes :

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT ([LICENSE-MIT](LICENSE-MIT))

Sauf mention contraire explicite, toute contribution proposée pour inclusion dans Quill est placée
sous la même double licence, sans condition supplémentaire.
