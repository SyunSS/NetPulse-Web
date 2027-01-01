use serde_json::{json, Value};

use super::session::{FrameMetrics, LoginSession, MouseButton};

struct KeySpec {
    key: String,
    code: String,
    windows_virtual_key_code: u32,
    text: Option<String>,
    modifiers: i64,
}

pub(crate) async fn dispatch_pointer(
    session: &LoginSession,
    message: &Value,
) -> Result<(), String> {
    let action = message
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| "pointer 缺少 action".to_string())?;
    let x = required_number(message, "x")?;
    let y = required_number(message, "y")?;
    let (css_x, css_y) = map_point(x, y, session.frame_metrics());
    match action {
        "move" => {
            let buttons = session.pressed().map(MouseButton::bit).unwrap_or(0);
            send_mouse(
                session,
                "mouseMoved",
                css_x,
                css_y,
                "none",
                buttons,
                0,
                0.0,
                0.0,
            )
            .await
        }
        "down" => {
            let button = parse_button(message)?;
            let current = session.pressed().map(MouseButton::bit).unwrap_or(0);
            send_mouse(
                session,
                "mouseMoved",
                css_x,
                css_y,
                "none",
                current,
                0,
                0.0,
                0.0,
            )
            .await?;
            send_mouse(
                session,
                "mousePressed",
                css_x,
                css_y,
                button.name(),
                button.bit(),
                1,
                0.0,
                0.0,
            )
            .await?;
            session.set_pressed(Some(button));
            Ok(())
        }
        "up" => {
            let button = parse_button(message)?;
            send_mouse(
                session,
                "mouseReleased",
                css_x,
                css_y,
                button.name(),
                0,
                1,
                0.0,
                0.0,
            )
            .await?;
            if session.pressed() == Some(button) {
                session.set_pressed(None);
            }
            Ok(())
        }
        "click" => {
            let button = parse_button(message)?;
            let current = session.pressed().map(MouseButton::bit).unwrap_or(0);
            send_mouse(
                session,
                "mouseMoved",
                css_x,
                css_y,
                "none",
                current,
                0,
                0.0,
                0.0,
            )
            .await?;
            send_mouse(
                session,
                "mousePressed",
                css_x,
                css_y,
                button.name(),
                button.bit(),
                1,
                0.0,
                0.0,
            )
            .await?;
            send_mouse(
                session,
                "mouseReleased",
                css_x,
                css_y,
                button.name(),
                0,
                1,
                0.0,
                0.0,
            )
            .await
        }
        "wheel" => {
            let delta_x = number_or_zero(message, "delta_x")?;
            let delta_y = number_or_zero(message, "delta_y")?;
            send_mouse(
                session,
                "mouseWheel",
                css_x,
                css_y,
                "none",
                0,
                0,
                delta_x,
                delta_y,
            )
            .await
        }
        _ => Err("不支持的 pointer action".to_string()),
    }
}

pub(crate) async fn dispatch_key(session: &LoginSession, message: &Value) -> Result<(), String> {
    let action = message
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| "key 缺少 action".to_string())?;
    match action {
        "text" => {
            let text = message
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "key text 缺少 text".to_string())?;
            if text.is_empty() {
                return Ok(());
            }
            session
                .page()
                .call("Input.insertText", json!({ "text": text }))
                .await
                .map_err(|error| format!("文本输入失败: {error}"))?;
            Ok(())
        }
        "press" => {
            let raw = message
                .get("key")
                .and_then(Value::as_str)
                .ok_or_else(|| "key press 缺少 key".to_string())?;
            let provided_code = message
                .get("code")
                .and_then(Value::as_str)
                .filter(|code| !code.is_empty());
            let spec = parse_key_combo(raw, provided_code)?;
            let down_type = if spec.text.is_some() {
                "keyDown"
            } else {
                "rawKeyDown"
            };
            let mut down = json!({
                "type": down_type,
                "key": spec.key,
                "code": spec.code,
                "windowsVirtualKeyCode": spec.windows_virtual_key_code,
                "nativeVirtualKeyCode": spec.windows_virtual_key_code,
                "modifiers": spec.modifiers,
                "autoRepeat": false,
                "isKeypad": false,
                "location": 0
            });
            if let Some(text) = &spec.text {
                down["text"] = json!(text);
                down["unmodifiedText"] = json!(text);
            }
            session
                .page()
                .call("Input.dispatchKeyEvent", down)
                .await
                .map_err(|error| format!("按键事件失败: {error}"))?;
            let up = json!({
                "type": "keyUp",
                "key": spec.key,
                "code": spec.code,
                "windowsVirtualKeyCode": spec.windows_virtual_key_code,
                "nativeVirtualKeyCode": spec.windows_virtual_key_code,
                "modifiers": spec.modifiers,
                "autoRepeat": false,
                "isKeypad": false,
                "location": 0
            });
            session
                .page()
                .call("Input.dispatchKeyEvent", up)
                .await
                .map_err(|error| format!("按键事件失败: {error}"))?;
            Ok(())
        }
        _ => Err("不支持的 key action".to_string()),
    }
}

