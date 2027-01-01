use crate::measurement::model::{
    Artifact, AttemptError, InvalidReason, Playback, Sample, TimelineEvent, Validity,
};

#[derive(Debug, Clone)]
pub struct CaptureOutcome {
    pub validity: Validity,
    pub invalid_reasons: Vec<InvalidReason>,
    pub playback: Option<Playback>,
    pub error: Option<AttemptError>,
    pub samples: Vec<Sample>,
    pub artifacts: Vec<Artifact>,
    pub events: Vec<TimelineEvent>,
}

impl CaptureOutcome {
    pub fn valid() -> Self {
        Self {
            validity: Validity::Valid,
            invalid_reasons: Vec::new(),
            playback: None,
            error: None,
            samples: Vec::new(),
            artifacts: Vec::new(),
            events: Vec::new(),
        }
    }

    pub fn invalid(reason: InvalidReason) -> Self {
        Self {
            validity: Validity::Invalid,
            invalid_reasons: vec![reason],
            ..Self::valid()
        }
    }
}
