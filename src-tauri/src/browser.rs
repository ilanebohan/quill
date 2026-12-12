//! Fenêtre de Quill : la barre (webview `ui` : onglets et barre d'adresse) au-dessus des pages
//! web (un webview `tab-<id>` par onglet, un seul visible à la fois).
//!
//! C'est le seul module qui utilise les API `unstable` de Tauri (`Window::add_child`) : si elles
//! changent, il n'y a qu'ici à modifier.
//!
//! La liste des onglets ([`Tabs`]) est rangée dans l'état de l'application derrière un
//! `Mutex`. Règle : on ne touche jamais à un webview en tenant le verrou (voir [`with_tabs`]).

use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use quill_core::tabs::{BLANK_URL, CloseOutcome, Tab, TabId, Tabs, TabsError};
use serde::Serialize;
use tauri::webview::{DownloadEvent, NewWindowResponse, PageLoadEvent, PageLoadPayload};
use tauri::window::WindowBuilder;
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, PhysicalSize, Rect, Runtime, Url, Webview,
    WebviewBuilder, WebviewUrl, Window, WindowEvent,
};

/// Label de la fenêtre principale.
const WINDOW_LABEL: &str = "main";
/// Label du webview de la barre. La capability `ui.json` ne vise que lui.
const UI_LABEL: &str = "ui";
/// Début du label du webview de chaque onglet (`tab-1`, `tab-2`...). Aucune capability : les
/// pages n'ont aucun accès à l'IPC.
const TAB_LABEL_PREFIX: &str = "tab-";

/// Hauteur fixe du webview `ui`, en pixels logiques : rangée d'onglets (36) + barre d'adresse
/// (44).
const UI_HEIGHT: f64 = 80.0;
/// Taille initiale de la fenêtre, en pixels logiques.
const INITIAL_WIDTH: f64 = 1280.0;
const INITIAL_HEIGHT: f64 = 800.0;

/// La liste des onglets partagée entre les commandes et les hooks des pages.
///
/// `Mutex` : plusieurs threads lisent et modifient la liste ; le verrou garantit qu'un seul le
/// fait à la fois.
type SharedTabs = Mutex<Tabs>;

/// Verrou de la vue : un seul changement d'onglet visible (afficher l'un, cacher les autres) à
/// la fois.
///
/// Il est tenu pendant des appels aux webviews, qui attendent le thread principal : il ne doit
/// donc jamais être pris sur le thread principal (sinon blocage définitif), sauf au lancement,
/// avant que la boucle d'événements ne tourne. D'où des commandes d'onglet toutes `async`.
#[derive(Default)]
struct ViewLock(Mutex<()>);

/// Erreur d'une opération sur la fenêtre ou les onglets.
#[derive(Debug, thiserror::Error)]
pub enum BrowserError {
    /// Le webview de l'onglet n'existe pas.
    #[error("l'onglet est introuvable")]
    TabNotFound,
    /// La fenêtre principale n'existe pas (fermée).
    #[error("la fenêtre est introuvable")]
    WindowNotFound,
    /// La liste des onglets n'est pas dans l'état de l'application.
    #[error("la liste des onglets est introuvable")]
    StateMissing,
    /// Le modèle des onglets a refusé l'opération.
    #[error(transparent)]
    Tabs(#[from] TabsError),
    /// Tauri a refusé l'opération.
    #[error("opération refusée par la webview : {0}")]
    Tauri(#[from] tauri::Error),
    /// L'URL de départ n'a pas pu être construite.
    #[error("URL de départ invalide")]
    StartUrl,
}

/// Ce qui demande l'ouverture d'un onglet.
#[derive(Debug)]
pub enum OpenRequest {
    /// Bouton `+` ou Ctrl+T : onglet vide à la fin, curseur dans la barre d'adresse.
    NewTab,
    /// Lien `target=_blank`, `window.open` ou clic molette dans l'onglet `origin` : la page
    /// `url` s'ouvre dans un onglet placé juste après lui, et qui devient actif.
    Link {
        /// Onglet d'où vient le lien.
        origin: TabId,
        /// Page à ouvrir (déjà filtrée par [`is_navigation_allowed`]).
        url: Url,
    },
}

/// Où mettre le focus clavier après un changement d'onglet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    /// Dans la page de l'onglet actif.
    Page,
    /// Dans le champ de la barre d'adresse.
    AddressBar,
    /// Ne pas toucher au focus.
    Unchanged,
}

/// Crée la fenêtre principale, la barre et un premier onglet vide.
///
/// # Errors
///
/// Renvoie une erreur si Tauri ne peut pas créer la fenêtre ou un webview.
pub fn open_main_window<R: Runtime>(app: &AppHandle<R>) -> Result<(), BrowserError> {
    // `manage` range la liste dans l'état de l'application : tout code qui a un `AppHandle`
    // (commandes, hooks) la retrouve. Avant la barre, qui la lit dès qu'elle est chargée.
    app.manage(SharedTabs::default());
    app.manage(ViewLock::default());

    let window = WindowBuilder::new(app, WINDOW_LABEL)
        .title(quill_core::APP_NAME)
        .inner_size(INITIAL_WIDTH, INITIAL_HEIGHT)
        .build()?;

    let (ui_bounds, _) = layout(LogicalSize::new(INITIAL_WIDTH, INITIAL_HEIGHT));
    window.add_child(ui_builder(app), ui_bounds.position, ui_bounds.size)?;

    // `window` est un handle peu coûteux à cloner (compteur de références interne).
    let resized_window = window.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::Resized(size) = event {
            relayout(&resized_window, *size);
        }
    });

    // Premier onglet : vide, curseur dans la barre d'adresse.
    open_tab(app, OpenRequest::NewTab)?;
    Ok(())
}

