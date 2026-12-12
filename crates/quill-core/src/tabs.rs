//! Liste des onglets ouverts : leur ordre, l'onglet actif, et l'URL, le titre et l'état de
//! chargement de chaque page.
//!
//! Ce module ne connaît pas les webviews : `src-tauri` crée, affiche et ferme les webviews en
//! suivant ce que ce modèle décide. Tout se teste donc sans fenêtre.

use std::time::{Duration, Instant};

use serde::Serialize;

/// Nombre maximal d'onglets ouverts en même temps.
///
/// Protège la mémoire contre une page qui appelle `window.open` en boucle.
pub const MAX_TABS: usize = 100;

/// Longueur maximale gardée pour le titre d'une page, en caractères.
///
/// Le titre vient de la page visitée : sans plafond, une page hostile pourrait envoyer des
/// titres de plusieurs Mo en boucle, gardés en mémoire et recopiés vers la fenêtre et la barre.
pub const MAX_TITLE_CHARS: usize = 512;

/// Longueur maximale gardée pour l'URL d'une page, en caractères (même raison que le titre).
pub const MAX_URL_CHARS: usize = 2048;

/// Délai minimal entre deux onglets ouverts par la même page (`target=_blank`, `window.open`).
///
/// `WebView2` ne bloque pas les popups et Tauri ne dit pas si l'utilisateur a cliqué : sans ce
/// délai, une page pourrait ouvrir des dizaines d'onglets par seconde.
pub const POPUP_INTERVAL: Duration = Duration::from_secs(1);

/// URL d'un onglet vide : aucun appel réseau.
pub const BLANK_URL: &str = "about:blank";

/// Identifiant d'un onglet.
///
/// Un newtype (une structure qui enveloppe un seul `u32`) : le compilateur refuse de confondre
/// un id d'onglet avec un autre entier. Les ids ne sont jamais réutilisés : un message tardif
/// d'un onglet fermé ne peut pas viser un nouvel onglet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
// `transparent` : sérialisé comme le nombre seul (`3`), pas comme `{"0":3}`.
#[serde(transparent)]
pub struct TabId(u32);

impl TabId {
    /// Le nombre derrière l'id (pour construire un label de webview, par exemple).
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl From<u32> for TabId {
    /// Un id reçu de l'interface. Il n'est pas forcément valide : le modèle refuse les ids
    /// inconnus ([`TabsError::UnknownTab`]).
    fn from(raw: u32) -> Self {
        Self(raw)
    }
}

/// Un onglet et l'état de sa page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    id: TabId,
    url: String,
    title: String,
    loading: bool,
    /// Quand cet onglet a ouvert un onglet pour la dernière fois (voir [`POPUP_INTERVAL`]).
    last_popup: Option<Instant>,
}

impl Tab {
    fn blank(id: TabId) -> Self {
        Self {
            id,
            url: BLANK_URL.to_owned(),
            title: String::new(),
            loading: false,
            last_popup: None,
        }
    }

    /// Identifiant de l'onglet.
    #[must_use]
    pub const fn id(&self) -> TabId {
        self.id
    }

    /// URL de la page (au plus [`MAX_URL_CHARS`] caractères).
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Titre de la page (au plus [`MAX_TITLE_CHARS`] caractères, vide s'il n'est pas connu).
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Vrai pendant le chargement de la page.
    #[must_use]
    pub const fn loading(&self) -> bool {
        self.loading
    }
}

/// Raison pour laquelle une opération sur les onglets est refusée.
///
/// `src-tauri` la traduit en erreur de commande sans détail pour l'interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TabsError {
    /// Aucun onglet ouvert ne porte cet id (déjà fermé, ou id inventé).
    #[error("cet onglet n'existe pas")]
    UnknownTab,
    /// [`MAX_TABS`] onglets sont déjà ouverts.
    #[error("trop d'onglets ouverts")]
    TooManyTabs,
}

/// Ce qu'a changé la fermeture d'un onglet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseOutcome {
    /// L'onglet fermé n'était pas l'onglet actif : l'onglet actif ne change pas.
    ActiveUnchanged,
    /// L'onglet fermé était actif : cet onglet (voisin de droite, sinon de gauche) l'est devenu.
    ActiveChanged(TabId),
    /// C'était le dernier onglet : la liste est vide, l'appelant doit en rouvrir un.
    WasLast,
}

