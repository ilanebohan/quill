# Analyse : branche `ilanebohan/tech/bootstrap`

> État : **gate 1 validée** ("Go roule", 2026-12-12), gate 2 validée le 2026-12-12. Taille M (beaucoup de fichiers de config, mais aucune logique
> métier). Rédigée le 2026-12-12. Découle de `docs/specs/jalon-1/analyse.md` (validée).

## Objectif

Un dépôt Quill qui compile, passe `fmt`, `clippy`, les tests et `cargo deny`, et dont
`cargo tauri dev` ouvre une fenêtre "Quill" vide. Toutes les règles de CLAUDE.md (lints,
toolchain, sécurité) sont en place avant la première vraie fonctionnalité.

**Terminé veut dire** :
- les 5 commandes de la section 5 de CLAUDE.md passent sur le PC Windows, sorties montrées ;
- `cargo tauri dev` ouvre une fenêtre titrée "Quill" (capture d'écran) ;
- l'analyse du jalon 1 et celle-ci sont commitées sur la branche.

## Fichiers créés

| Fichier | Contenu |
|---|---|
| `Cargo.toml` | Workspace (`crates/quill-core`, `src-tauri`), `[workspace.lints]` exactement comme CLAUDE.md, `[workspace.package]` (édition 2024, licence), profil release orienté taille (`lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`) |
| `rust-toolchain.toml` | `channel = "1.100.1"` (stable du 25/11/2026), composants `rustfmt`, `clippy` |
| `clippy.toml` | `allow-unwrap-in-tests = true`, `allow-expect-in-tests = true` |
| `deny.toml` | Licences autorisées (liste explicite), refus des crates avec faille connue, doublons signalés en avertissement, sources limitées à crates.io |
| `.gitignore` | `target/`, fichiers d'éditeur |
| `crates/quill-core/` | Crate de logique pure, vide pour l'instant : `lib.rs` documenté et un test qui vérifie que la crate se lie (sert à valider le pipeline de tests) |
| `src-tauri/Cargo.toml`, `build.rs` | Binaire `quill`, `tauri = "=2.13.0"` (sans `unstable` : elle arrive avec la branche `address_bar` qui en a besoin) |
| `src-tauri/src/main.rs` | Initialise `tracing`, construit l'app Tauri, logue l'erreur et sort avec un code non nul si le démarrage échoue (pas de `unwrap`/`expect`) |
| `src-tauri/tauri.conf.json` | Identifiant `io.github.ilanebohan.quill`, une fenêtre `main` 1280x800, `frontendDist: "../ui"`, CSP `default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src ipc: http://ipc.localhost`, `withGlobalTauri: false` |
| `src-tauri/icons/` | Icône provisoire générée par `cargo tauri icon` à partir d'une plume simple (à remplacer par un vrai logo plus tard) |
| `ui/index.html`, `ui/style.css` | Page vide "Quill", sans script |
| `README.md` | Prérequis, commandes pour lancer en dev, vérifier et construire |

**Pas de fichier de capability** dans cette branche : il n'y a encore aucune commande. Le premier
(`capabilities/ui.json`) arrivera avec `address_bar`, à sa gate.

## Dépendances ajoutées (à valider)

| Crate | Version | Pourquoi |
|---|---|---|
| `tauri` | `=2.13.0` | Le framework. Version exacte, cf. analyse du jalon |
| `tauri-build` | 2.8 | Obligatoire pour le build Tauri |
| `tracing` | 0.1 | Logs (CLAUDE.md) |
| `tracing-subscriber` (feature `env-filter`) | 0.3 | Affiche les logs, niveau réglable par `RUST_LOG` |

Rien d'autre. `serde`, `thiserror`, `anyhow` arriveront quand une branche en aura besoin.

## Outils à installer sur ton PC (une fois)

Ton PC a déjà Visual Studio 2022 (les Build Tools MSVC y sont normalement) et WebView2 (Windows).
Je vérifierai et installerai si besoin, en Remote Control :
- `rustup` puis la toolchain 1.100.1 (lue automatiquement depuis `rust-toolchain.toml`) ;
- `cargo install tauri-cli --version "^2" --locked` (2.13.0) ;
- `cargo install cargo-deny --locked` (0.22.3).

Dossier du projet : clone du dépôt dans `G:\Projects\quill` (dossier choisi par Ilane ;
Rust et les outils cargo sont installés dans `G:\Rust`, le disque C: étant plein).

## Approche écartée

- `npm create tauri-app` : génère un projet avec Node et un bundler, contraire à la décision "UI
  sans Node". Je pars d'un squelette écrit à la main, plus petit et entièrement relu.
- Activer `unstable` dès maintenant : inutile tant qu'on n'a pas besoin de plusieurs webviews.

## Risques

- Les lints `pedantic` en `-D warnings` peuvent refuser du code généré par les macros Tauri. Si ça
  arrive : désactiver le lint précis, localement, avec un commentaire (règle CLAUDE.md), jamais la
  famille.
- `cargo deny` peut signaler des doublons de versions dans les dépendances de Tauri : en
  avertissement, pas en erreur, puisqu'on ne les contrôle pas.

## Vérification

En Remote Control sur le PC, dans `G:\Projects\quill` :
```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo deny check
cargo tauri build
cargo tauri dev   # fenêtre "Quill" ouverte, capture d'écran
```
Puis relecture en 3 passes (`quill-reviewer`) et gate 2 avant commit, push et PR.

## Hors périmètre

CI GitHub Actions (branche suivante `tech/ci`), toute fonctionnalité de navigation, vrai logo,
installeur signé.

## Décision prise

**Licence du projet** : `MIT OR Apache-2.0` (choix d'Ilane, 2026-12-12). Fichiers `LICENSE-MIT` et
`LICENSE-APACHE` ajoutés à la racine, `license = "MIT OR Apache-2.0"` dans `[workspace.package]`.
