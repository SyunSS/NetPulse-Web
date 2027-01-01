#[derive(Debug, Clone, Default)]
pub struct VideoCaptureHints {
    pub platform_key: String,
    pub detect_only: bool,
    pub canvas_player: bool,
    pub play_button_selectors: Vec<String>,
    pub main_selectors: Vec<String>,
    pub ad_selectors: Vec<String>,
    pub preview_selectors: Vec<String>,
    pub ready_selectors: Vec<String>,
    pub login_text_patterns: Vec<String>,
    pub verify_text_patterns: Vec<String>,
    pub pre_roll_timeout_ms: Option<u64>,
}

impl VideoCaptureHints {
    pub fn has_main_selector(&self) -> bool {
        !self.main_selectors.is_empty()
    }

    pub fn has_ready_selector(&self) -> bool {
        !self.ready_selectors.is_empty()
    }

    pub fn has_gate_patterns(&self) -> bool {
        !self.login_text_patterns.is_empty() || !self.verify_text_patterns.is_empty()
    }
}