/// Ouvre un onglet, crée son webview et l'active.
///
/// Sous Windows, ne pas appeler depuis une commande synchrone ni un gestionnaire d'événement :
/// `Window::add_child` y bloque définitivement (bug `WebView2` documenté par Tauri).
///
/// # Errors
///
/// [`BrowserError::Tabs`] avec [`TabsError::TooManyTabs`] au-delà de 100 onglets, ou une erreur
/// de Tauri si le webview n'a pas pu être créé.
pub fn open_tab<R: Runtime>(
    app: &AppHandle<R>,
    request: OpenRequest,
) -> Result<TabId, BrowserError> {
    let (after, url, focus) = match request {
        OpenRequest::NewTab => (None, blank_url()?, Focus::AddressBar),
        OpenRequest::Link { origin, url } => (Some(origin), url, Focus::Page),
    };
    // Premier `?` : liste introuvable ; second `?` : refus du modèle (trop d'onglets).
    let id = with_tabs(app, |tabs| tabs.open(after))??;

    if let Err(error) = create_tab_webview(app, id, url) {
        // Sans webview, l'onglet ne doit pas rester dans la liste.
        match with_tabs(app, |tabs| tabs.close(id)) {
            // Cas rare : l'onglet en création était devenu actif entre-temps (son voisin a été
            // fermé). On affiche le nouvel onglet actif pour ne pas laisser la page vide.
            Ok(Ok(CloseOutcome::ActiveChanged(next))) => {
                if let Err(show_error) = show_tab(app, next, Focus::Page) {
                    tracing::warn!(error = %show_error, "onglet voisin non affiché");
                }
            }
            Ok(_) => {}
            Err(rollback) => tracing::warn!(error = %rollback, "onglet sans webview non retiré"),
        }
        return Err(error);
    }
    show_tab(app, id, focus)?;
    Ok(id)
}

/// Ferme l'onglet `id`. Fermer le dernier onglet en rouvre un vide.
///
/// Même contrainte que [`open_tab`] : peut créer un webview.
///
/// # Errors
///
/// [`BrowserError::Tabs`] avec [`TabsError::UnknownTab`] si l'onglet n'existe pas.
pub fn close_tab<R: Runtime>(app: &AppHandle<R>, id: TabId) -> Result<(), BrowserError> {
    let outcome = with_tabs(app, |tabs| tabs.close(id))??;
    if let Some(webview) = app.get_webview(&tab_label(id)) {
        if let Err(error) = webview.close() {
            tracing::warn!(%error, "webview de l'onglet non fermé");
        }
    } else {
        tracing::warn!("webview de l'onglet fermé introuvable");
    }
    match outcome {
        CloseOutcome::ActiveChanged(next) => show_tab(app, next, Focus::Page),
        CloseOutcome::ActiveUnchanged => {
            send_full_state(app, Focus::Unchanged);
            Ok(())
        }
        CloseOutcome::WasLast => open_tab(app, OpenRequest::NewTab).map(|_| ()),
    }
}

/// Active l'onglet `id` : sa page s'affiche et prend le focus, les autres sont cachées (pas
/// rechargées).
///
/// Ne pas appeler sur le thread principal : voir [`ViewLock`].
///
/// # Errors
///
/// [`BrowserError::Tabs`] avec [`TabsError::UnknownTab`] si l'onglet n'existe pas.
pub fn activate_tab<R: Runtime>(app: &AppHandle<R>, id: TabId) -> Result<(), BrowserError> {
    show_tab(app, id, Focus::Page)
}