/// Les onglets ouverts, dans l'ordre d'affichage.
#[derive(Debug, Default)]
pub struct Tabs {
    /// Les onglets, dans l'ordre d'affichage.
    list: Vec<Tab>,
    active: Option<TabId>,
    /// Dernier id distribué (0 : aucun). Ne fait qu'augmenter.
    last_id: u32,
}

impl Tabs {
    /// Ajoute un onglet vide (`about:blank`) juste après `after`, ou à la fin si `after` vaut
    /// `None` ou n'existe plus. L'onglet actif ne change pas : l'appelant l'active une fois son
    /// webview créé.
    ///
    /// # Errors
    ///
    /// [`TabsError::TooManyTabs`] si [`MAX_TABS`] onglets sont déjà ouverts.
    pub fn open(&mut self, after: Option<TabId>) -> Result<TabId, TabsError> {
        if self.list.len() >= MAX_TABS {
            return Err(TabsError::TooManyTabs);
        }
        // Plus de 4 milliards d'ouvertures : impossible en pratique, mais on refuse plutôt que
        // de réutiliser un id.
        let raw = self.last_id.checked_add(1).ok_or(TabsError::TooManyTabs)?;
        self.last_id = raw;
        let id = TabId(raw);
        let index = after
            .and_then(|origin| self.position(origin))
            .map_or(self.list.len(), |origin_index| origin_index + 1);
        self.list.insert(index, Tab::blank(id));
        Ok(id)
    }

    /// Ferme l'onglet `id`. S'il était actif, son voisin de droite devient actif, sinon celui
    /// de gauche.
    ///
    /// # Errors
    ///
    /// [`TabsError::UnknownTab`] si l'onglet n'existe pas.
    pub fn close(&mut self, id: TabId) -> Result<CloseOutcome, TabsError> {
        let index = self.position(id).ok_or(TabsError::UnknownTab)?;
        self.list.remove(index);
        if self.active != Some(id) {
            return Ok(CloseOutcome::ActiveUnchanged);
        }
        // Après le retrait, le voisin de droite a pris la place `index`.
        let next = self
            .list
            .get(index)
            .or_else(|| index.checked_sub(1).and_then(|left| self.list.get(left)))
            .map(Tab::id);
        self.active = next;
        Ok(next.map_or(CloseOutcome::WasLast, CloseOutcome::ActiveChanged))
    }

    /// Fait de `id` l'onglet actif.
    ///
    /// # Errors
    ///
    /// [`TabsError::UnknownTab`] si l'onglet n'existe pas.
    pub fn activate(&mut self, id: TabId) -> Result<(), TabsError> {
        if self.position(id).is_none() {
            return Err(TabsError::UnknownTab);
        }
        self.active = Some(id);
        Ok(())
    }

    /// L'onglet actif, s'il y en a un.
    #[must_use]
    pub const fn active(&self) -> Option<TabId> {
        self.active
    }

