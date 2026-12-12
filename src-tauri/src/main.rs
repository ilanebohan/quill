//! Point d'entrée de l'application Quill.

// En release sous Windows, ne pas ouvrir de console à côté de la fenêtre.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    init_tracing();

    // `generate_context!` lit `tauri.conf.json` à la compilation et embarque l'interface (`ui/`).
    match tauri::Builder::default().run(tauri::generate_context!()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "Quill n'a pas pu démarrer");
            ExitCode::FAILURE
        }
    }
}

/// Configure les logs : le niveau vient de `RUST_LOG` s'il est défini, sinon `info`.
fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // `try_init` plutôt que `init` : `init` panique si des logs sont déjà configurés.
    if let Err(error) = tracing_subscriber::fmt().with_env_filter(filter).try_init() {
        // Seul cas d'échec : un collecteur de logs global existe déjà ; on garde celui-là.
        tracing::warn!(%error, "logs déjà initialisés");
    }
}
