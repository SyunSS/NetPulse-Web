use uuid::Uuid;

fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", Uuid::new_v4().simple())
}

pub fn task_id() -> String {
    new_id("tsk")
}

pub fn item_id() -> String {
    new_id("itm")
}

pub fn attempt_id() -> String {
    new_id("att")
}

pub fn sample_id() -> String {
    new_id("smp")
}

pub fn artifact_id() -> String {
    new_id("art")
}
