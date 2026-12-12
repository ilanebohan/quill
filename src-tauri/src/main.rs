//! Point d'entrée de l'application Quill.

// En release sous Windows, ne pas ouvrir de console à côté de la fenêtre.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai_settings;
mod browser;
mod commands;
mod history;

use std::process::ExitCode;

use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    init_tracing();

    // `generate_context!` lit `tauri.conf.json` à la compilation et embarque l'interface (`ui/`).
    let result = tauri::Builder::default()
        // La fenêtre n'est pas déclarée dans `tauri.conf.json` : elle est construite ici, avec
        // ses webviews (la barre et un webview par onglet).
        .setup(|app| {
            // Avant la fenêtre : les onglets enregistrent leurs visites dès le premier chargement.
            history::open_in_background(app.handle());
            // Réglages IA lus à part : le démarrage n'attend pas le disque.
            ai_settings::load_in_background(app.handle());
            browser::open_main_window(app.handle())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::navigate,
            commands::go_back,
            commands::go_forward,
            commands::reload,
            commands::tab_open,
            commands::tab_close,
            commands::tab_activate,
            commands::set_panel,
            commands::history_list,
            commands::history_delete,
            commands::history_clear,
            commands::ai_settings_get,
            commands::ai_settings_set,
            commands::ai_key_set,
            commands::ai_key_delete,
        ])
        .run(tauri::generate_context!());

    match result {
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
