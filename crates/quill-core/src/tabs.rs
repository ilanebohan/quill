//! Liste des onglets ouverts : leur ordre, l'onglet actif, et l'URL, le titre et l'état de
//! chargement de chaque page.
//!
//! Ce module ne connaît pas les webviews : `src-tauri` crée, affiche et ferme les webviews en
//! suivant ce que ce modèle décide. Tout se teste donc sans fenêtre.

use std::time::{Duration, Instant};

use serde::Serialize;

use crate::history::{EntryId, VisitUrl};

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
    /// Dernière visite enregistrée dans l'historique pour cet onglet (voir
    /// [`Tabs::page_loaded`]).
    last_visit: Option<Visit>,
    /// Vrai pendant qu'un écrivain de titre tourne pour cet onglet (au plus un à la fois, voir
    /// [`Tabs::next_title_write`]).
    title_writer: bool,
}

/// Numéro d'une visite, unique parmi les onglets : distingue deux visites de la même URL dans
/// le même onglet (A, puis B, puis A).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisitNumber(u64);

/// Une visite de l'historique, vue depuis l'onglet qui l'a faite.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Visit {
    /// URL enregistrée (déjà nettoyée).
    url: VisitUrl,
    /// Numéro de cette visite.
    number: VisitNumber,
    /// Entrée de la base, `None` tant que l'écriture n'est pas terminée.
    entry: Option<EntryId>,
    /// Vrai tant que l'onglet affiche cette page (faux dès qu'il en charge une autre).
    on_page: bool,
    /// Vrai si le titre de l'onglet a changé depuis la dernière écriture du titre de l'entrée.
    title_dirty: bool,
}

impl Tab {
    fn blank(id: TabId) -> Self {
        Self {
            id,
            url: BLANK_URL.to_owned(),
            title: String::new(),
            loading: false,
            last_popup: None,
            last_visit: None,
            title_writer: false,
        }
    }

