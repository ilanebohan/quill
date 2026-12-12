# Analyse : branche `ilanebohan/tech/ci`

> État : **gate 1 validée** ("GO", 2026-12-12). Taille M (aucune logique, mais touche la CI : déclencheur M
> d'office). Rédigée le 2026-12-12. Découle de `docs/specs/jalon-1/analyse.md` (validée).

## Objectif

À chaque PR vers `main` et à chaque push sur `main`, GitHub lance automatiquement les vérifications
de la section 5 de CLAUDE.md, sur Windows et sur Linux. Une PR rouge se voit avant le merge.

**Terminé veut dire** :
- le workflow tourne sur la PR de cette branche et passe au vert sur les deux OS (lien vers le run) ;
- un essai volontairement cassé (formatage) fait passer le job concerné au rouge, puis est retiré
  avant le merge (preuve que la CI bloque vraiment).

## Fichiers

| Fichier | Contenu |
|---|---|
| `.github/workflows/ci.yml` | Le workflow (détail ci-dessous) |
| `README.md` | Badge de statut CI + une ligne "la CI lance les mêmes vérifications" |
| `docs/specs/ci/analyse.md` | Cette analyse |
| `docs/specs/bootstrap/analyse.md` | Correction du dossier (`G:\Projects\quill`), resté faux dans la PR 2 |

## Le workflow `ci.yml`

Déclencheurs : `pull_request` vers `main`, `push` sur `main`. Un nouveau push sur la même PR annule
le run précédent (`concurrency`). Permissions minimales : `contents: read`, rien d'autre.

| Job | OS | Ce qu'il fait |
|---|---|---|
| `fmt` | Ubuntu | `cargo fmt --all -- --check` (rapide, échoue en premier) |
| `clippy-test` | Windows **et** Ubuntu (matrice) | `cargo clippy --all-targets --all-features -- -D warnings` puis `cargo test --all-features` |
| `deny` | Ubuntu | `cargo deny check` via l'action officielle d'Embark |

Détails :
- **Toolchain** : rien à installer à la main. Les runners ont `rustup`, qui lit
  `rust-toolchain.toml` et installe 1.100.1 avec `rustfmt` et `clippy`. Une seule source de vérité
  pour la version.
- **Linux** : Tauri a besoin des bibliothèques WebKitGTK pour compiler. Le job installe
  `libwebkit2gtk-4.1-dev`, `libxdo-dev`, `libssl-dev`, `librsvg2-dev` et `build-essential` via
  `apt`. On compile donc tout le workspace sur Linux, pas seulement `quill-core` : c'est plus
  utile que prévu dans l'analyse du jalon pour un coût d'environ une minute.
- **Cache** : `Swatinem/rust-cache` garde `target/` et le registre cargo entre deux runs. Sans lui,
  chaque run recompile Tauri (plusieurs minutes).
- **Sécurité de la chaîne CI** : chaque action tierce est épinglée sur le **SHA de son commit**,
  pas sur un tag (un tag peut être déplacé par un attaquant qui compromet l'action). La version est
  notée en commentaire :
  - `actions/checkout` v7.0.1 (`3d3c42e5…`)
  - `Swatinem/rust-cache` v2.9.3 (`d1527c8f…`)
  - `EmbarkStudios/cargo-deny-action` v2.1.5 (`bb119f76…`)
- `checkout` avec `persist-credentials: false` : le jeton GitHub n'est pas laissé dans `.git`.
- Aucun secret utilisé. Les PR venant de forks tournent donc sans risque.

## Approche écartée

- `cargo tauri build` à chaque PR : build release avec LTO, environ 10 minutes par OS, pour un
  gain faible tant que la config ne bouge pas. Reste une vérification manuelle (CLAUDE.md la demande
  seulement pour les PR qui touchent la config ou le packaging). Un workflow de build manuel ou de
  release viendra plus tard.
- `dtolnay/rust-toolchain` : action en plus pour faire ce que `rust-toolchain.toml` fait déjà.
- Installer `cargo-deny` avec `cargo install` : 3 à 4 minutes de compilation à chaque run.

## Risques

- **Durée du premier run** : 10 à 15 minutes sur Windows sans cache. Les suivants devraient
  descendre vers 3 à 5 minutes.
- **Minutes GitHub Actions** : gratuites et illimitées pour un dépôt public. Si le dépôt est
  privé, Windows consomme le quota 2 fois plus vite que Linux (2 000 min/mois en gratuit).
- Un lint `pedantic` peut se déclencher sur Linux et pas sur Windows (code propre à un OS) :
  c'est justement ce que la matrice doit attraper.

## Hors périmètre

Build et publication d'installeurs, Dependabot (mises à jour automatiques des dépendances et des
actions), macOS, couverture de code, et **la protection de branche** (rendre la CI obligatoire avant
merge) : c'est un réglage du dépôt sur GitHub, que tu actives toi-même une fois la CI verte
(Settings > Branches). Je te donnerai les noms exacts des checks à cocher.

## Vérification

1. Je pousse la branche et j'ouvre la PR : le run se lance tout seul. Je donne le lien et le
   résultat de chaque job.
2. Je pousse un commit volontairement mal formaté, je montre le job `fmt` rouge, puis je le retire
   (commit inverse, pas de réécriture d'historique).
3. Relecture en 3 passes (`quill-reviewer`), puis gate 2.

Les fichiers YAML ne se compilent pas en local. Je vérifie leur syntaxe avec `actionlint` si
disponible, sinon c'est le premier run qui fait foi.

## Où se fait le dev

Ce sont des fichiers texte, sans compilation locale. Je propose de les écrire depuis le cloud et de
pousser la branche directement sur GitHub. Le PC n'est pas nécessaire, puisque c'est GitHub qui
exécute. Si tu préfères que tout passe par ton PC, dis-le.