fn parse_button(message: &Value) -> Result<MouseButton, String> {
    match message.get("button") {
        None | Some(Value::Null) => Ok(MouseButton::Left),
        Some(Value::String(raw)) => MouseButton::parse(raw)
            .ok_or_else(|| "pointer button 仅支持 left、right、middle".to_string()),
        Some(_) => Err("pointer button 仅支持 left、right、middle".to_string()),
    }
}

fn required_number(message: &Value, field: &str) -> Result<f64, String> {
    let value = message
        .get(field)
        .and_then(Value::as_f64)
        .ok_or_else(|| format!("pointer 缺少数值字段 {field}"))?;
    if !value.is_finite() {
        return Err(format!("pointer 字段 {field} 不是有限数值"));
    }
    Ok(value)
}

fn number_or_zero(message: &Value, field: &str) -> Result<f64, String> {
    match message.get(field) {
        None | Some(Value::Null) => Ok(0.0),
        Some(value) => value
            .as_f64()
            .filter(|number| number.is_finite())
            .ok_or_else(|| format!("pointer 字段 {field} 不是有限数值")),
    }
}

fn map_point(x: f64, y: f64, metrics: FrameMetrics) -> (f64, f64) {
    let image_width = metrics.image_width.max(1) as f64;
    let image_height = metrics.image_height.max(1) as f64;
    let device_width = metrics.device_width.max(1.0);
    let device_height = metrics.device_height.max(1.0);
    let css_x = (x / image_width * device_width).clamp(0.0, device_width);
    let css_y = (y / image_height * device_height).clamp(0.0, device_height);
    (css_x, css_y)
}

async fn send_mouse(
    session: &LoginSession,
    event_type: &str,
    x: f64,
    y: f64,
    button: &str,
    buttons: i64,
    click_count: i64,
    delta_x: f64,
    delta_y: f64,
) -> Result<(), String> {
    let mut params = json!({
        "type": event_type,
        "x": x,
        "y": y,
        "button": button,
        "buttons": buttons,
        "clickCount": click_count,
        "modifiers": 0,
        "pointerType": "mouse"
    });
    if event_type == "mouseWheel" {
        params["deltaX"] = json!(delta_x);
        params["deltaY"] = json!(delta_y);
    }
    session
        .page()
        .call("Input.dispatchMouseEvent", params)
        .await
        .map_err(|error| format!("鼠标事件失败: {error}"))?;
    Ok(())
}

fn parse_key_combo(raw: &str, provided_code: Option<&str>) -> Result<KeySpec, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("按键不能为空".to_string());
    }
    let mut modifiers = 0i64;
    let main: String;
    if trimmed == "+" {
        main = "+".to_string();
    } else if trimmed.contains('+') {
        let mut parts: Vec<&str> = trimmed.split('+').collect();
        let main_part = parts.pop().unwrap_or_default().trim();
        if main_part.is_empty() {
            return Err("组合键缺少主键".to_string());
        }
        for part in parts {
            match part.trim().to_ascii_lowercase().as_str() {
                "control" | "ctrl" => modifiers |= 2,
                "alt" => modifiers |= 1,
                "shift" => modifiers |= 8,
                "meta" | "cmd" | "command" | "win" | "super" => modifiers |= 4,
                _ => return Err("不支持的组合键修饰符".to_string()),
            }
        }
        main = main_part.to_string();
    } else {
        main = trimmed.to_string();
    }

    let lower = main.to_ascii_lowercase();
    if let Some((key, code, vk, text)) = named_key(&lower) {
        let text = if modifiers & (1 | 2 | 4) == 0 {
            text.map(str::to_string)
        } else {
            None
        };
        return Ok(KeySpec {
            key: key.to_string(),
            code: provided_code.unwrap_or(code).to_string(),
            windows_virtual_key_code: vk,
            text,
            modifiers,
        });
    }
    if let Some(rest) = lower.strip_prefix('f') {
        if let Ok(number) = rest.parse::<u32>() {
            if (1..=12).contains(&number) {
                let label = format!("F{number}");
                return Ok(KeySpec {
                    key: label.clone(),
                    code: provided_code.unwrap_or(&label).to_string(),
                    windows_virtual_key_code: 111 + number,
                    text: None,
                    modifiers,
                });
            }
        }
    }
    let mut chars = main.chars();
    let Some(first) = chars.next() else {
        return Err("不支持的按键".to_string());
    };
    if chars.next().is_some() {
        return Err("不支持的按键".to_string());
    }
    let shift = modifiers & 8 != 0;
    let has_command_modifier = modifiers & (1 | 2 | 4) != 0;
    let shifted = if shift && first.is_ascii_lowercase() {
        first.to_ascii_uppercase()
    } else {
        first
    };
    let code = provided_code
        .map(str::to_string)
        .unwrap_or_else(|| default_code_for_char(first).to_string());
    let text = if has_command_modifier {
        None
    } else {
        Some(shifted.to_string())
    };
    Ok(KeySpec {
        key: shifted.to_string(),
        code,
        windows_virtual_key_code: default_virtual_key_for_char(first),
        text,
        modifiers,
    })
}