    /// Note qu'un écrivain de titre va tourner. Vrai si aucun ne tournait (l'appelant doit le
    /// lancer), faux s'il y en a déjà un (il verra le nouveau titre).
    fn claim_title_writer(&mut self) -> bool {
        let start = !self.title_writer;
        self.title_writer = true;
        start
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

    /// Entrée de l'historique de la page affichée, si elle est déjà écrite dans la base et que
    /// l'onglet n'est pas en train de charger une autre page. C'est l'entrée dont un nouveau
    /// titre doit compléter le titre.
    #[must_use]
    pub fn visit_entry(&self) -> Option<EntryId> {
        self.last_visit
            .as_ref()
            .filter(|visit| visit.on_page)
            .and_then(|visit| visit.entry)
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
    /// Dernier numéro de visite distribué (voir [`VisitNumber`]).
    last_visit_number: u64,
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

    /// Une page a fini de charger dans l'onglet `id` : dit s'il faut l'enregistrer dans
    /// l'historique. `url` vaut `None` pour une page qui n'entre pas dans l'historique
    /// (`about:blank`...).
    ///
    /// Renvoie le numéro de la nouvelle visite à enregistrer, ou `None` si c'est la même URL
    /// que la dernière visite de cet onglet (rechargement : l'onglet retrouve alors l'entrée de
    /// cette visite), si `url` vaut `None`, ou si l'onglet a été fermé.
    pub fn page_loaded(&mut self, id: TabId, url: Option<&VisitUrl>) -> Option<VisitNumber> {
        // Numéro réservé avant d'emprunter l'onglet (un seul emprunt mutable à la fois).
        let number = VisitNumber(self.last_visit_number.wrapping_add(1));
        let tab = self.get_mut(id)?;
        let Some(url) = url else {
            // Revenir ensuite à la page d'avant sera une nouvelle visite.
            tab.last_visit = None;
            return None;
        };
        if let Some(visit) = tab.last_visit.as_mut()
            && visit.url == *url
        {
            visit.on_page = true;
            return None;
        }
        tab.last_visit = Some(Visit {
            url: url.clone(),
            number,
            entry: None,
            on_page: true,
            title_dirty: false,
        });
        self.last_visit_number = number.0;
        Some(number)
    }

    /// L'onglet `id` commence à charger une autre page (ou la même) : les titres reçus à partir
    /// de maintenant ne sont plus ceux de la dernière visite.
    pub fn page_left(&mut self, id: TabId) {
        if let Some(visit) = self.get_mut(id).and_then(|tab| tab.last_visit.as_mut()) {
            visit.on_page = false;
        }
    }

    /// L'écriture dans la base de la visite `number` de l'onglet `id` est terminée, avec le
    /// titre `recorded_title` : retient son `entry`.
    ///
    /// Renvoie vrai si l'appelant doit lancer l'écrivain de titre (voir
    /// [`Tabs::next_title_write`]) : le titre a changé pendant l'écriture et aucun écrivain ne
    /// tourne pour cet onglet. Faux si la visite n'est plus celle de l'onglet.
    pub fn visit_recorded(
        &mut self,
        id: TabId,
        number: VisitNumber,
        entry: EntryId,
        recorded_title: &str,
    ) -> bool {
        let Some(tab) = self.get_mut(id) else {
            return false;
        };
        let Some(visit) = tab
            .last_visit
            .as_mut()
            .filter(|visit| visit.number == number)
        else {
            return false;
        };
        visit.entry = Some(entry);
        if !visit.on_page || tab.title == recorded_title {
            return false;
        }
        visit.title_dirty = true;
        tab.claim_title_writer()
    }

    /// Le titre de l'onglet `id` vient de changer (après [`Tabs::set_title`]) : il faudra le
    /// recopier dans l'entrée de l'historique de la page affichée.
    ///
    /// Renvoie vrai si l'appelant doit lancer l'écrivain de titre. Une page qui change de titre
    /// en boucle n'en lance qu'un : les changements suivants sont regroupés.
    pub fn title_changed(&mut self, id: TabId) -> bool {
        let Some(tab) = self.get_mut(id) else {
            return false;
        };
        let Some(visit) = tab
            .last_visit
            .as_mut()
            .filter(|visit| visit.on_page && visit.entry.is_some())
        else {
            // Entrée pas encore écrite : `visit_recorded` comparera le titre.
            return false;
        };
        visit.title_dirty = true;
        tab.claim_title_writer()
    }

    /// Pour l'écrivain de titre de l'onglet `id` : le prochain titre à écrire et son entrée,
    /// ou `None` s'il n'y a plus rien à écrire (l'écrivain doit alors s'arrêter : il est noté
    /// comme arrêté).
    ///
    /// Le titre renvoyé est le titre actuel : les titres intermédiaires ne sont jamais écrits,
    /// et le dernier gagne toujours.
    pub fn next_title_write(&mut self, id: TabId) -> Option<(EntryId, String)> {
        let tab = self.get_mut(id)?;
        let pending = tab
            .last_visit
            .as_mut()
            .filter(|visit| visit.on_page && visit.title_dirty)
            .and_then(|visit| {
                visit.title_dirty = false;
                visit.entry
            });
        let Some(entry) = pending else {
            tab.title_writer = false;
            return None;
        };
        Some((entry, tab.title.clone()))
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
pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> &str {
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
    use crate::history::{EntryId, VisitUrl, sanitize_url};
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

    /// Charge `url` dans l'onglet `id` et simule l'écriture de la visite (entrée `entry`, titre
    /// `title` au moment de l'écriture). Renvoie vrai s'il faut lancer l'écrivain de titre.
    fn record(tabs: &mut Tabs, id: TabId, url: &VisitUrl, entry: i64, title: &str) -> bool {
        let number = tabs.page_loaded(id, Some(url)).unwrap();
        tabs.visit_recorded(id, number, EntryId::from(entry), title)
    }

    fn entry_of(tabs: &Tabs, id: TabId) -> Option<EntryId> {
        tabs.get(id).unwrap().visit_entry()
    }

    #[test]
    fn reload_of_the_same_url_is_not_a_new_visit() {
        let mut tabs = with_tabs(2);
        let url = sanitize_url("https://exemple.fr/").unwrap();
        record(&mut tabs, TabId(1), &url, 4, "");
        tabs.page_left(TabId(1));
        assert_eq!(tabs.page_loaded(TabId(1), Some(&url)), None);
        // Après le rechargement, l'onglet retrouve l'entrée de sa visite.
        assert_eq!(entry_of(&tabs, TabId(1)), Some(EntryId::from(4)));
        // Même URL dans un autre onglet : nouvelle visite.
        assert!(tabs.page_loaded(TabId(2), Some(&url)).is_some());
    }

    #[test]
    fn new_url_is_a_new_visit() {
        let mut tabs = with_tabs(1);
        let first = sanitize_url("https://a.fr/").unwrap();
        let second = sanitize_url("https://b.fr/").unwrap();
        record(&mut tabs, TabId(1), &first, 7, "");
        assert_eq!(entry_of(&tabs, TabId(1)), Some(EntryId::from(7)));
        tabs.page_left(TabId(1));
        // Pendant le chargement de la page suivante, son titre ne doit pas aller sur l'entrée 7.
        assert_eq!(entry_of(&tabs, TabId(1)), None);
        assert!(tabs.page_loaded(TabId(1), Some(&second)).is_some());
        assert_eq!(entry_of(&tabs, TabId(1)), None);
        // Revenir à la première page est une nouvelle visite.
        assert!(tabs.page_loaded(TabId(1), Some(&first)).is_some());
    }

    #[test]
    fn page_outside_history_resets_the_visit() {
        let mut tabs = with_tabs(1);
        let url = sanitize_url("https://a.fr/").unwrap();
        assert!(tabs.page_loaded(TabId(1), Some(&url)).is_some());
        assert_eq!(tabs.page_loaded(TabId(1), None), None);
        assert!(tabs.page_loaded(TabId(1), Some(&url)).is_some());
    }

    #[test]
    fn late_write_of_an_old_visit_is_ignored() {
        let mut tabs = with_tabs(1);
        let first = sanitize_url("https://a.fr/").unwrap();
        let second = sanitize_url("https://b.fr/").unwrap();
        let old = tabs.page_loaded(TabId(1), Some(&first)).unwrap();
        let new = tabs.page_loaded(TabId(1), Some(&second)).unwrap();
        assert!(!tabs.visit_recorded(TabId(1), old, EntryId::from(1), ""));
        assert_eq!(entry_of(&tabs, TabId(1)), None);
        tabs.visit_recorded(TabId(1), new, EntryId::from(2), "");
        assert_eq!(entry_of(&tabs, TabId(1)), Some(EntryId::from(2)));
    }

    #[test]
    fn two_visits_of_the_same_url_do_not_mix() {
        // A, B, puis A de nouveau : les deux écritures de A finissent dans le désordre.
        let mut tabs = with_tabs(1);
        let a = sanitize_url("https://a.fr/").unwrap();
        let b = sanitize_url("https://b.fr/").unwrap();
        let first_a = tabs.page_loaded(TabId(1), Some(&a)).unwrap();
        tabs.page_loaded(TabId(1), Some(&b)).unwrap();
        let second_a = tabs.page_loaded(TabId(1), Some(&a)).unwrap();
        assert_ne!(first_a, second_a);
        tabs.visit_recorded(TabId(1), second_a, EntryId::from(20), "");
        tabs.visit_recorded(TabId(1), first_a, EntryId::from(10), "");
        assert_eq!(entry_of(&tabs, TabId(1)), Some(EntryId::from(20)));
    }

    #[test]
    fn write_finished_after_leaving_the_page_is_kept_quietly() {
        let mut tabs = with_tabs(1);
        let url = sanitize_url("https://a.fr/").unwrap();
        let number = tabs.page_loaded(TabId(1), Some(&url)).unwrap();
        tabs.page_left(TabId(1));
        tabs.set_title(TabId(1), "Titre de la page suivante");
        // L'onglet charge déjà une autre page : pas de titre à corriger.
        assert!(!tabs.visit_recorded(TabId(1), number, EntryId::from(3), ""));
        assert_eq!(entry_of(&tabs, TabId(1)), None);
        // Si c'était un rechargement, l'entrée est retrouvée.
        assert_eq!(tabs.page_loaded(TabId(1), Some(&url)), None);
        assert_eq!(entry_of(&tabs, TabId(1)), Some(EntryId::from(3)));
    }

    #[test]
    fn visits_of_a_closed_tab_are_ignored() {
        let mut tabs = with_tabs(2);
        let url = sanitize_url("https://a.fr/").unwrap();
        let number = tabs.page_loaded(TabId(2), Some(&url)).unwrap();
        tabs.close(TabId(2)).unwrap();
        assert_eq!(tabs.page_loaded(TabId(2), Some(&url)), None);
        tabs.page_left(TabId(2));
        assert!(!tabs.visit_recorded(TabId(2), number, EntryId::from(1), ""));
        assert!(!tabs.title_changed(TabId(2)));
        assert_eq!(tabs.next_title_write(TabId(2)), None);
    }

    #[test]
    fn title_known_at_write_time_needs_no_writer() {
        let mut tabs = with_tabs(1);
        let url = sanitize_url("https://a.fr/").unwrap();
        tabs.set_title(TabId(1), "A");
        assert!(!record(&mut tabs, TabId(1), &url, 1, "A"));
        assert_eq!(tabs.next_title_write(TabId(1)), None);
    }

    #[test]
    fn title_changed_during_the_write_is_written_after() {
        let mut tabs = with_tabs(1);
        let url = sanitize_url("https://a.fr/").unwrap();
        tabs.set_title(TabId(1), "Nouveau");
        // L'écriture a gardé l'ancien titre (vide) : un écrivain doit corriger.
        assert!(record(&mut tabs, TabId(1), &url, 1, ""));
        assert_eq!(
            tabs.next_title_write(TabId(1)),
            Some((EntryId::from(1), "Nouveau".to_owned()))
        );
        // Plus rien à écrire : l'écrivain s'arrête.
        assert_eq!(tabs.next_title_write(TabId(1)), None);
    }

    #[test]
    fn title_storm_gives_a_single_writer_with_the_latest_title() {
        let mut tabs = with_tabs(1);
        let url = sanitize_url("https://a.fr/").unwrap();
        record(&mut tabs, TabId(1), &url, 1, "");
        tabs.set_title(TabId(1), "1");
        assert!(tabs.title_changed(TabId(1)));
        // Une page qui change de titre en boucle : pas de nouvel écrivain.
        for index in 2..1_000 {
            tabs.set_title(TabId(1), &index.to_string());
            assert!(!tabs.title_changed(TabId(1)));
        }
        // L'écrivain lit le dernier titre, une seule fois.
        assert_eq!(
            tabs.next_title_write(TabId(1)),
            Some((EntryId::from(1), "999".to_owned()))
        );
        assert_eq!(tabs.next_title_write(TabId(1)), None);
        // Arrêté, il peut être relancé au prochain changement.
        tabs.set_title(TabId(1), "fin");
        assert!(tabs.title_changed(TabId(1)));
    }

    #[test]
    fn title_of_the_next_page_does_not_reach_the_old_entry() {
        let mut tabs = with_tabs(1);
        let url = sanitize_url("https://a.fr/").unwrap();
        record(&mut tabs, TabId(1), &url, 1, "");
        tabs.page_left(TabId(1));
        tabs.set_title(TabId(1), "Page B");
        assert!(!tabs.title_changed(TabId(1)));
        assert_eq!(tabs.next_title_write(TabId(1)), None);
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