    /// L'onglet `id`, s'il est ouvert.
    #[must_use]
    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.list.iter().find(|tab| tab.id == id)
    }

    /// Les onglets, dans l'ordre d'affichage.
    #[must_use]
    pub fn as_slice(&self) -> &[Tab] {
        &self.list
    }

    /// Nombre d'onglets ouverts.
    #[must_use]
    pub fn len(&self) -> usize {
        self.list.len()
    }

    /// Vrai si aucun onglet n'est ouvert.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Enregistre l'URL de la page de l'onglet `id`, coupée à [`MAX_URL_CHARS`] caractères.
    ///
    /// Renvoie l'onglet mis à jour, ou `None` s'il a été fermé entre-temps (la mise à jour est
    /// alors ignorée : un hook de page peut arriver après la fermeture).
    pub fn set_url(&mut self, id: TabId, url: &str) -> Option<&Tab> {
        let tab = self.get_mut(id)?;
        replace_truncated(&mut tab.url, url, MAX_URL_CHARS);
        Some(tab)
    }

    /// Enregistre le titre de la page de l'onglet `id`, coupé à [`MAX_TITLE_CHARS`] caractères.
    ///
    /// Renvoie l'onglet mis à jour, ou `None` s'il a été fermé entre-temps.
    pub fn set_title(&mut self, id: TabId, title: &str) -> Option<&Tab> {
        let tab = self.get_mut(id)?;
        replace_truncated(&mut tab.title, title, MAX_TITLE_CHARS);
        Some(tab)
    }

    /// Enregistre l'état de chargement de l'onglet `id`.
    ///
    /// Renvoie l'onglet mis à jour, ou `None` s'il a été fermé entre-temps.
    pub fn set_loading(&mut self, id: TabId, loading: bool) -> Option<&Tab> {
        let tab = self.get_mut(id)?;
        tab.loading = loading;
        Some(tab)
    }

    /// Dit si l'onglet `origin` peut ouvrir un onglet maintenant (`now`), et si oui le note.
    ///
    /// Refusé si `origin` n'est pas l'onglet actif (une page cachée ne doit pas passer au
    /// premier plan), ou s'il a déjà ouvert un onglet il y a moins de [`POPUP_INTERVAL`].
    /// L'instant est passé en paramètre pour pouvoir tester sans horloge réelle.
    pub fn allow_popup(&mut self, origin: TabId, now: Instant) -> bool {
        if self.active != Some(origin) {
            return false;
        }
        let Some(tab) = self.get_mut(origin) else {
            return false;
        };
        // `saturating_duration_since` vaut 0 si `now` est avant le dernier popup (pas de panique).
        let too_soon = tab
            .last_popup
            .is_some_and(|last| now.saturating_duration_since(last) < POPUP_INTERVAL);
        if too_soon {
            return false;
        }
        tab.last_popup = Some(now);
        true
    }

    fn position(&self, id: TabId) -> Option<usize> {
        self.list.iter().position(|tab| tab.id == id)
    }

    fn get_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.list.iter_mut().find(|tab| tab.id == id)
    }
}

/// Remplace le contenu de `target` par les `max_chars` premiers caractères de `text`.
///
/// `clear` + `push_str` réutilise la mémoire déjà réservée par `target` au lieu d'allouer une
/// nouvelle `String` à chaque mise à jour.
fn replace_truncated(target: &mut String, text: &str, max_chars: usize) {
    target.clear();
    target.push_str(truncate_chars(text, max_chars));
}