/// Marque `id` comme actif, affiche son webview, cache les autres, puis met à jour le focus,
/// le titre de la fenêtre et la barre.
///
/// Tout le changement se fait sous le verrou de la vue ([`ViewLock`]) : deux changements
/// d'onglet simultanés (popup et clic, par exemple) ne peuvent pas se mélanger et laisser la
/// zone de page vide.
fn show_tab<R: Runtime>(app: &AppHandle<R>, id: TabId, focus: Focus) -> Result<(), BrowserError> {
    let view = app
        .try_state::<ViewLock>()
        .ok_or(BrowserError::StateMissing)?;
    // `_view` garde le verrou jusqu'à la fin de la fonction (un nom en `_x` garde la valeur,
    // contrairement à `_` seul qui la relâcherait tout de suite).
    let _view = view.0.lock().unwrap_or_else(PoisonError::into_inner);

    // On vérifie que le webview existe avant de changer l'onglet actif du modèle.
    let shown = app
        .get_webview(&tab_label(id))
        .ok_or(BrowserError::TabNotFound)?;

    // Sous le verrou de la liste : seulement le modèle et la préparation des messages.
    let (json, title) = with_tabs(app, |tabs| {
        tabs.activate(id)?;
        let title = tabs
            .get(id)
            .map_or_else(String::new, |tab| window_title(tab.title()));
        // `Ok::<_, TabsError>` précise au compilateur le type d'erreur de la closure (le `?`
        // ci-dessus ne suffit pas à le deviner).
        Ok::<_, TabsError>((full_state_json(tabs, focus), title))
    })??;

    let window = main_window(app)?;
    let page = page_bounds(&window)?;
    // On affiche le nouvel onglet avant de cacher l'ancien : pas de flash de fond vide.
    shown.set_bounds(page.into())?;
    shown.show()?;
    for webview in window.webviews() {
        let is_other_tab = tab_id_from_label(webview.label()).is_some_and(|other| other != id);
        // `if a && let ...` (édition 2024) : le `let` n'est essayé que si `a` est vrai.
        if is_other_tab && let Err(error) = webview.hide() {
            tracing::warn!(%error, "onglet non caché");
        }
    }

    let focus_result = match focus {
        Focus::Page => shown.set_focus(),
        Focus::AddressBar => app
            .get_webview(UI_LABEL)
            .map_or(Ok(()), |ui| ui.set_focus()),
        Focus::Unchanged => Ok(()),
    };
    if let Err(error) = focus_result {
        tracing::warn!(%error, "focus non déplacé");
    }
    if let Err(error) = window.set_title(&title) {
        tracing::warn!(%error, "titre de fenêtre non modifié");
    }
    if let Some(json) = json {
        send_to_ui(app, &json);
    }
    Ok(())
}

/// Le webview de l'onglet actif.
fn active_tab<R: Runtime>(app: &AppHandle<R>) -> Result<Webview<R>, BrowserError> {
    let id = with_tabs(app, |tabs| tabs.active())?.ok_or(BrowserError::TabNotFound)?;
    app.get_webview(&tab_label(id))
        .ok_or(BrowserError::TabNotFound)
}

/// Donne accès à la liste des onglets le temps de `change`, puis relâche le verrou.
///
/// `change` ne reçoit que la liste, pas de webview : impossible d'appeler un webview en tenant
/// le verrou. C'est voulu : un appel à un webview attend le thread principal, qui peut lui-même
/// attendre ce verrou (blocage définitif).
///
/// `M: Manager<R>` accepte tout ce qui donne accès à l'état de l'application (`AppHandle`,
/// `Webview`...).
fn with_tabs<R, M, T>(manager: &M, change: impl FnOnce(&mut Tabs) -> T) -> Result<T, BrowserError>
where
    R: Runtime,
    M: Manager<R>,
{
    let state = manager
        .try_state::<SharedTabs>()
        .ok_or(BrowserError::StateMissing)?;
    // Un verrou « empoisonné » veut dire qu'un thread a paniqué en le tenant. Les opérations du
    // modèle ne laissent pas la liste à moitié modifiée : on reprend la liste telle quelle.
    let mut tabs = state.lock().unwrap_or_else(|poisoned| {
        tracing::warn!("liste des onglets récupérée après une panique");
        poisoned.into_inner()
    });
    Ok(change(&mut tabs))
}