fn named_key(lower: &str) -> Option<(&'static str, &'static str, u32, Option<&'static str>)> {
    match lower {
        "enter" | "return" => Some(("Enter", "Enter", 13, Some("\r"))),
        "backspace" => Some(("Backspace", "Backspace", 8, None)),
        "tab" => Some(("Tab", "Tab", 9, None)),
        "escape" | "esc" => Some(("Escape", "Escape", 27, None)),
        "delete" | "del" => Some(("Delete", "Delete", 46, None)),
        "arrowup" | "up" => Some(("ArrowUp", "ArrowUp", 38, None)),
        "arrowdown" | "down" => Some(("ArrowDown", "ArrowDown", 40, None)),
        "arrowleft" | "left" => Some(("ArrowLeft", "ArrowLeft", 37, None)),
        "arrowright" | "right" => Some(("ArrowRight", "ArrowRight", 39, None)),
        "home" => Some(("Home", "Home", 36, None)),
        "end" => Some(("End", "End", 35, None)),
        "pageup" => Some(("PageUp", "PageUp", 33, None)),
        "pagedown" => Some(("PageDown", "PageDown", 34, None)),
        "insert" | "ins" => Some(("Insert", "Insert", 45, None)),
        " " | "space" | "spacebar" => Some((" ", "Space", 32, Some(" "))),
        "control" | "ctrl" => Some(("Control", "ControlLeft", 17, None)),
        "shift" => Some(("Shift", "ShiftLeft", 16, None)),
        "alt" => Some(("Alt", "AltLeft", 18, None)),
        "meta" | "cmd" | "command" | "win" | "super" => Some(("Meta", "MetaLeft", 91, None)),
        _ => None,
    }
}

fn default_code_for_char(character: char) -> &'static str {
    match character {
        ' ' => "Space",
        '-' => "Minus",
        '=' => "Equal",
        '[' => "BracketLeft",
        ']' => "BracketRight",
        '\\' => "Backslash",
        ';' => "Semicolon",
        '\'' => "Quote",
        '`' => "Backquote",
        ',' => "Comma",
        '.' => "Period",
        '/' => "Slash",
        'a'..='z' => match character {
            'a' => "KeyA",
            'b' => "KeyB",
            'c' => "KeyC",
            'd' => "KeyD",
            'e' => "KeyE",
            'f' => "KeyF",
            'g' => "KeyG",
            'h' => "KeyH",
            'i' => "KeyI",
            'j' => "KeyJ",
            'k' => "KeyK",
            'l' => "KeyL",
            'm' => "KeyM",
            'n' => "KeyN",
            'o' => "KeyO",
            'p' => "KeyP",
            'q' => "KeyQ",
            'r' => "KeyR",
            's' => "KeyS",
            't' => "KeyT",
            'u' => "KeyU",
            'v' => "KeyV",
            'w' => "KeyW",
            'x' => "KeyX",
            'y' => "KeyY",
            _ => "KeyZ",
        },
        'A'..='Z' => match character {
            'A' => "KeyA",
            'B' => "KeyB",
            'C' => "KeyC",
            'D' => "KeyD",
            'E' => "KeyE",
            'F' => "KeyF",
            'G' => "KeyG",
            'H' => "KeyH",
            'I' => "KeyI",
            'J' => "KeyJ",
            'K' => "KeyK",
            'L' => "KeyL",
            'M' => "KeyM",
            'N' => "KeyN",
            'O' => "KeyO",
            'P' => "KeyP",
            'Q' => "KeyQ",
            'R' => "KeyR",
            'S' => "KeyS",
            'T' => "KeyT",
            'U' => "KeyU",
            'V' => "KeyV",
            'W' => "KeyW",
            'X' => "KeyX",
            'Y' => "KeyY",
            _ => "KeyZ",
        },
        '0' => "Digit0",
        '1' => "Digit1",
        '2' => "Digit2",
        '3' => "Digit3",
        '4' => "Digit4",
        '5' => "Digit5",
        '6' => "Digit6",
        '7' => "Digit7",
        '8' => "Digit8",
        '9' => "Digit9",
        _ => "",
    }
}

fn default_virtual_key_for_char(character: char) -> u32 {
    if character.is_ascii_alphanumeric() {
        character.to_ascii_uppercase() as u32
    } else if character == ' ' {
        32
    } else {
        0
    }
}
