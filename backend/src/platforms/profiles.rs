use crate::capture::video::VideoCaptureHints;

pub(crate) fn builtin_hints(key: &str) -> Option<VideoCaptureHints> {
    let hints = match key {
        "youtube" => VideoCaptureHints::default(),
        "bilibili" => VideoCaptureHints {
            play_button_selectors: vec![".bpx-player-ctrl-play".to_string()],
            main_selectors: vec![".bpx-player-video-wrap".to_string()],
            login_text_patterns: vec!["试看30秒".to_string()],
            ..Default::default()
        },
        "qq" => VideoCaptureHints {
            ad_selectors: vec![".txp-post-ad".to_string()],
            ..Default::default()
        },
        "youku" => VideoCaptureHints {
            ad_selectors: vec!["#youku-advertise".to_string()],
            login_text_patterns: vec!["由于安全原因".to_string()],
            ..Default::default()
        },
        "mgtv" => VideoCaptureHints {
            ad_selectors: vec!["mango-ad-layer".to_string()],
            ..Default::default()
        },
        "sohu" => VideoCaptureHints {
            verify_text_patterns: vec!["拖动滑块完成拼图".to_string()],
            ..Default::default()
        },
        "pptv" => VideoCaptureHints {
            main_selectors: vec!["#pplive-player".to_string()],
            ..Default::default()
        },
        "netflix" => VideoCaptureHints::default(),
        _ => return None,
    };
    Some(hints)
}