/// La fenêtre principale.
fn main_window<R: Runtime>(app: &AppHandle<R>) -> Result<Window<R>, BrowserError> {
    app.get_window(WINDOW_LABEL)
        .ok_or(BrowserError::WindowNotFound)
}

/// Place de la page dans la fenêtre actuelle.
fn page_bounds<R: Runtime>(window: &Window<R>) -> Result<Bounds, BrowserError> {
    let size = window.inner_size()?.to_logical(window.scale_factor()?);
    Ok(layout(size).1)
}

/// `about:blank` : aucun appel réseau.
fn blank_url() -> Result<Url, BrowserError> {
    Url::parse(BLANK_URL).map_err(|_| BrowserError::StartUrl)
}

/// Crée le webview de l'onglet `id` à la place de la page.
fn create_tab_webview<R: Runtime>(
    app: &AppHandle<R>,
    id: TabId,
    url: Url,
) -> Result<(), BrowserError> {
    let window = main_window(app)?;
    let page = page_bounds(&window)?;
    window.add_child(
        tab_builder(app, id, WebviewUrl::External(url)),
        page.position,
        page.size,
    )?;
    Ok(())
}

/// Label du webview de l'onglet `id` (`tab-7`).
fn tab_label(id: TabId) -> String {
    format!("{TAB_LABEL_PREFIX}{}", id.get())
}

/// L'onglet d'un label de webview (`tab-7` donne l'onglet 7), ou `None` si ce n'est pas un
/// label d'onglet (`ui`, `tab-x`...).
fn tab_id_from_label(label: &str) -> Option<TabId> {
    let digits = label.strip_prefix(TAB_LABEL_PREFIX)?;
    // `parse` accepterait aussi `+7` : on n'accepte que des chiffres.
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok().map(TabId::from)
}

/// Configure le webview de la barre : il ne peut afficher que l'interface locale de Quill.
///
/// L'IPC est déjà refusé à toute autre origine, mais sans ce filtre une page distante pourrait
/// prendre la place de la barre et afficher une fausse adresse.
fn ui_builder<R: Runtime>(app: &AppHandle<R>) -> WebviewBuilder<R> {
    // En développement, la CLI de Tauri sert `ui/` sur un serveur local (`devUrl`).
    let dev_url = if cfg!(debug_assertions) {
        app.config().build.dev_url.clone()
    } else {
        None
    };
    WebviewBuilder::new(UI_LABEL, WebviewUrl::App("index.html".into()))
        .on_navigation(move |url| {
            let allowed = is_ui_navigation_allowed(url, dev_url.as_ref());
            if !allowed {
                tracing::debug!(domain = url.host_str(), "navigation de la barre bloquée");
            }
            allowed
        })
        .on_page_load(|webview, payload| {
            // La barre vient d'être (re)chargée : elle ne connaît pas encore les onglets.
            if matches!(payload.event(), PageLoadEvent::Finished) {
                send_full_state(&webview, Focus::Unchanged);
            }
        })
}

/// Vrai si `url` est l'interface locale de Quill : `http(s)://tauri.localhost` (Windows),
/// `tauri://localhost` (macOS, Linux) ou, en développement, l'origine de `dev_url`.
fn is_ui_navigation_allowed(url: &Url, dev_url: Option<&Url>) -> bool {
    let host = url.host_str();
    match url.scheme() {
        "http" | "https" if host == Some("tauri.localhost") => true,
        "tauri" => host == Some("localhost"),
        _ => dev_url.is_some_and(|dev| dev.origin() == url.origin()),
    }
}

/// Configure le webview de l'onglet `id` : filtre de navigation, popups ouverts en onglet,
/// téléchargements refusés, et remontée de l'URL et du titre vers la barre.
///
/// Les closures `move` capturent `id` (une simple copie d'entier) : chaque hook sait de quel
/// onglet il vient.
fn tab_builder<R: Runtime>(app: &AppHandle<R>, id: TabId, url: WebviewUrl) -> WebviewBuilder<R> {
    // `on_new_window` ne reçoit pas le webview : on lui donne son propre `AppHandle`.
    let popup_app = app.clone();
    WebviewBuilder::new(tab_label(id), url)
        .on_navigation(|url| {
            let allowed = is_navigation_allowed(url);
            if !allowed {
                tracing::debug!(
                    scheme = url.scheme(),
                    domain = url.host_str(),
                    "navigation bloquée"
                );
            }
            allowed
        })
        .on_page_load(move |webview, payload| on_tab_page_load(&webview, id, &payload))
        .on_document_title_changed(move |webview, title| {
            on_tab_title_changed(&webview, id, &title);
        })
        .on_new_window(move |url, _features| on_tab_new_window(&popup_app, id, url))
        .on_download(|_webview, event| {
            if let DownloadEvent::Requested { url, .. } = event {
                tracing::debug!(domain = url.host_str(), "téléchargement refusé");
            }
            // `false` annule le téléchargement (hors jalon 1).
            false
        })
}

