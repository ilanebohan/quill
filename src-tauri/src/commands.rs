//! Commandes Tauri appelées par la barre d'adresse (webview `ui`).
//!
//! Chaque commande est fine : elle valide l'entrée avec `quill-core`, puis délègue à `browser`.
//! Une commande ajoutée ici doit aussi l'être dans `APP_COMMANDS` (`build.rs`) et autorisée dans
//! `capabilities/ui.json`.
//!
//! Tauri fournit `AppHandle` par valeur à une commande (pas de `&AppHandle` possible), d'où le
//! `#[allow(clippy::needless_pass_by_value)]` sur chacune.

use quill_core::address::{self, AddressError, SearchEngine};
use serde::Serialize;
use tauri::AppHandle;

use crate::browser::{self, BrowserError};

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
    /// L'onglet n'a pas pu exécuter l'action (le détail est dans les logs).
    #[error("l'onglet n'a pas pu exécuter l'action")]
    Browser,
}

impl From<BrowserError> for CommandError {
    fn from(error: BrowserError) -> Self {
        // Le détail reste côté Rust : il peut contenir des informations internes.
        tracing::warn!(%error, "action sur l'onglet échouée");
        Self::Browser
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

#[cfg(test)]
mod tests {
    use super::CommandError;
    use quill_core::address::AddressError;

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
    }
}
