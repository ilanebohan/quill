//! Commandes Tauri appelées par la barre (webview `ui` : onglets, barre d'adresse, panneaux
//! d'historique et de réglages IA).
//!
//! Chaque commande est fine : elle valide l'entrée avec `quill-core`, puis délègue à `browser`.
//! Une commande ajoutée ici doit aussi l'être dans `APP_COMMANDS` (`build.rs`) et autorisée dans
//! `capabilities/ui.json`.
//!
//! Tauri fournit `AppHandle` par valeur à une commande (pas de `&AppHandle` possible), d'où le
//! `#[allow(clippy::needless_pass_by_value)]` sur chacune.

use quill_core::address::{self, AddressError, SearchEngine};
use quill_core::ai_settings::{
    self, AiSettings, KeyError, KeyStatus, Model, Provider, SecretStore, SecretStoreError,
    SettingError,
};
use quill_core::history::{Cursor, EntryId, History, HistoryError, PAGE_SIZE, Page};
use quill_core::tabs::{TabId, TabsError};
use serde::Serialize;
use tauri::AppHandle;

use crate::ai_settings::{self as settings_store, KeyringStore, SettingsAccessError};
use crate::browser::{self, BrowserError, OpenRequest, Panel};
use crate::history::{self, HistoryAccessError};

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
    /// L'historique est désactivé (base non ouverte).
    #[error("historique indisponible")]
    HistoryUnavailable,
    /// La base de l'historique a refusé l'opération (le détail est dans les logs).
    #[error("l'historique n'a pas pu exécuter l'action")]
    History,
    /// Un réglage IA est refusé (`reason` : `model_length`, `key_character`...). Jamais la
    /// valeur refusée.
    #[error(transparent)]
    InvalidSetting(#[from] SettingError),
    /// Le trousseau du système est indisponible ou a refusé (le type d'erreur est dans les
    /// logs).
    #[error("trousseau du système indisponible")]
    Keyring,
    /// `settings.json` n'a pas pu être écrit (le type d'erreur est dans les logs).
    #[error("réglages non enregistrés")]
    Settings,
}

impl From<SecretStoreError> for CommandError {
    fn from(_: SecretStoreError) -> Self {
        // Déjà journalisé (sans détail) par `KeyringStore`.
        Self::Keyring
    }
}

impl From<KeyError> for CommandError {
    fn from(error: KeyError) -> Self {
        match error {
            KeyError::Invalid(reason) => Self::InvalidSetting(reason),
            KeyError::Store(error) => error.into(),
        }
    }
}

impl From<SettingsAccessError> for CommandError {
    fn from(error: SettingsAccessError) -> Self {
        // Le type d'erreur seulement (`SettingsAccessError` ne contient pas de chemin).
        tracing::warn!(%error, "réglages IA non enregistrés");
        Self::Settings
    }
}

