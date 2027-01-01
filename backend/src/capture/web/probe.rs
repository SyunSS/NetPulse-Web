const SOURCE: &str = include_str!("probe.js");

pub(crate) fn render(state_name: &str, binding_name: &str) -> String {
    let state = serde_json::to_string(state_name).expect("probe state name serializes");
    let binding = serde_json::to_string(binding_name).expect("probe binding name serializes");
    SOURCE
        .replace("__STATE_NAME__", &state)
        .replace("__BINDING_NAME__", &binding)
}