/// Seules les pages `http`, `https` et `about:blank` peuvent s'ouvrir dans un onglet.
///
/// Les sous-domaines de `localhost` sont refusés : sous Windows, Tauri y sert l'interface de
/// Quill (`http://tauri.localhost`) et l'IPC (`http://ipc.localhost`). `localhost` lui-même reste
/// permis (serveurs de dev).
fn is_navigation_allowed(url: &Url) -> bool {
    match url.scheme() {
        "http" | "https" => !url
            .host_str()
            .is_some_and(|host| host.ends_with(".localhost")),
        "about" => url.as_str() == BLANK_URL,
        _ => false,
    }
}

/// Une page demande une nouvelle fenêtre (`target=_blank`, `window.open`, clic molette) : on
/// refuse la fenêtre de `WebView2` et on ouvre l'URL dans un nouvel onglet après `origin`.
///
/// `NewWindowResponse::Create` exigerait une fenêtre complète, pas un onglet. Conséquence : la
/// page ouverte n'a pas de `window.opener` (elle ne peut pas piloter la page d'origine).
///
/// Seul l'onglet actif peut ouvrir un onglet, et au plus un par seconde (voir
/// `Tabs::allow_popup`) : `WebView2` ne bloque pas les popups et Tauri ne
/// dit pas si l'utilisateur a cliqué. Sans ce filtre, une page cachée pourrait ouvrir un onglet
/// qui passe au premier plan et prend le focus clavier pendant que l'utilisateur tape ailleurs.
fn on_tab_new_window<R: Runtime>(
    app: &AppHandle<R>,
    origin: TabId,
    url: Url,
) -> NewWindowResponse<R> {
    if !is_navigation_allowed(&url) {
        tracing::debug!(
            scheme = url.scheme(),
            domain = url.host_str(),
            "nouvelle fenêtre refusée"
        );
        return NewWindowResponse::Deny;
    }
    // Onglet caché, ou popup moins d'une seconde après le précédent : refus silencieux.
    let allowed = with_tabs(app, |tabs| tabs.allow_popup(origin, Instant::now()));
    if matches!(allowed, Ok(true)) {
        let app = app.clone();
        // On sort du gestionnaire d'événement avant de créer le webview : `add_child` bloque
        // définitivement sous Windows s'il est appelé ici. `spawn_blocking` lance la création
        // sur un thread réservé au code bloquant, hors du thread principal.
        tauri::async_runtime::spawn_blocking(move || {
            if let Err(error) = open_tab(&app, OpenRequest::Link { origin, url }) {
                // Cas attendu : une page qui ouvre des popups en boucle atteint le plafond.
                tracing::debug!(%error, "onglet du lien non ouvert");
            }
        });
    } else {
        tracing::debug!(
            domain = url.host_str(),
            "popup refusé (onglet caché ou trop rapide)"
        );
    }
    NewWindowResponse::Deny
}

/// Enregistre l'URL et l'état de chargement de la page, et les envoie à la barre.
///
/// `R: Runtime` : le code marche quel que soit le moteur de webview de Tauri (générique). Le
/// `'_` de `PageLoadPayload<'_>` dit que ce payload emprunte des données (l'URL) que Tauri garde
/// le temps de l'appel : on peut la lire ici, pas la conserver après.
fn on_tab_page_load<R: Runtime>(webview: &Webview<R>, id: TabId, payload: &PageLoadPayload<'_>) {
    let loading = matches!(payload.event(), PageLoadEvent::Started);
    let json = with_tabs(webview, |tabs| {
        tabs.set_loading(id, loading)?;
        // `set_url` coupe l'URL avant de la garder : la barre reçoit la version stockée.
        let tab = tabs.set_url(id, payload.url().as_str())?;
        to_json(&UiUpdate {
            tab: Some(id),
            url: Some(tab.url()),
            loading: Some(loading),
            ..UiUpdate::default()
        })
    });
    match json {
        Ok(Some(json)) => send_to_ui(webview, &json),
        // Onglet fermé entre-temps : rien à afficher.
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "état de la page non enregistré"),
    }
}