impl From<HistoryAccessError> for CommandError {
    fn from(error: HistoryAccessError) -> Self {
        match error {
            HistoryAccessError::Unavailable => Self::HistoryUnavailable,
            HistoryAccessError::Query(error) => {
                // Seulement le code SQLite : le message complet pourrait contenir un chemin.
                tracing::warn!(%error, code = ?error.sqlite_code(), "action sur l'historique échouée");
                Self::History
            }
        }
    }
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

/// Ouvre le panneau `panel` (`"history"` ou `"settings"`), ou ferme le panneau ouvert
/// (`null`). Tout autre nom est refusé par Tauri avant d'arriver ici.
///
/// `async` : le changement de vue prend le même verrou qu'un changement d'onglet.
///
/// # Errors
///
/// [`CommandError::Browser`] si la fenêtre ou l'onglet actif est introuvable.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // `AppHandle` imposé par valeur par Tauri (voir en-tête).
pub async fn set_panel(app: AppHandle, panel: Option<Panel>) -> Result<(), CommandError> {
    run_blocking(move || browser::set_panel(&app, panel)).await
}

/// Un fournisseur tel que l'affiche le panneau des réglages. **Jamais de clé** : seulement si
/// elle existe.
#[derive(Debug, Serialize)]
pub struct ProviderView {
    /// Le fournisseur (`"openai"`...).
    provider: Provider,
    /// Modèle proposé quand l'utilisateur choisit ce fournisseur.
    default_model: &'static str,
    /// Vrai si le fournisseur demande une clé (faux pour Ollama).
    needs_key: bool,
    /// Vrai si une clé est rangée dans le trousseau.
    has_key: bool,
}

impl From<KeyStatus> for ProviderView {
    fn from(status: KeyStatus) -> Self {
        Self {
            provider: status.provider,
            default_model: status.provider.default_model_name(),
            needs_key: status.needs_key,
            has_key: status.has_key,
        }
    }
}

/// Ce que reçoit le panneau des réglages.
#[derive(Debug, Serialize)]
pub struct SettingsView {
    /// Réglages actuels (`enabled`, `provider`, `model`), à plat dans le JSON.
    #[serde(flatten)]
    settings: AiSettings,
    /// Chaque fournisseur, avec la présence de sa clé.
    providers: Vec<ProviderView>,
    /// Faux si le trousseau n'a pas répondu : les `has_key` sont alors tous faux.
    keyring_available: bool,
}

/// Les réglages IA et, pour chaque fournisseur, s'il a une clé. **Ne renvoie jamais de clé**
/// (aucune commande ne le fait).
///
/// # Errors
///
/// [`CommandError::Settings`] si la tâche est interrompue. Un trousseau indisponible n'est pas
/// une erreur : `keyring_available` vaut alors `false`.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // `AppHandle` imposé par valeur par Tauri (voir en-tête).
pub async fn ai_settings_get(app: AppHandle) -> Result<SettingsView, CommandError> {
    run_settings(move || {
        let settings = settings_store::current(&app);
        let (statuses, keyring_available) = match ai_settings::key_statuses(&KeyringStore) {
            Ok(statuses) => (statuses, true),
            // Trousseau en panne : le panneau s'affiche quand même, sans les clés.
            Err(SecretStoreError) => (no_keys(), false),
        };
        Ok(SettingsView {
            settings,
            providers: statuses.into_iter().map(ProviderView::from).collect(),
            keyring_available,
        })
    })
    .await
}

/// Chaque fournisseur marqué « sans clé » (trousseau indisponible).
fn no_keys() -> Vec<KeyStatus> {
    Provider::ALL
        .iter()
        .map(|&provider| KeyStatus {
            provider,
            needs_key: provider.needs_key(),
            has_key: false,
        })
        .collect()
}

/// Valide puis enregistre les réglages IA dans `settings.json`.
///
/// # Errors
///
/// [`CommandError::InvalidSetting`] si le modèle est refusé, [`CommandError::Settings`] si le
/// fichier n'a pas pu être écrit.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // `AppHandle` imposé par valeur par Tauri (voir en-tête).
pub async fn ai_settings_set(
    app: AppHandle,
    enabled: bool,
    provider: Provider,
    model: String,
) -> Result<(), CommandError> {
    // Validation avant toute I/O : un modèle invalide n'atteint pas le disque.
    let model = Model::new(&model)?;
    let settings = AiSettings {
        enabled,
        provider,
        model,
    };
    run_settings(move || Ok(settings_store::save(&app, settings)?)).await
}

/// Valide `key` puis la range dans le trousseau du système pour `provider`. La clé n'est
/// jamais renvoyée, journalisée ni écrite ailleurs.
///
/// # Errors
///
/// [`CommandError::InvalidSetting`] si la clé est refusée ou si `provider` n'a pas de clé
/// (Ollama), [`CommandError::Keyring`] si le trousseau refuse.
#[tauri::command]
pub async fn ai_key_set(provider: Provider, key: String) -> Result<(), CommandError> {
    // `key` est déplacée dans la tâche, puis libérée à sa fin.
    run_settings(move || Ok(ai_settings::store_key(&KeyringStore, provider, &key)?)).await
}

/// Supprime la clé de `provider` du trousseau (sans erreur s'il n'y en a pas).
///
/// # Errors
///
/// [`CommandError::InvalidSetting`] si `provider` n'a pas de clé (Ollama),
/// [`CommandError::Keyring`] si le trousseau refuse.
#[tauri::command]
pub async fn ai_key_delete(provider: Provider) -> Result<(), CommandError> {
    if !provider.needs_key() {
        return Err(SettingError::KeyNotNeeded.into());
    }
    run_settings(move || Ok(KeyringStore.delete(provider)?)).await
}

/// Exécute `task` (disque ou trousseau) sur un thread réservé au code bloquant, et attend son
/// résultat sans bloquer.
async fn run_settings<T, F>(task: F) -> Result<T, CommandError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, CommandError> + Send + 'static,
{
    match tauri::async_runtime::spawn_blocking(task).await {
        Ok(result) => result,
        Err(error) => {
            tracing::warn!(%error, "tâche des réglages interrompue");
            Err(CommandError::Settings)
        }
    }
}

/// Une page d'au plus 50 entrées de l'historique, la plus récente d'abord, filtrées par `query`
/// et après le curseur `before` (renvoyé par l'appel précédent dans `next`).
///
/// La requête est coupée à 200 caractères par `quill-core`.
///
/// # Errors
///
/// [`CommandError::HistoryUnavailable`] si l'historique est désactivé, [`CommandError::History`]
/// si la lecture échoue.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // `AppHandle` imposé par valeur par Tauri (voir en-tête).
pub async fn history_list(
    app: AppHandle,
    query: Option<String>,
    before: Option<Cursor>,
) -> Result<Page, CommandError> {
    run_history(app, move |history| {
        history.list(query.as_deref(), before, PAGE_SIZE)
    })
    .await
}

/// Supprime l'entrée `id` de l'historique (sans erreur si elle n'existe plus).
///
/// # Errors
///
/// [`CommandError::HistoryUnavailable`] si l'historique est désactivé, [`CommandError::History`]
/// si l'écriture échoue.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // `AppHandle` imposé par valeur par Tauri (voir en-tête).
pub async fn history_delete(app: AppHandle, id: i64) -> Result<(), CommandError> {
    run_history(app, move |history| {
        history.delete(EntryId::from(id)).map(|_| ())
    })
    .await
}

/// Vide l'historique.
///
/// # Errors
///
/// [`CommandError::HistoryUnavailable`] si l'historique est désactivé, [`CommandError::History`]
/// si l'écriture échoue.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // `AppHandle` imposé par valeur par Tauri (voir en-tête).
pub async fn history_clear(app: AppHandle) -> Result<(), CommandError> {
    run_history(app, |history| history.clear().map(|_| ())).await
}

/// Exécute `query` sur l'historique, sur un thread réservé au code bloquant (I/O disque), et
/// attend son résultat sans bloquer.
async fn run_history<T, F>(app: AppHandle, query: F) -> Result<T, CommandError>
where
    T: Send + 'static,
    F: FnOnce(&History) -> Result<T, HistoryError> + Send + 'static,
{
    match tauri::async_runtime::spawn_blocking(move || history::with_history(&app, query)).await {
        Ok(result) => Ok(result?),
        Err(error) => {
            tracing::warn!(%error, "tâche d'historique interrompue");
            Err(CommandError::History)
        }
    }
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
    use super::{CommandError, ProviderView, SettingsView, no_keys};
    use crate::ai_settings::SettingsAccessError;
    use crate::browser::BrowserError;
    use crate::history::HistoryAccessError;
    use quill_core::address::AddressError;
    use quill_core::ai_settings::{AiSettings, KeyError, SecretStoreError, SettingError};
    use quill_core::history::{Cursor, History, HistoryError, PAGE_SIZE, Timestamp, sanitize_url};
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
        assert_eq!(
            serde_json::to_string(&CommandError::HistoryUnavailable).unwrap(),
            r#"{"kind":"history_unavailable"}"#
        );
        assert_eq!(
            serde_json::to_string(&CommandError::History).unwrap(),
            r#"{"kind":"history"}"#
        );
    }