/// Les `max_chars` premiers caractères de `text` (sans allocation : c'est une sous-tranche).
///
/// La coupe se fait sur une frontière de caractère : couper au milieu d'un caractère UTF-8 sur
/// plusieurs octets ferait paniquer le découpage `&text[..n]`.
fn truncate_chars(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((byte_index, _)) => &text[..byte_index],
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BLANK_URL, CloseOutcome, MAX_TABS, MAX_TITLE_CHARS, MAX_URL_CHARS, POPUP_INTERVAL, TabId,
        Tabs, TabsError, truncate_chars,
    };
    use std::time::{Duration, Instant};

    /// Ids des onglets, dans l'ordre d'affichage.
    fn ids(tabs: &Tabs) -> Vec<u32> {
        tabs.as_slice().iter().map(|tab| tab.id().get()).collect()
    }

    /// `count` onglets ouverts à la fin, le premier actif.
    fn with_tabs(count: usize) -> Tabs {
        let mut tabs = Tabs::default();
        for _ in 0..count {
            tabs.open(None).unwrap();
        }
        tabs.activate(TabId(1)).unwrap();
        tabs
    }

    #[test]
    fn open_appends_blank_tabs_with_new_ids() {
        let mut tabs = Tabs::default();
        assert!(tabs.is_empty());
        assert_eq!(tabs.open(None), Ok(TabId(1)));
        assert_eq!(tabs.open(None), Ok(TabId(2)));
        assert_eq!(ids(&tabs), [1, 2]);
        let tab = tabs.get(TabId(1)).unwrap();
        assert_eq!(tab.url(), BLANK_URL);
        assert_eq!(tab.title(), "");
        assert!(!tab.loading());
        // Ouvrir n'active pas : l'appelant le fait une fois le webview créé.
        assert_eq!(tabs.active(), None);
    }

    #[test]
    fn open_after_places_tab_right_after_origin() {
        let mut tabs = with_tabs(3);
        assert_eq!(tabs.open(Some(TabId(1))), Ok(TabId(4)));
        assert_eq!(ids(&tabs), [1, 4, 2, 3]);
        // Un deuxième lien de l'onglet 1 se place juste après lui, avant le premier.
        assert_eq!(tabs.open(Some(TabId(1))), Ok(TabId(5)));
        assert_eq!(ids(&tabs), [1, 5, 4, 2, 3]);
    }

    #[test]
    fn open_after_closed_origin_goes_to_the_end() {
        let mut tabs = with_tabs(2);
        tabs.close(TabId(2)).unwrap();
        assert_eq!(tabs.open(Some(TabId(2))), Ok(TabId(3)));
        assert_eq!(ids(&tabs), [1, 3]);
    }

    #[test]
    fn open_refuses_beyond_the_limit() {
        let mut tabs = with_tabs(MAX_TABS);
        assert_eq!(tabs.len(), MAX_TABS);
        assert_eq!(tabs.open(None), Err(TabsError::TooManyTabs));
        assert_eq!(tabs.len(), MAX_TABS);
        // Une place libérée permet de rouvrir.
        tabs.close(TabId(2)).unwrap();
        assert!(tabs.open(None).is_ok());
    }

    #[test]
    fn ids_are_never_reused() {
        let mut tabs = with_tabs(2);
        tabs.close(TabId(2)).unwrap();
        assert_eq!(tabs.open(None), Ok(TabId(3)));
        tabs.close(TabId(1)).unwrap();
        tabs.close(TabId(3)).unwrap();
        assert_eq!(tabs.open(None), Ok(TabId(4)));
    }

    #[test]
    fn closing_active_tab_activates_right_neighbour() {
        let mut tabs = with_tabs(3);
        tabs.activate(TabId(2)).unwrap();
        assert_eq!(
            tabs.close(TabId(2)),
            Ok(CloseOutcome::ActiveChanged(TabId(3)))
        );
        assert_eq!(tabs.active(), Some(TabId(3)));
        assert_eq!(ids(&tabs), [1, 3]);
    }

    #[test]
    fn closing_active_last_position_activates_left_neighbour() {
        let mut tabs = with_tabs(3);
        tabs.activate(TabId(3)).unwrap();
        assert_eq!(
            tabs.close(TabId(3)),
            Ok(CloseOutcome::ActiveChanged(TabId(2)))
        );
        assert_eq!(tabs.active(), Some(TabId(2)));
    }

    #[test]
    fn closing_active_first_tab_activates_right_neighbour() {
        let mut tabs = with_tabs(2);
        assert_eq!(
            tabs.close(TabId(1)),
            Ok(CloseOutcome::ActiveChanged(TabId(2)))
        );
        assert_eq!(tabs.active(), Some(TabId(2)));
    }

    #[test]
    fn closing_without_active_tab_keeps_none() {
        let mut tabs = Tabs::default();
        tabs.open(None).unwrap();
        tabs.open(None).unwrap();
        assert_eq!(tabs.close(TabId(1)), Ok(CloseOutcome::ActiveUnchanged));
        assert_eq!(tabs.active(), None);
    }

    #[test]
    fn closing_inactive_tab_keeps_active() {
        let mut tabs = with_tabs(3);
        assert_eq!(tabs.close(TabId(2)), Ok(CloseOutcome::ActiveUnchanged));
        assert_eq!(tabs.active(), Some(TabId(1)));
    }

    #[test]
    fn closing_last_tab_empties_the_list() {
        let mut tabs = with_tabs(1);
        assert_eq!(tabs.close(TabId(1)), Ok(CloseOutcome::WasLast));
        assert!(tabs.is_empty());
        assert_eq!(tabs.active(), None);
    }

    #[test]
    fn unknown_ids_are_refused() {
        let mut tabs = with_tabs(1);
        assert_eq!(tabs.close(TabId(42)), Err(TabsError::UnknownTab));
        assert_eq!(tabs.activate(TabId(42)), Err(TabsError::UnknownTab));
        tabs.close(TabId(1)).unwrap();
        assert_eq!(tabs.close(TabId(1)), Err(TabsError::UnknownTab));
    }

    #[test]
    fn activate_changes_active_tab() {
        let mut tabs = with_tabs(2);
        tabs.activate(TabId(2)).unwrap();
        assert_eq!(tabs.active(), Some(TabId(2)));
    }

    #[test]
    fn updates_of_a_closed_tab_are_ignored() {
        let mut tabs = with_tabs(2);
        tabs.close(TabId(2)).unwrap();
        assert!(tabs.set_url(TabId(2), "https://exemple.fr/").is_none());
        assert!(tabs.set_title(TabId(2), "Exemple").is_none());
        assert!(tabs.set_loading(TabId(2), true).is_none());
        assert_eq!(tabs.get(TabId(1)).unwrap().url(), BLANK_URL);
    }

    #[test]
    fn updates_are_stored() {
        let mut tabs = with_tabs(1);
        let tab = tabs.set_url(TabId(1), "https://exemple.fr/").unwrap();
        assert_eq!(tab.url(), "https://exemple.fr/");
        let tab = tabs.set_title(TabId(1), "Exemple").unwrap();
        assert_eq!(tab.title(), "Exemple");
        assert!(tabs.set_loading(TabId(1), true).unwrap().loading());
    }

    #[test]
    fn long_title_and_url_are_capped_before_storage() {
        let mut tabs = with_tabs(1);
        let long = "é".repeat(10_000);
        let tab = tabs.set_title(TabId(1), &long).unwrap();
        assert_eq!(tab.title().chars().count(), MAX_TITLE_CHARS);
        let tab = tabs.set_url(TabId(1), &long).unwrap();
        assert_eq!(tab.url().chars().count(), MAX_URL_CHARS);
    }

    #[test]
    fn popups_are_limited_to_one_per_interval() {
        let mut tabs = with_tabs(1);
        let start = Instant::now();
        assert!(tabs.allow_popup(TabId(1), start));
        assert!(!tabs.allow_popup(TabId(1), start));
        assert!(
            !tabs.allow_popup(
                TabId(1),
                start
                    + POPUP_INTERVAL
                        .checked_sub(Duration::from_millis(1))
                        .unwrap()
            )
        );
        assert!(tabs.allow_popup(TabId(1), start + POPUP_INTERVAL));
    }

    #[test]
    fn popup_limit_is_per_tab() {
        let mut tabs = with_tabs(2);
        let start = Instant::now();
        assert!(tabs.allow_popup(TabId(1), start));
        tabs.activate(TabId(2)).unwrap();
        assert!(tabs.allow_popup(TabId(2), start));
    }

    #[test]
    fn only_the_active_tab_can_open_popups() {
        let mut tabs = with_tabs(2);
        let start = Instant::now();
        assert!(!tabs.allow_popup(TabId(2), start));
        assert!(!tabs.allow_popup(TabId(42), start));
        // Un refus ne compte pas comme un popup ouvert.
        tabs.activate(TabId(2)).unwrap();
        assert!(tabs.allow_popup(TabId(2), start));
    }

    #[test]
    fn earlier_instant_does_not_panic() {
        let mut tabs = with_tabs(1);
        let start = Instant::now() + POPUP_INTERVAL;
        assert!(tabs.allow_popup(TabId(1), start));
        assert!(!tabs.allow_popup(TabId(1), Instant::now()));
    }

    #[test]
    fn truncate_keeps_short_text() {
        assert_eq!(truncate_chars("abc", 5), "abc");
        assert_eq!(truncate_chars("abc", 3), "abc");
        assert_eq!(truncate_chars("", 3), "");
    }

    #[test]
    fn truncate_cuts_on_char_boundary() {
        // `é` et l'emoji font plusieurs octets : la coupe compte des caractères.
        assert_eq!(truncate_chars("ééé", 2), "éé");
        assert_eq!(truncate_chars("a🪶b", 2), "a🪶");
    }
}
