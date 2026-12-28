#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Overview,
    Hardware,
    Gaming,
    Performance,
    CoolingGpu,
    Network,
    Overlay,
    Recording,
    System,
    History,
    Settings,
}

impl Page {
    pub const fn id(self) -> i32 {
        match self {
            Self::Overview => 0,
            Self::Hardware => 1,
            Self::Gaming => 2,
            Self::Performance => 3,
            Self::CoolingGpu => 4,
            Self::Network => 5,
            Self::Overlay => 6,
            Self::Recording => 7,
            Self::System => 8,
            Self::History => 9,
            Self::Settings => 10,
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Hardware => "Hardware",
            Self::Gaming => "Gaming",
            Self::Performance => "Performance",
            Self::CoolingGpu => "Cooling & GPU",
            Self::Network => "Network",
            Self::Overlay => "Overlay",
            Self::Recording => "Recording",
            Self::System => "System",
            Self::History => "History",
            Self::Settings => "Settings",
        }
    }

    /// True while the page only describes a future feature instead of
    /// rendering real data. The Gaming page stopped being a placeholder
    /// with the game library (ticket 03); Network follows with
    /// ticket 15.
    pub const fn is_placeholder(self) -> bool {
        match self {
            Self::Overview
            | Self::Hardware
            | Self::Gaming
            | Self::Network
            | Self::CoolingGpu
            | Self::System
            | Self::Settings => false,
            Self::Performance | Self::Overlay | Self::Recording | Self::History => true,
        }
    }

    pub const fn from_id(id: i32) -> Option<Self> {
        match id {
            0 => Some(Self::Overview),
            1 => Some(Self::Hardware),
            2 => Some(Self::Gaming),
            3 => Some(Self::Performance),
            4 => Some(Self::CoolingGpu),
            5 => Some(Self::Network),
            6 => Some(Self::Overlay),
            7 => Some(Self::Recording),
            8 => Some(Self::System),
            9 => Some(Self::History),
            10 => Some(Self::Settings),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppEvent {
    Navigate(Page),
    ApplyTheme(crate::theme::ThemeId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppState {
    current_page: Page,
    theme: crate::theme::ThemeId,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            current_page: Page::Overview,
            theme: crate::theme::ThemeId::default(),
        }
    }
}

impl AppState {
    pub const fn current_page(self) -> Page {
        self.current_page
    }

    pub const fn theme(self) -> crate::theme::ThemeId {
        self.theme
    }

    /// Replaces the state with one seeded from persisted configuration
    /// (used once at startup; afterwards [`Self::dispatch`] owns changes).
    pub fn seed_theme(&mut self, theme: crate::theme::ThemeId) {
        self.theme = theme;
    }

    pub fn dispatch(&mut self, event: AppEvent) {
        match event {
            AppEvent::Navigate(page) => self.current_page = page,
            AppEvent::ApplyTheme(theme) => self.theme = theme,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_updates_state() {
        let mut state = AppState::default();
        state.dispatch(AppEvent::Navigate(Page::Hardware));
        assert_eq!(state.current_page(), Page::Hardware);
    }

    #[test]
    fn theme_events_update_state_without_changing_the_page() {
        use crate::theme::ThemeId;
        let mut state = AppState::default();
        assert_eq!(state.theme(), ThemeId::ViceCity);
        state.dispatch(AppEvent::ApplyTheme(ThemeId::Tactical));
        assert_eq!(state.theme(), ThemeId::Tactical);
        assert_eq!(state.current_page(), Page::Overview);
        state.seed_theme(ThemeId::Cyberpunk);
        assert_eq!(state.theme(), ThemeId::Cyberpunk);
    }

    #[test]
    fn invalid_page_ids_are_rejected() {
        assert_eq!(Page::from_id(-1), None);
        assert_eq!(Page::from_id(11), None);
    }

    #[test]
    fn gaming_page_is_no_longer_a_placeholder() {
        // Ticket 03: the Gaming page renders the real scanned library.
        assert!(!Page::Gaming.is_placeholder());
        assert!(!Page::Network.is_placeholder());
        assert!(!Page::Overview.is_placeholder());
        assert!(!Page::Hardware.is_placeholder());
        // Pages whose features are not built yet stay honest placeholders.
        assert!(Page::Performance.is_placeholder());
        assert!(Page::Recording.is_placeholder());
    }

    #[test]
    fn all_navigation_ids_have_a_title() {
        for id in 0..=10 {
            let page = Page::from_id(id).expect("known page id");
            assert!(!page.title().is_empty());
            assert_eq!(page.id(), id);
        }
    }
}