/// Enregistre le titre de la page ; s'il s'agit de l'onglet actif, le met aussi dans la
/// fenêtre (`<titre> - Quill`).
fn on_tab_title_changed<R: Runtime>(webview: &Webview<R>, id: TabId, title: &str) {
    let result = with_tabs(webview, |tabs| {
        let is_active = tabs.active() == Some(id);
        let tab = tabs.set_title(id, title)?;
        let window_title = is_active.then(|| window_title(tab.title()));
        let json = to_json(&UiUpdate {
            tab: Some(id),
            title: Some(tab.title()),
            ..UiUpdate::default()
        })?;
        Some((json, window_title))
    });
    let (json, window_title) = match result {
        Ok(Some(update)) => update,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(%error, "titre de la page non enregistré");
            return;
        }
    };
    if let Some(window_title) = window_title
        && let Err(error) = webview.window().set_title(&window_title)
    {
        tracing::warn!(%error, "titre de fenêtre non modifié");
    }
    send_to_ui(webview, &json);
}

/// Titre de la fenêtre pour un titre de page donné.
fn window_title(page_title: &str) -> String {
    let page_title = page_title.trim();
    if page_title.is_empty() {
        quill_core::APP_NAME.to_owned()
    } else {
        format!("{page_title} - {}", quill_core::APP_NAME)
    }
}

/// Un onglet tel que l'affiche la rangée d'onglets.
#[derive(Debug, Serialize)]
struct TabSummary<'a> {
    id: TabId,
    title: &'a str,
    loading: bool,
}

impl<'a> From<&'a Tab> for TabSummary<'a> {
    fn from(tab: &'a Tab) -> Self {
        Self {
            id: tab.id(),
            title: tab.title(),
            loading: tab.loading(),
        }
    }
}

/// Mise à jour envoyée à la barre. Les champs `None` ne sont pas envoyés (inchangés).
///
/// Deux formes :
/// - liste complète (`tabs` et `active`), avec l'URL, le titre et le chargement de l'onglet
///   actif : à l'ouverture, la fermeture ou l'activation d'un onglet ;
/// - un seul onglet (`tab`) : quand sa page change. La barre n'en reprend l'URL que si c'est
///   l'onglet actif.
#[derive(Debug, Default, Serialize)]
struct UiUpdate<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    tabs: Option<Vec<TabSummary<'a>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    active: Option<TabId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tab: Option<TabId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    loading: Option<bool>,
    /// Vrai pour mettre le curseur dans la barre d'adresse (nouvel onglet vide).
    // `Not::not(&false)` vaut vrai : le champ n'est envoyé que s'il vaut `true`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    focus: bool,
}

/// La liste complète des onglets, sérialisée pour la barre.
fn full_state_json(tabs: &Tabs, focus: Focus) -> Option<String> {
    let active = tabs.active().and_then(|id| tabs.get(id));
    to_json(&UiUpdate {
        tabs: Some(tabs.as_slice().iter().map(TabSummary::from).collect()),
        active: tabs.active(),
        tab: None,
        url: active.map(Tab::url),
        title: active.map(Tab::title),
        loading: active.map(Tab::loading),
        focus: focus == Focus::AddressBar,
    })
}

/// Envoie la liste complète des onglets à la barre.
fn send_full_state<R: Runtime, M: Manager<R>>(manager: &M, focus: Focus) {
    match with_tabs(manager, |tabs| full_state_json(tabs, focus)) {
        Ok(Some(json)) => send_to_ui(manager, &json),
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "liste des onglets non envoyée"),
    }
}

/// `update` en JSON, ou `None` (avec un log) si la sérialisation échoue.
fn to_json(update: &UiUpdate<'_>) -> Option<String> {
    match serde_json::to_string(update) {
        Ok(json) => Some(json),
        Err(error) => {
            tracing::warn!(%error, "état de la barre non sérialisable");
            None
        }
    }
}

/// Appelle `window.quillUi.update(<json>)` dans la barre.
///
/// Le JSON vient de `serde_json` : l'URL et le titre (contrôlés par la page visitée) y sont
/// échappés, ils ne peuvent pas sortir de la chaîne pour exécuter du code dans la barre.
fn send_to_ui<R: Runtime, M: Manager<R>>(manager: &M, json: &str) {
    let Some(ui) = manager.get_webview(UI_LABEL) else {
        return;
    };
    // `?.` : si `app.js` n'est pas encore chargé, l'appel ne fait rien au lieu de lever une erreur.
    if let Err(error) = ui.eval(format!("window.quillUi?.update({json});")) {
        tracing::warn!(%error, "barre non mise à jour");
    }
}

