//! Commandes Tauri appelées par la barre (webview `ui` : onglets et barre d'adresse).
//!
//! Chaque commande est fine : elle valide l'entrée avec `quill-core`, puis délègue à `browser`.
//! Une commande ajoutée ici doit aussi l'être dans `APP_COMMANDS` (`build.rs`) et autorisée dans
//! `capabilities/ui.json`.
//!
//! Tauri fournit `AppHandle` par valeur à une commande (pas de `&AppHandle` possible), d'où le
//! `#[allow(clippy::needless_pass_by_value)]` sur chacune.

use quill_core::address::{self, AddressError, SearchEngine};
use quill_core::tabs::{TabId, TabsError};
use serde::Serialize;
use tauri::AppHandle;

use crate::browser::{self, BrowserError, OpenRequest};

/// Erreur renvoyée à la barre d'adresse.
///
/// Sérialisée en `{"kind":"invalid_address","reason":"scheme_not_allowed"}` ou
/// `{"kind":"browser"}` : ni URL, ni chemin, ni détail interne.
#[derive(Debug, thiserror::Error, Serialize)]
#[serde(tag = "kind", content = "reason", rename_all = "snake_case")]
pub enum CommandError {
    /// Le texte tapé n'est pas une adresse acceptée.
    #[error(transparent)]
    InvalidAddress(#[from] AddressError),
    /// L'onglet demandé n'existe pas (déjà fermé).
    #[error("cet onglet n'existe pas")]
    UnknownTab,
    /// Le nombre maximal d'onglets est atteint.
    #[error("trop d'onglets ouverts")]
    TooManyTabs,
    /// L'onglet n'a pas pu exécuter l'action (le détail est dans les logs).
    #[error("l'onglet n'a pas pu exécuter l'action")]
    Browser,
}

impl From<BrowserError> for CommandError {
    fn from(error: BrowserError) -> Self {
        match error {
            BrowserError::Tabs(TabsError::UnknownTab) => Self::UnknownTab,
            BrowserError::Tabs(TabsError::TooManyTabs) => Self::TooManyTabs,
            other => {
                // Le détail reste côté Rust : il peut contenir des informations internes.
                tracing::warn!(error = %other, "action sur l'onglet échouée");
                Self::Browser
            }
        }
    }
}

/// Ouvre dans l'onglet l'adresse ou la recherche correspondant au texte tapé.
///
/// # Errors
///
/// [`CommandError::InvalidAddress`] si le texte est vide, trop long ou d'un schéma interdit.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // `AppHandle` imposé par valeur par Tauri (voir en-tête).
pub fn navigate(app: AppHandle, input: &str) -> Result<(), CommandError> {
    let url = address::resolve(input, SearchEngine::default())?;
    browser::navigate(&app, url)?;
    Ok(())
}

/// Revient à la page précédente de l'onglet.
///
/// # Errors
///
/// [`CommandError::Browser`] si l'onglet n'a pas pu exécuter l'action.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // `AppHandle` imposé par valeur par Tauri (voir en-tête).
pub fn go_back(app: AppHandle) -> Result<(), CommandError> {
    browser::go_back(&app)?;
    Ok(())
}

/// Passe à la page suivante de l'onglet.
///
/// # Errors
///
/// [`CommandError::Browser`] si l'onglet n'a pas pu exécuter l'action.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // `AppHandle` imposé par valeur par Tauri (voir en-tête).
pub fn go_forward(app: AppHandle) -> Result<(), CommandError> {
    browser::go_forward(&app)?;
    Ok(())
}

/// Recharge la page de l'onglet.
///
/// # Errors
///
/// [`CommandError::Browser`] si l'onglet n'a pas pu exécuter l'action.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // `AppHandle` imposé par valeur par Tauri (voir en-tête).
pub fn reload(app: AppHandle) -> Result<(), CommandError> {
    browser::reload(&app)?;
    Ok(())
}

/// Ouvre un onglet vide à la fin et l'active, curseur dans la barre d'adresse.
///
/// `async` : Tauri exécute alors la commande hors du thread principal. Sous Windows, créer un
/// webview depuis une commande synchrone bloque définitivement (bug `WebView2`).
///
/// # Errors
///
/// [`CommandError::TooManyTabs`] au-delà de 100 onglets, [`CommandError::Browser`] si le webview
/// n'a pas pu être créé.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // `AppHandle` imposé par valeur par Tauri (voir en-tête).
pub async fn tab_open(app: AppHandle) -> Result<(), CommandError> {
    run_blocking(move || browser::open_tab(&app, OpenRequest::NewTab).map(|_| ())).await
}

/// Ferme l'onglet `id`. Fermer le dernier en rouvre un vide.
///
/// `async` pour la même raison que [`tab_open`] : fermer le dernier onglet en crée un.
///
/// # Errors
///
/// [`CommandError::UnknownTab`] si l'onglet n'existe pas.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // `AppHandle` imposé par valeur par Tauri (voir en-tête).
pub async fn tab_close(app: AppHandle, id: u32) -> Result<(), CommandError> {
    run_blocking(move || browser::close_tab(&app, TabId::from(id))).await
}

/// Active l'onglet `id`.
///
/// `async` : le changement d'onglet prend un verrou qui ne doit jamais être pris sur le thread
/// principal (voir `browser::ViewLock`).
///
/// # Errors
///
/// [`CommandError::UnknownTab`] si l'onglet n'existe pas.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // `AppHandle` imposé par valeur par Tauri (voir en-tête).
pub async fn tab_activate(app: AppHandle, id: u32) -> Result<(), CommandError> {
    run_blocking(move || browser::activate_tab(&app, TabId::from(id))).await
}

/// Exécute `task` sur un thread réservé au code bloquant, et attend son résultat sans bloquer.
///
/// Créer, afficher ou cacher un webview attend le thread principal : ce code est bloquant. Le
/// lancer directement dans une commande `async` occuperait un thread du runtime async (il y en
/// a peu) : `spawn_blocking` le met sur un autre thread, toujours hors du thread principal.
async fn run_blocking<F>(task: F) -> Result<(), CommandError>
where
    F: FnOnce() -> Result<(), BrowserError> + Send + 'static,
{
    match tauri::async_runtime::spawn_blocking(task).await {
        Ok(result) => Ok(result?),
        Err(error) => {
            tracing::warn!(%error, "tâche d'onglet interrompue");
            Err(CommandError::Browser)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CommandError;
    use crate::browser::BrowserError;
    use quill_core::address::AddressError;
    use quill_core::tabs::TabsError;

    #[test]
    fn errors_serialize_without_details() {
        let invalid = CommandError::InvalidAddress(AddressError::SchemeNotAllowed);
        assert_eq!(
            serde_json::to_string(&invalid).unwrap(),
            r#"{"kind":"invalid_address","reason":"scheme_not_allowed"}"#
        );
        assert_eq!(
            serde_json::to_string(&CommandError::Browser).unwrap(),
            r#"{"kind":"browser"}"#
        );
        assert_eq!(
            serde_json::to_string(&CommandError::UnknownTab).unwrap(),
            r#"{"kind":"unknown_tab"}"#
        );
        assert_eq!(
            serde_json::to_string(&CommandError::TooManyTabs).unwrap(),
            r#"{"kind":"too_many_tabs"}"#
        );
    }

    #[test]
    fn tab_errors_keep_their_kind() {
        assert!(matches!(
            CommandError::from(BrowserError::Tabs(TabsError::UnknownTab)),
            CommandError::UnknownTab
        ));
        assert!(matches!(
            CommandError::from(BrowserError::Tabs(TabsError::TooManyTabs)),
            CommandError::TooManyTabs
        ));
        assert!(matches!(
            CommandError::from(BrowserError::TabNotFound),
            CommandError::Browser
        ));
    }
}
