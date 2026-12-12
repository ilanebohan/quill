//! Branchement de l'historique (`quill_core::history`) dans l'application.
//!
//! Une seule connexion à la base, rangée dans l'état de l'application derrière un
//! `Mutex<Option<History>>` :
//! - `Option` : `None` tant que la base n'est pas ouverte, ou si elle n'a pas pu l'être (fichier
//!   corrompu, disque plein). Quill marche alors sans historique ;
//! - `Mutex` : un seul thread utilise la connexion à la fois.
//!
//! Règle : tout accès à la base est une I/O disque. Il se fait toujours dans une tâche
//! `tauri::async_runtime::spawn_blocking`, jamais sur le thread principal ni dans un hook de page.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use quill_core::history::{History, HistoryError, Timestamp, retention_cutoff};
use tauri::{AppHandle, Manager, Runtime};

/// Nom du fichier de la base, dans le dossier de données de l'application.
const DATABASE_FILE: &str = "history.sqlite3";

/// L'historique partagé (voir l'en-tête du module).
type SharedHistory = Mutex<Option<History>>;

/// Échec d'un accès à l'historique.
#[derive(Debug, thiserror::Error)]
pub enum HistoryAccessError {
    /// La base n'est pas ouverte (ouverture en cours ou ratée) : historique désactivé.
    #[error("historique indisponible")]
    Unavailable,
    /// La base a refusé l'opération.
    #[error(transparent)]
    Query(#[from] HistoryError),
}

/// Range un historique vide (désactivé) dans l'état de l'application, puis ouvre la base et
/// purge les entrées de plus de 90 jours dans une tâche à part.
///
/// Appelé au démarrage : l'ouverture ne retarde pas la fenêtre. Si elle échoue, l'historique
/// reste désactivé et Quill marche normalement.
pub fn open_in_background<R: Runtime>(app: &AppHandle<R>) {
    app.manage(SharedHistory::default());
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(state) = app.try_state::<SharedHistory>() else {
            return;
        };
        // Verrou tenu pendant l'ouverture : une visite qui arrive pendant ce temps attend la
        // base. Limite connue : une visite dont la tâche démarre avant celle-ci trouve
        // l'historique absent et n'est pas enregistrée (au tout premier chargement seulement).
        let mut slot = state.lock().unwrap_or_else(PoisonError::into_inner);
        match open_and_purge(&app) {
            Ok(history) => *slot = Some(history),
            Err(error) => log_open_error(&error),
        }
    });
}

/// Erreur d'ouverture : soit le dossier de données, soit la base.
enum OpenError {
    /// Le dossier de données n'a pas pu être trouvé ou créé.
    DataDir,
    /// La base a été refusée.
    Database(HistoryError),
}

/// Ouvre la base et supprime les visites trop vieilles.
fn open_and_purge<R: Runtime>(app: &AppHandle<R>) -> Result<History, OpenError> {
    let path = database_path(app).ok_or(OpenError::DataDir)?;
    let history = History::open(&path).map_err(OpenError::Database)?;
    let cutoff = retention_cutoff(now());
    match history.purge_older_than(cutoff) {
        Ok(0) => {}
        Ok(removed) => tracing::info!(removed, "anciennes entrées de l'historique purgées"),
        // La purge ratée ne rend pas la base inutilisable : on garde l'historique.
        Err(error) => tracing::warn!(%error, code = ?error.sqlite_code(), "purge non faite"),
    }
    Ok(history)
}

/// Chemin de la base (`<données de l'application>/history.sqlite3`), en créant le dossier.
fn database_path<R: Runtime>(app: &AppHandle<R>) -> Option<PathBuf> {
    let dir = app.path().app_data_dir().ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(DATABASE_FILE))
}

/// Journalise un échec d'ouverture sans chemin (le message de `SQLite` peut en contenir un) :
/// seulement le code d'erreur.
fn log_open_error(error: &OpenError) {
    match error {
        OpenError::DataDir => {
            tracing::warn!("dossier de données introuvable : historique désactivé");
        }
        OpenError::Database(error) => {
            tracing::warn!(%error, code = ?error.sqlite_code(), "historique désactivé");
        }
    }
}

/// L'heure actuelle, pour les fonctions de `quill_core::history` qui la prennent en paramètre.
pub fn now() -> Timestamp {
    Timestamp::from_system_time(SystemTime::now())
}

/// Donne accès à l'historique le temps de `query`, puis relâche le verrou.
///
/// Bloquant (I/O disque) : à n'appeler que depuis une tâche `spawn_blocking`.
///
/// # Errors
///
/// [`HistoryAccessError::Unavailable`] si la base n'est pas ouverte,
/// [`HistoryAccessError::Query`] si `query` échoue.
pub fn with_history<R, T>(
    app: &AppHandle<R>,
    query: impl FnOnce(&History) -> Result<T, HistoryError>,
) -> Result<T, HistoryAccessError>
where
    R: Runtime,
{
    let state = app
        .try_state::<SharedHistory>()
        .ok_or(HistoryAccessError::Unavailable)?;
    // Verrou empoisonné (panique d'un autre thread) : la connexion reste utilisable, `SQLite`
    // annule de lui-même une écriture interrompue.
    let slot = state.lock().unwrap_or_else(PoisonError::into_inner);
    let history = slot.as_ref().ok_or(HistoryAccessError::Unavailable)?;
    Ok(query(history)?)
}