/// Recalcule la place de la barre et de toutes les pages (visibles ou cachées) quand la
/// fenêtre change de taille.
fn relayout<R: Runtime>(window: &Window<R>, size: PhysicalSize<u32>) {
    let scale = match window.scale_factor() {
        Ok(scale) => scale,
        Err(error) => {
            tracing::warn!(%error, "facteur d'échelle inconnu");
            return;
        }
    };
    let (ui_bounds, page_bounds) = layout(size.to_logical(scale));
    for webview in window.webviews() {
        let bounds = if webview.label() == UI_LABEL {
            ui_bounds
        } else if tab_id_from_label(webview.label()).is_some() {
            page_bounds
        } else {
            continue;
        };
        if let Err(error) = webview.set_bounds(bounds.into()) {
            tracing::warn!(%error, label = webview.label(), "webview non redimensionné");
        }
    }
}

/// Position et taille d'un webview, en pixels logiques.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Bounds {
    position: LogicalPosition<f64>,
    size: LogicalSize<f64>,
}

impl From<Bounds> for Rect {
    fn from(bounds: Bounds) -> Self {
        Rect {
            position: bounds.position.into(),
            size: bounds.size.into(),
        }
    }
}

/// Découpe la fenêtre : la barre en haut à hauteur fixe, la page dans tout le reste.
///
/// On ne se sert pas de `auto_resize` de Tauri : il étire les webviews proportionnellement, ce
/// qui changerait la hauteur de la barre.
fn layout(window: LogicalSize<f64>) -> (Bounds, Bounds) {
    let ui_height = UI_HEIGHT.min(window.height);
    let ui = Bounds {
        position: LogicalPosition::new(0.0, 0.0),
        size: LogicalSize::new(window.width, ui_height),
    };
    let page = Bounds {
        position: LogicalPosition::new(0.0, ui_height),
        size: LogicalSize::new(window.width, window.height - ui_height),
    };
    (ui, page)
}

/// Ouvre `url` dans l'onglet actif.
///
/// # Errors
///
/// Renvoie une erreur si l'onglet n'existe pas ou si la webview refuse la navigation.
pub fn navigate<R: Runtime>(app: &AppHandle<R>, url: Url) -> Result<(), BrowserError> {
    tracing::debug!(domain = url.host_str(), "navigation demandée");
    active_tab(app)?.navigate(url)?;
    Ok(())
}

/// Revient à la page précédente de l'onglet actif.
///
/// Tauri n'a pas d'API native pour l'historique : on exécute `history.back()` dans la page.
///
/// # Errors
///
/// Renvoie une erreur si l'onglet n'existe pas ou si le script n'a pas pu être lancé.
pub fn go_back<R: Runtime>(app: &AppHandle<R>) -> Result<(), BrowserError> {
    active_tab(app)?.eval("history.back();")?;
    Ok(())
}

/// Passe à la page suivante de l'onglet actif (`history.forward()` dans la page).
///
/// # Errors
///
/// Renvoie une erreur si l'onglet n'existe pas ou si le script n'a pas pu être lancé.
pub fn go_forward<R: Runtime>(app: &AppHandle<R>) -> Result<(), BrowserError> {
    active_tab(app)?.eval("history.forward();")?;
    Ok(())
}