    #[test]
    fn settings_errors_serialize_without_details() {
        assert_eq!(
            serde_json::to_string(&CommandError::InvalidSetting(SettingError::ModelCharacter))
                .unwrap(),
            r#"{"kind":"invalid_setting","reason":"model_character"}"#
        );
        assert_eq!(
            serde_json::to_string(&CommandError::Keyring).unwrap(),
            r#"{"kind":"keyring"}"#
        );
        assert_eq!(
            serde_json::to_string(&CommandError::Settings).unwrap(),
            r#"{"kind":"settings"}"#
        );
        assert!(matches!(
            CommandError::from(KeyError::Store(SecretStoreError)),
            CommandError::Keyring
        ));
        assert!(matches!(
            CommandError::from(KeyError::Invalid(SettingError::KeyNotNeeded)),
            CommandError::InvalidSetting(SettingError::KeyNotNeeded)
        ));
        assert!(matches!(
            CommandError::from(SettingsAccessError::Write(
                std::io::ErrorKind::PermissionDenied
            )),
            CommandError::Settings
        ));
    }

    #[test]
    fn settings_view_has_the_shape_the_panel_reads() {
        let view = SettingsView {
            settings: AiSettings::default(),
            providers: no_keys().into_iter().map(ProviderView::from).collect(),
            keyring_available: false,
        };
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(json["enabled"], false);
        assert_eq!(json["provider"], "openai");
        assert_eq!(json["model"], "gpt-6.2-sol");
        assert_eq!(json["keyring_available"], false);
        assert_eq!(
            json["providers"][3],
            serde_json::json!({
                "provider": "ollama",
                "default_model": "llama3.2",
                "needs_key": false,
                "has_key": false,
            })
        );
        assert_eq!(json.as_object().unwrap().len(), 5);
    }

    #[test]
    fn history_errors_hide_details() {
        assert!(matches!(
            CommandError::from(HistoryAccessError::Unavailable),
            CommandError::HistoryUnavailable
        ));
        assert!(matches!(
            CommandError::from(HistoryAccessError::Query(HistoryError::UnsupportedVersion)),
            CommandError::History
        ));
    }

    #[test]
    fn history_page_has_the_shape_the_panel_reads() {
        let history = History::open_in_memory().unwrap();
        let url = sanitize_url("https://exemple.fr/").unwrap();
        for millis in 0..=i64::try_from(PAGE_SIZE).unwrap() {
            history
                .record(&url, "<b>titre</b>", Timestamp::from_millis(millis))
                .unwrap();
        }
        let page = history.list(None, None, PAGE_SIZE).unwrap();
        let json = serde_json::to_value(&page).unwrap();
        assert_eq!(
            json["entries"][0],
            serde_json::json!({
                "id": PAGE_SIZE + 1,
                "url": "https://exemple.fr/",
                "title": "<b>titre</b>",
                "visited_at": PAGE_SIZE,
            })
        );
        assert_eq!(
            json["next"],
            serde_json::json!({ "visited_at": 1, "id": 2 })
        );
        // Le curseur renvoyé par la barre est relu tel quel.
        let cursor: Cursor = serde_json::from_value(json["next"].clone()).unwrap();
        assert_eq!(page.next, Some(cursor));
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
