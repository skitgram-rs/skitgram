//! Platform-neutral navigation state. The same routes are used on Windows and Android;
//! only the Slint shell decides whether a detail route is pushed or shown beside its list.

use crate::domain::{ChatId, UserId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MainTab {
    #[default]
    Chats,
    Calls,
    Settings,
    Profile,
}

impl MainTab {
    pub fn from_index(index: i32) -> Option<Self> {
        match index {
            0 => Some(Self::Chats),
            1 => Some(Self::Calls),
            2 => Some(Self::Settings),
            3 => Some(Self::Profile),
            _ => None,
        }
    }

    pub fn index(self) -> i32 {
        match self {
            Self::Chats => 0,
            Self::Calls => 1,
            Self::Settings => 2,
            Self::Profile => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsSection {
    Appearance,
    ChatFolders,
    Notifications,
    Privacy,
    DataAndStorage,
    Devices,
    Language,
    PremiumAndStars,
}

impl SettingsSection {
    pub fn from_index(index: i32) -> Option<Self> {
        match index {
            0 => Some(Self::Appearance),
            1 => Some(Self::ChatFolders),
            2 => Some(Self::Notifications),
            3 => Some(Self::Privacy),
            4 => Some(Self::DataAndStorage),
            5 => Some(Self::Devices),
            6 => Some(Self::Language),
            7 => Some(Self::PremiumAndStars),
            _ => None,
        }
    }

    pub fn index(self) -> i32 {
        match self {
            Self::Appearance => 0,
            Self::ChatFolders => 1,
            Self::Notifications => 2,
            Self::Privacy => 3,
            Self::DataAndStorage => 4,
            Self::Devices => 5,
            Self::Language => 6,
            Self::PremiumAndStars => 7,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetailRoute {
    Conversation(ChatId),
    ContactPicker,
    ContactProfile(UserId),
    MediaGallery(UserId),
    EditProfile,
    QrCode(UserId),
    GiftCatalog(UserId),
    Settings(SettingsSection),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NavigationState {
    active_tab: MainTab,
    details: Vec<DetailRoute>,
}

impl NavigationState {
    pub fn active_tab(&self) -> MainTab {
        self.active_tab
    }

    pub fn detail(&self) -> Option<&DetailRoute> {
        self.details.last()
    }

    pub fn select_tab(&mut self, tab: MainTab) {
        self.active_tab = tab;
        self.details.clear();
    }

    pub fn push(&mut self, route: DetailRoute) {
        self.details.push(route);
    }

    /// Returns true when a detail route was popped; false means the caller is at a root tab.
    pub fn back(&mut self) -> bool {
        self.details.pop().is_some()
    }

    pub fn is_root(&self) -> bool {
        self.details.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_routes_pop_before_leaving_root_tab() {
        let mut nav = NavigationState::default();
        nav.push(DetailRoute::Conversation(42));
        assert!(!nav.is_root());
        assert!(nav.back());
        assert!(nav.is_root());
        assert!(!nav.back());
    }

    #[test]
    fn selecting_a_different_tab_clears_details() {
        let mut nav = NavigationState::default();
        nav.push(DetailRoute::Conversation(42));
        nav.select_tab(MainTab::Calls);
        assert_eq!(nav.active_tab(), MainTab::Calls);
        assert!(nav.is_root());
    }

    #[test]
    fn primary_navigation_indices_include_profile_tab() {
        assert_eq!(MainTab::from_index(0), Some(MainTab::Chats));
        assert_eq!(MainTab::from_index(1), Some(MainTab::Calls));
        assert_eq!(MainTab::from_index(2), Some(MainTab::Settings));
        assert_eq!(MainTab::from_index(3), Some(MainTab::Profile));
        assert_eq!(MainTab::from_index(4), None);
        assert_eq!(MainTab::Chats.index(), 0);
        assert_eq!(MainTab::Calls.index(), 1);
        assert_eq!(MainTab::Settings.index(), 2);
        assert_eq!(MainTab::Profile.index(), 3);
    }

    #[test]
    fn settings_sections_have_stable_ui_indices() {
        for index in 0..8 {
            let section = SettingsSection::from_index(index).expect("valid settings index");
            assert_eq!(section.index(), index);
        }
        assert_eq!(SettingsSection::from_index(-1), None);
        assert_eq!(SettingsSection::from_index(8), None);
    }

    #[test]
    fn contact_profile_can_open_from_a_picker_and_back_returns_to_it() {
        let mut nav = NavigationState::default();
        nav.push(DetailRoute::Conversation(1));
        nav.push(DetailRoute::ContactPicker);
        nav.push(DetailRoute::ContactProfile(101));
        assert_eq!(nav.detail(), Some(&DetailRoute::ContactProfile(101)));
        assert!(nav.back());
        assert_eq!(nav.detail(), Some(&DetailRoute::ContactPicker));
        assert!(nav.back());
        assert_eq!(nav.detail(), Some(&DetailRoute::Conversation(1)));
    }

    #[test]
    fn settings_route_uses_the_shared_back_stack() {
        let mut nav = NavigationState::default();
        nav.select_tab(MainTab::Settings);
        nav.push(DetailRoute::Settings(SettingsSection::Privacy));
        assert_eq!(
            nav.detail(),
            Some(&DetailRoute::Settings(SettingsSection::Privacy))
        );
        assert!(nav.back());
        assert!(nav.is_root());
    }
}