/// Recharge la page de l'onglet actif.
///
/// # Errors
///
/// Renvoie une erreur si l'onglet n'existe pas ou si la webview refuse le rechargement.
pub fn reload<R: Runtime>(app: &AppHandle<R>) -> Result<(), BrowserError> {
    active_tab(app)?.reload()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        Focus, UI_HEIGHT, UiUpdate, full_state_json, is_navigation_allowed,
        is_ui_navigation_allowed, layout, tab_id_from_label, tab_label, window_title,
    };
    use quill_core::tabs::{TabId, Tabs};
    use tauri::{LogicalSize, Url};

    fn allowed(url: &str) -> bool {
        is_navigation_allowed(&Url::parse(url).unwrap())
    }

    #[test]
    fn web_pages_are_allowed() {
        assert!(allowed("https://exemple.fr/"));
        assert!(allowed("http://localhost:3000/"));
        assert!(allowed("about:blank"));
    }

    #[test]
    fn quill_origin_and_ipc_are_blocked() {
        assert!(!allowed("http://tauri.localhost/index.html"));
        assert!(!allowed("https://tauri.localhost/"));
        assert!(!allowed("http://ipc.localhost/navigate"));
        assert!(!allowed("tauri://localhost/"));
    }

    #[test]
    fn other_schemes_are_blocked() {
        assert!(!allowed("file:///C:/"));
        assert!(!allowed("javascript:alert(1)"));
        assert!(!allowed("data:text/html,x"));
        assert!(!allowed("about:config"));
    }

    fn ui_allowed(url: &str, dev_url: Option<&str>) -> bool {
        let dev_url = dev_url.map(|dev| Url::parse(dev).unwrap());
        is_ui_navigation_allowed(&Url::parse(url).unwrap(), dev_url.as_ref())
    }

    #[test]
    fn ui_stays_on_quill_origin() {
        assert!(ui_allowed("http://tauri.localhost/index.html", None));
        assert!(ui_allowed("https://tauri.localhost/", None));
        assert!(ui_allowed("tauri://localhost/index.html", None));
        assert!(ui_allowed(
            "http://127.0.0.1:1430/index.html",
            Some("http://127.0.0.1:1430/")
        ));
    }

    #[test]
    fn ui_refuses_any_other_page() {
        assert!(!ui_allowed("https://exemple.fr/", None));
        assert!(!ui_allowed("http://127.0.0.1:1430/", None));
        assert!(!ui_allowed(
            "http://127.0.0.1:9999/",
            Some("http://127.0.0.1:1430/")
        ));
        assert!(!ui_allowed("http://tauri.localhost.exemple.fr/", None));
        assert!(!ui_allowed("about:blank", None));
    }

    #[test]
    fn tab_labels_round_trip() {
        let id = TabId::from(7);
        assert_eq!(tab_label(id), "tab-7");
        assert_eq!(tab_id_from_label("tab-7"), Some(id));
        assert_eq!(
            tab_id_from_label(&tab_label(TabId::from(u32::MAX))),
            Some(TabId::from(u32::MAX))
        );
    }

    #[test]
    fn other_labels_are_not_tabs() {
        assert_eq!(tab_id_from_label("ui"), None);
        assert_eq!(tab_id_from_label("main"), None);
        assert_eq!(tab_id_from_label("tab-"), None);
        assert_eq!(tab_id_from_label("tab-x"), None);
        assert_eq!(tab_id_from_label("tab-+7"), None);
        assert_eq!(tab_id_from_label("tab--7"), None);
        assert_eq!(tab_id_from_label("tab-99999999999"), None);
        assert_eq!(tab_id_from_label("xtab-7"), None);
    }

    #[test]
    fn layout_keeps_ui_height_fixed() {
        let (ui, page) = layout(LogicalSize::new(1000.0, 600.0));
        assert!((UI_HEIGHT - 80.0).abs() < f64::EPSILON);
        assert!((ui.size.height - UI_HEIGHT).abs() < f64::EPSILON);
        assert!((ui.size.width - 1000.0).abs() < f64::EPSILON);
        assert!((page.position.y - UI_HEIGHT).abs() < f64::EPSILON);
        assert!((page.size.height - (600.0 - UI_HEIGHT)).abs() < f64::EPSILON);
    }

    #[test]
    fn layout_never_gives_a_negative_height() {
        let (ui, page) = layout(LogicalSize::new(300.0, 10.0));
        assert!((ui.size.height - 10.0).abs() < f64::EPSILON);
        assert!(page.size.height.abs() < f64::EPSILON);
    }

    #[test]
    fn window_title_appends_app_name() {
        assert_eq!(window_title("Exemple"), "Exemple - Quill");
        assert_eq!(window_title("  "), "Quill");
    }

    #[test]
    fn ui_update_escapes_hostile_title() {
        let update = UiUpdate {
            tab: Some(TabId::from(3)),
            title: Some("\"});alert(1);//</script>"),
            ..UiUpdate::default()
        };
        let json = serde_json::to_string(&update).unwrap();
        assert_eq!(json, r#"{"tab":3,"title":"\"});alert(1);//</script>"}"#);
    }

    #[test]
    fn full_state_lists_tabs_and_active_page() {
        let mut tabs = Tabs::default();
        let first = tabs.open(None).unwrap();
        let second = tabs.open(None).unwrap();
        tabs.activate(second).unwrap();
        tabs.set_title(first, "\"Un\"");
        tabs.set_url(second, "https://exemple.fr/");

        let json = full_state_json(&tabs, Focus::Page).unwrap();
        assert_eq!(
            json,
            r#"{"tabs":[{"id":1,"title":"\"Un\"","loading":false},{"id":2,"title":"","loading":false}],"active":2,"url":"https://exemple.fr/","title":"","loading":false}"#
        );
        let json = full_state_json(&tabs, Focus::AddressBar).unwrap();
        assert!(json.ends_with(r#","focus":true}"#));
    }
}
