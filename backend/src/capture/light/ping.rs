use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use super::support::{error, event, outcome, CaptureClock, SampleSet, VERSION};
use crate::capture::outcome::CaptureOutcome;
use crate::measurement::model::{
    InvalidReason, ModePolicy, ReasonCode, SampleStatus, Source, SourceKind, TimelineEvent,
    TimelineEventKind,
};

const SOURCE_NAME: &str = "netpulse-light-ping";

pub struct PingCapture {
    pub executable: PathBuf,
    pub probe_interval: Duration,
    pub reply_timeout: Duration,
}

impl PingCapture {
    pub fn new(
        executable: impl Into<PathBuf>,
        probe_interval: Duration,
        reply_timeout: Duration,
    ) -> Result<Self, &'static str> {
        let executable = executable.into();
        if executable.as_os_str().is_empty() {
            return Err("ping executable path must not be empty");
        }
        if reply_timeout.is_zero() {
            return Err("ping reply timeout must be positive");
        }
        Ok(Self {
            executable,
            probe_interval,
            reply_timeout,
        })
    }

    pub async fn capture(
        &self,
        target: &str,
        policy: &ModePolicy,
        cancel: CancellationToken,
    ) -> CaptureOutcome {
        let clock = CaptureClock::start();
        let mut samples = SampleSet::new(&policy.metric_ids, SOURCE_NAME);
        let event_source = source(SourceKind::Network);
        let mut events = Vec::new();
        let sample_budget = policy.window.max_samples;
        let wall_budget = policy.window.max_wall_ms;

        if wall_budget == Some(0) || sample_budget == Some(0) {
            samples.fill_pending(
                SampleStatus::NotCollected,
                ReasonCode::WindowClosed,
                Some("策略采样窗口为零，未发起 Ping".into()),
            );
            return outcome(samples, &clock, events, None);
        }
        if sample_budget.is_none() && wall_budget.is_none() {
            return blocked_outcome(
                samples,
                &clock,
                events,
                event_source,
                &policy.metric_ids,
                "Ping 策略缺少采样数量和时间上限".into(),
            );
        }
        if !valid_target(target) {
            return blocked_outcome(
                samples,
                &clock,
                events,
                event_source,
                &policy.metric_ids,
                "Ping 目标为空、以连字符开头或包含空白与控制字符".into(),
            );
        }

        events.push(event(
            TimelineEventKind::PingStart,
            &event_source,
            &clock,
            Some(target.to_string()),
            &policy.metric_ids,
        ));

        let deadline = wall_budget
            .map(|millis| tokio::time::Instant::now() + Duration::from_millis(millis));
        let cancelled = cancel.cancelled();
        tokio::pin!(cancelled);
        let deadline_wait = wait_until(deadline);
        tokio::pin!(deadline_wait);

        let mut rtts = Vec::new();
        let mut sent = 0u64;
        let mut lost = 0u64;

        loop {
            if sample_budget.is_some_and(|limit| sent >= u64::from(limit)) {
                break;
            }
            if deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
                if sample_budget.is_some() {
                    record_rtts(&mut samples, &rtts);
                    record_loss(&mut samples, sent, lost);
                    let message = format!("Ping 在完成采样预算前达到时间上限，已完成 {sent} 次");
                    events.push(event(
                        TimelineEventKind::CollectTimeout,
                        &event_source,
                        &clock,
                        Some(message.clone()),
                        &policy.metric_ids,
                    ));
                    return timed_out_outcome(samples, &clock, events, message);
                }
                break;
            }

            let executable = self.executable.clone();
            let target_owned = target.to_string();
            let reply_timeout = self.reply_timeout;
            let mut probe = tokio::spawn(async move {
                run_ping_once(&executable, &target_owned, reply_timeout).await
            });
            let probe_result = tokio::select! {
                biased;
                _ = &mut cancelled => {
                    probe.abort();
                    let _ = probe.await;
                    record_rtts(&mut samples, &rtts);
                    record_loss(&mut samples, sent, lost);
                    let message = format!("Ping 被取消，已完成 {sent} 次探测");
                    events.push(event(
                        TimelineEventKind::Canceled,
                        &event_source,
                        &clock,
                        Some(message.clone()),
                        &policy.metric_ids,
                    ));
                    return cancelled_outcome(samples, &clock, events, message);
                }
                _ = &mut deadline_wait => {
                    probe.abort();
                    let _ = probe.await;
                    if sample_budget.is_some() {
                        record_rtts(&mut samples, &rtts);
                        record_loss(&mut samples, sent, lost);
                        let message = format!("Ping 在完成采样预算前达到时间上限，已完成 {sent} 次");
                        events.push(event(
                            TimelineEventKind::CollectTimeout,
                            &event_source,
                            &clock,
                            Some(message.clone()),
                            &policy.metric_ids,
                        ));
                        return timed_out_outcome(samples, &clock, events, message);
                    }
                    break;
                }
                result = &mut probe => result,
            };

            let probe_outcome = match probe_result {
                Ok(outcome) => outcome,
                Err(join_error) => {
                    record_rtts(&mut samples, &rtts);
                    let message = format!("Ping 子进程任务异常: {join_error}");
                    samples.fill_pending(
                        SampleStatus::CollectionFailed,
                        ReasonCode::ProcessExit,
                        Some(message.clone()),
                    );
                    return outcome(
                        samples,
                        &clock,
                        events,
                        Some(error("process_exit", message)),
                    );
                }
            };

            match probe_outcome {
                ProbeOutcome::Reply(rtt) => {
                    rtts.push(rtt);
                    sent += 1;
                }
                ProbeOutcome::Loss => {
                    sent += 1;
                    lost += 1;
                }
                ProbeOutcome::PermissionDenied(message) => {
                    record_rtts(&mut samples, &rtts);
                    samples.unavailable(
                        "ping.packet_loss_ratio",
                        SampleStatus::Blocked,
                        ReasonCode::PermissionDenied,
                        Some(message.clone()),
                    );
                    samples.fill_pending(
                        SampleStatus::Blocked,
                        ReasonCode::PermissionDenied,
                        Some(message.clone()),
                    );
                    events.push(event(
                        TimelineEventKind::AccessBlock,
                        &event_source,
                        &clock,
                        Some(message.clone()),
                        &policy.metric_ids,
                    ));
                    return outcome(samples, &clock, events, Some(error("unknown", message)));
                }
                ProbeOutcome::EngineMissing(message) => {
                    samples.fill_pending(
                        SampleStatus::CollectionFailed,
                        ReasonCode::EngineNotAvailable,
                        Some(message.clone()),
                    );
                    return outcome(
                        samples,
                        &clock,
                        events,
                        Some(error("engine_not_available", message)),
                    );
                }
                ProbeOutcome::SendFailure(message) => {
                    record_rtts(&mut samples, &rtts);
                    samples.unavailable(
                        "ping.packet_loss_ratio",
                        SampleStatus::CollectionFailed,
                        ReasonCode::NetworkFailure,
                        Some(message.clone()),
                    );
                    samples.fill_pending(
                        SampleStatus::CollectionFailed,
                        ReasonCode::NetworkFailure,
                        Some(message.clone()),
                    );
                    return outcome(samples, &clock, events, Some(error("unknown", message)));
                }
                ProbeOutcome::TimedOut(message) => {
                    record_rtts(&mut samples, &rtts);
                    record_loss(&mut samples, sent, lost);
                    events.push(event(
                        TimelineEventKind::CollectTimeout,
                        &event_source,
                        &clock,
                        Some(message.clone()),
                        &policy.metric_ids,
                    ));
                    return timed_out_outcome(samples, &clock, events, message);
                }
                ProbeOutcome::ProcessExit(message) => {
                    record_rtts(&mut samples, &rtts);
                    samples.unavailable(
                        "ping.packet_loss_ratio",
                        SampleStatus::CollectionFailed,
                        ReasonCode::ProcessExit,
                        Some(message.clone()),
                    );
                    samples.fill_pending(
                        SampleStatus::CollectionFailed,
                        ReasonCode::ProcessExit,
                        Some(message.clone()),
                    );
                    return outcome(
                        samples,
                        &clock,
                        events,
                        Some(error("process_exit", message)),
                    );
                }
                ProbeOutcome::Protocol(message) => {
                    record_rtts(&mut samples, &rtts);
                    samples.unavailable(
                        "ping.packet_loss_ratio",
                        SampleStatus::CollectionFailed,
                        ReasonCode::ProtocolError,
                        Some(message.clone()),
                    );
                    samples.fill_pending(
                        SampleStatus::CollectionFailed,
                        ReasonCode::ProtocolError,
                        Some(message.clone()),
                    );
                    return outcome(
                        samples,
                        &clock,
                        events,
                        Some(error("protocol_error", message)),
                    );
                }
            }

            if sample_budget.is_some_and(|limit| sent >= u64::from(limit)) {
                break;
            }
            if !self.probe_interval.is_zero() {
                let interval = tokio::time::sleep(self.probe_interval);
                tokio::pin!(interval);
                tokio::select! {
                    biased;
                    _ = &mut cancelled => {
                        record_rtts(&mut samples, &rtts);
                        record_loss(&mut samples, sent, lost);
                        let message = format!("Ping 被取消，已完成 {sent} 次探测");
                        events.push(event(
                            TimelineEventKind::Canceled,
                            &event_source,
                            &clock,
                            Some(message.clone()),
                            &policy.metric_ids,
                        ));
                        return cancelled_outcome(samples, &clock, events, message);
                    }
                    _ = &mut deadline_wait => {
                        if sample_budget.is_some() {
                            record_rtts(&mut samples, &rtts);
                            record_loss(&mut samples, sent, lost);
                            let message = format!("Ping 在完成采样预算前达到时间上限，已完成 {sent} 次");
                            events.push(event(
                                TimelineEventKind::CollectTimeout,
                                &event_source,
                                &clock,
                                Some(message.clone()),
                                &policy.metric_ids,
                            ));
                            return timed_out_outcome(samples, &clock, events, message);
                        }
                        break;
                    }
                    _ = &mut interval => {}
                }
            }
        }

        record_rtts(&mut samples, &rtts);
        if sent == 0 {
            let message = "时间上限内未完成任何探测".to_string();
            events.push(event(TimelineEventKind::CollectTimeout, &event_source, &clock,
                Some(message.clone()), &policy.metric_ids));
            return timed_out_outcome(samples, &clock, events, message);
        }
        record_loss(&mut samples, sent, lost);
        outcome(samples, &clock, events, None)
    }
}

enum ProbeOutcome {
    Reply(f64),
    Loss,
    PermissionDenied(String),
    SendFailure(String),
    EngineMissing(String),
    TimedOut(String),
    ProcessExit(String),
    Protocol(String),
}

async fn run_ping_once(
    executable: &std::path::Path,
    target: &str,
    reply_timeout: Duration,
) -> ProbeOutcome {
    let mut command = Command::new(executable);
    command.kill_on_drop(true);

    #[cfg(target_os = "linux")]
    {
        let wait_seconds = reply_timeout.as_secs_f64().max(0.001);
        command
            .arg("-n")
            .arg("-c")
            .arg("1")
            .arg("-W")
            .arg(format!("{wait_seconds:.3}"))
            .arg(target);
    }
    #[cfg(target_os = "windows")]
    {
        let wait_millis = reply_timeout.as_millis().max(1);
        command
            .arg("-n")
            .arg("1")
            .arg("-w")
            .arg(wait_millis.to_string())
            .arg(target);
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        return ProbeOutcome::EngineMissing(
            "当前平台未实现精确的 ping 命令参数适配".into(),
        );
    }

    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = match command.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return ProbeOutcome::EngineMissing(format!("找不到 ping 可执行文件: {error}"));
        }
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            return ProbeOutcome::PermissionDenied(format!("无法执行 ping: {error}"));
        }
        Err(error) => return ProbeOutcome::EngineMissing(format!("无法启动 ping: {error}")),
    };
    let wait = child.wait_with_output();
    tokio::pin!(wait);
    let outer_timeout = reply_timeout + Duration::from_millis(500);
    let output = match tokio::time::timeout(outer_timeout, &mut wait).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            return ProbeOutcome::ProcessExit(format!("等待 ping 子进程失败: {error}"));
        }
        Err(_) => {
            return ProbeOutcome::TimedOut(format!(
                "ping 子进程未在 {:.3} 秒内结束",
                outer_timeout.as_secs_f64()
            ));
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    classify_output(&stdout, &stderr, output.status.success(), output.status.code())
}

fn classify_output(stdout: &str, stderr: &str, success: bool, code: Option<i32>) -> ProbeOutcome {
    let combined = format!("{stdout}\n{stderr}");
    let lower = combined.to_ascii_lowercase();
    let permission_markers = [
        "operation not permitted",
        "permission denied",
        "must be root",
        "are you root",
        "cap_net_raw",
    ];
    if permission_markers
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return ProbeOutcome::PermissionDenied(trim_output(&combined));
    }

    let send_failure_markers = [
        "network is unreachable",
        "no route to host",
        "name or service not known",
        "temporary failure in name resolution",
        "cannot resolve",
        "unknown host",
        "bad address",
        "sendmsg",
        "sendto",
        "message too long",
        "destination host unreachable",
        "address family not supported",
        "no such device",
        "cannot assign requested address",
        "socket type not supported",
        "protocol not supported",
    ];
    if send_failure_markers
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return ProbeOutcome::SendFailure(trim_output(&combined));
    }

    if let Some(rtt) = parse_exact_rtt(stdout) {
        return ProbeOutcome::Reply(rtt);
    }
    if success {
        return ProbeOutcome::Protocol(
            "ping 返回成功但未提供精确的毫秒 RTT，可能是仅上界输出或格式无法识别".into(),
        );
    }
    if parse_transmitted(stdout) == Some(0) {
        return ProbeOutcome::SendFailure("ping 未发送任何数据包".into());
    }
    if code == Some(1) {
        return ProbeOutcome::Loss;
    }
    ProbeOutcome::ProcessExit(format!(
        "ping 异常退出，退出码 {code:?}: {}",
        trim_output(&combined)
    ))
}

fn parse_exact_rtt(stdout: &str) -> Option<f64> {
    for line in stdout.lines() {
        if line.contains("time<") {
            continue;
        }
        let Some(after) = line.split("time=").nth(1) else {
            continue;
        };
        let token = after.split_whitespace().next()?;
        let token = token.strip_suffix("ms").unwrap_or(token);
        let Ok(value) = token.parse::<f64>() else {
            continue;
        };
        if value.is_finite() && value >= 0.0 {
            return Some(value);
        }
    }
    None
}

fn parse_transmitted(stdout: &str) -> Option<u64> {
    for line in stdout.lines() {
        if !line.contains("packets transmitted") {
            continue;
        }
        return line
            .split_whitespace()
            .next()
            .and_then(|value| value.parse::<u64>().ok());
    }
    None
}

fn trim_output(output: &str) -> String {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        "ping 未提供错误详情".into()
    } else {
        trimmed.chars().take(512).collect()
    }
}

fn valid_target(target: &str) -> bool {
    !target.is_empty()
        && target.len() <= 255
        && !target.starts_with('-')
        && !target
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
}

fn source(kind: SourceKind) -> Source {
    Source {
        kind,
        name: SOURCE_NAME.to_string(),
        version: Some(VERSION.to_string()),
    }
}

fn record_rtts(samples: &mut SampleSet, rtts: &[f64]) {
    if rtts.is_empty() {
        for metric_id in [
            "ping.rtt_mean_ms",
            "ping.rtt_min_ms",
            "ping.rtt_max_ms",
            "ping.rtt_jitter_ms",
        ] {
            samples.unavailable(
                metric_id,
                SampleStatus::NotCollected,
                ReasonCode::NotReached,
                Some("没有收到可用于计算的 ICMP 回复".into()),
            );
        }
        return;
    }
    let mean = rtts.iter().sum::<f64>() / rtts.len() as f64;
    let min = rtts.iter().copied().fold(f64::INFINITY, f64::min);
    let max = rtts.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    samples.observe("ping.rtt_mean_ms", mean);
    samples.observe("ping.rtt_min_ms", min);
    samples.observe("ping.rtt_max_ms", max);
    if rtts.len() >= 2 {
        let jitter = rtts
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .sum::<f64>()
            / (rtts.len() - 1) as f64;
        samples.observe("ping.rtt_jitter_ms", jitter);
    } else {
        samples.unavailable(
            "ping.rtt_jitter_ms",
            SampleStatus::NotCollected,
            ReasonCode::NotReached,
            Some("只有一个有效回复，无法计算相邻回复抖动".into()),
        );
    }
}

fn record_loss(samples: &mut SampleSet, sent: u64, lost: u64) {
    if sent == 0 {
        return;
    }
    samples.observe(
        "ping.packet_loss_ratio",
        lost as f64 / sent as f64,
    );
}

fn blocked_outcome(
    mut samples: SampleSet,
    clock: &CaptureClock,
    mut events: Vec<TimelineEvent>,
    source: Source,
    metric_ids: &[String],
    message: String,
) -> CaptureOutcome {
    samples.fill_pending(
        SampleStatus::Blocked,
        ReasonCode::PolicyBlocked,
        Some(message.clone()),
    );
    events.push(event(
        TimelineEventKind::AccessBlock,
        &source,
        clock,
        Some(message.clone()),
        metric_ids,
    ));
    outcome(samples, clock, events, Some(error("unknown", message)))
}

fn cancelled_outcome(
    mut samples: SampleSet,
    clock: &CaptureClock,
    events: Vec<TimelineEvent>,
    message: String,
) -> CaptureOutcome {
    samples.fill_pending(
        SampleStatus::NotCollected,
        ReasonCode::CanceledPartial,
        Some(message.clone()),
    );
    let mut result = CaptureOutcome::invalid(InvalidReason::CanceledPartial);
    result.samples = samples.into_samples(clock.window());
    result.events = events;
    result.error = Some(error("canceled_by_user", message));
    result
}

fn timed_out_outcome(
    mut samples: SampleSet,
    clock: &CaptureClock,
    events: Vec<TimelineEvent>,
    message: String,
) -> CaptureOutcome {
    samples.fill_pending(
        SampleStatus::CollectionFailed,
        ReasonCode::Timeout,
        Some(message.clone()),
    );
    outcome(samples, clock, events, Some(error("timeout", message)))
}

async fn wait_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending::<()>().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::light::support::validate_outcome;
    use crate::measurement::catalog::mode_policy;
    use crate::measurement::model::{Mode, Sample, TaskType, Validity};

    fn policy(max_samples: Option<u32>, max_wall_ms: Option<u64>) -> ModePolicy {
        let mut policy = mode_policy(TaskType::Ping, Mode::Quick).clone();
        policy.window.max_samples = max_samples;
        policy.window.max_wall_ms = max_wall_ms;
        policy
    }

    fn capture(interval_ms: u64, reply_timeout_ms: u64) -> PingCapture {
        PingCapture::new(
            "ping",
            Duration::from_millis(interval_ms),
            Duration::from_millis(reply_timeout_ms),
        )
        .unwrap()
    }

    fn sample<'a>(outcome: &'a CaptureOutcome, metric_id: &str) -> &'a Sample {
        outcome
            .samples
            .iter()
            .find(|sample| sample.metric_id == metric_id)
            .unwrap_or_else(|| panic!("missing sample {metric_id}"))
    }

    fn assert_observed(outcome: &CaptureOutcome, metric_id: &str) -> f64 {
        let sample = sample(outcome, metric_id);
        assert_eq!(sample.status, SampleStatus::Observed, "{metric_id}");
        sample.value.unwrap_or_else(|| panic!("missing value {metric_id}"))
    }

    fn assert_unavailable(
        outcome: &CaptureOutcome,
        metric_id: &str,
        status: SampleStatus,
        code: ReasonCode,
    ) {
        let sample = sample(outcome, metric_id);
        assert_eq!(sample.status, status, "{metric_id}");
        assert_eq!(sample.value, None, "{metric_id}");
        assert_eq!(
            sample.reason.as_ref().map(|reason| reason.code),
            Some(code),
            "{metric_id}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn real_loopback_ping_observes_rtt_loss_and_jitter() {
        let outcome = capture(10, 500)
            .capture(
                "127.0.0.1",
                &policy(Some(2), Some(5000)),
                CancellationToken::new(),
            )
            .await;

        assert_eq!(outcome.validity, Validity::Valid);
        assert!(outcome.error.is_none());
        assert!(outcome.playback.is_none());
        assert_eq!(assert_observed(&outcome, "ping.packet_loss_ratio"), 0.0);
        assert!(assert_observed(&outcome, "ping.rtt_mean_ms") >= 0.0);
        assert!(assert_observed(&outcome, "ping.rtt_min_ms") >= 0.0);
        assert!(assert_observed(&outcome, "ping.rtt_max_ms") >= 0.0);
        assert!(assert_observed(&outcome, "ping.rtt_jitter_ms") >= 0.0);
        assert_eq!(outcome.events.len(), 1);
        assert_eq!(outcome.events[0].kind, TimelineEventKind::PingStart);
        validate_outcome(
            &outcome,
            &policy(Some(2), Some(5000)),
            TaskType::Ping,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn single_reply_marks_jitter_not_collected() {
        let outcome = capture(10, 500)
            .capture(
                "127.0.0.1",
                &policy(Some(1), Some(2000)),
                CancellationToken::new(),
            )
            .await;

        assert_eq!(outcome.validity, Validity::Valid);
        assert!(outcome.error.is_none());
        assert_eq!(assert_observed(&outcome, "ping.packet_loss_ratio"), 0.0);
        assert_observed(&outcome, "ping.rtt_mean_ms");
        assert_unavailable(
            &outcome,
            "ping.rtt_jitter_ms",
            SampleStatus::NotCollected,
            ReasonCode::NotReached,
        );
        validate_outcome(
            &outcome,
            &policy(Some(1), Some(2000)),
            TaskType::Ping,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancellation_retains_completed_probe_metrics() {
        let token = CancellationToken::new();
        let capture_token = token.clone();
        let task = tokio::spawn(async move {
            capture(200, 500)
                .capture(
                    "127.0.0.1",
                    &policy(Some(100), Some(5000)),
                    capture_token,
                )
                .await
        });
        tokio::time::sleep(Duration::from_millis(350)).await;
        token.cancel();
        let outcome = task.await.unwrap();

        assert_eq!(outcome.validity, Validity::Invalid);
        assert_eq!(outcome.invalid_reasons, vec![InvalidReason::CanceledPartial]);
        assert_eq!(
            outcome.error.as_ref().map(|error| error.code.as_str()),
            Some("canceled_by_user")
        );
        assert_eq!(assert_observed(&outcome, "ping.packet_loss_ratio"), 0.0);
        assert_observed(&outcome, "ping.rtt_mean_ms");
        assert!(outcome
            .events
            .iter()
            .any(|event| event.kind == TimelineEventKind::Canceled));
        validate_outcome(
            &outcome,
            &policy(Some(100), Some(5000)),
            TaskType::Ping,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn wall_budget_expiry_is_timeout_not_fabricated_loss() {
        let outcome = capture(1, 100)
            .capture(
                "127.0.0.1",
                &policy(Some(100), Some(1)),
                CancellationToken::new(),
            )
            .await;

        assert_eq!(outcome.validity, Validity::Valid);
        assert_eq!(
            outcome.error.as_ref().map(|error| error.code.as_str()),
            Some("timeout")
        );
        let loss = sample(&outcome, "ping.packet_loss_ratio");
        match loss.status {
            SampleStatus::Observed => {
                assert_eq!(loss.value, Some(0.0));
            }
            SampleStatus::CollectionFailed => {
                assert_eq!(loss.value, None);
                assert_eq!(
                    loss.reason.as_ref().map(|reason| reason.code),
                    Some(ReasonCode::Timeout)
                );
            }
            other => panic!("unexpected loss status after timeout: {other:?}"),
        }
        assert!(outcome
            .events
            .iter()
            .any(|event| event.kind == TimelineEventKind::CollectTimeout));
        validate_outcome(
            &outcome,
            &policy(Some(100), Some(1)),
            TaskType::Ping,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn resolution_failure_is_not_reported_as_packet_loss() {
        let outcome = capture(10, 1000)
            .capture(
                "invalid..name",
                &policy(Some(1), Some(5000)),
                CancellationToken::new(),
            )
            .await;

        assert_eq!(outcome.validity, Validity::Valid);
        assert_eq!(
            outcome.error.as_ref().map(|error| error.code.as_str()),
            Some("unknown")
        );
        assert_unavailable(
            &outcome,
            "ping.packet_loss_ratio",
            SampleStatus::CollectionFailed,
            ReasonCode::NetworkFailure,
        );
        assert_unavailable(
            &outcome,
            "ping.rtt_mean_ms",
            SampleStatus::NotCollected,
            ReasonCode::NotReached,
        );
        validate_outcome(
            &outcome,
            &policy(Some(1), Some(5000)),
            TaskType::Ping,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn non_routable_target_is_either_real_loss_or_send_failure() {
        let outcome = capture(10, 100)
            .capture(
                "192.0.2.1",
                &policy(Some(1), Some(3000)),
                CancellationToken::new(),
            )
            .await;

        if outcome.error.is_none() {
            assert_eq!(assert_observed(&outcome, "ping.packet_loss_ratio"), 1.0);
            assert_unavailable(
                &outcome,
                "ping.rtt_mean_ms",
                SampleStatus::NotCollected,
                ReasonCode::NotReached,
            );
        } else {
            assert_unavailable(
                &outcome,
                "ping.packet_loss_ratio",
                SampleStatus::CollectionFailed,
                ReasonCode::NetworkFailure,
            );
        }
        validate_outcome(
            &outcome,
            &policy(Some(1), Some(3000)),
            TaskType::Ping,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn missing_executable_is_collection_failure_not_loss() {
        let capture = PingCapture::new(
            "/definitely/missing/netpulse-ping",
            Duration::from_millis(10),
            Duration::from_millis(100),
        )
        .unwrap();
        let outcome = capture
            .capture(
                "127.0.0.1",
                &policy(Some(1), Some(1000)),
                CancellationToken::new(),
            )
            .await;

        assert_eq!(
            outcome.error.as_ref().map(|error| error.code.as_str()),
            Some("engine_not_available")
        );
        assert_unavailable(
            &outcome,
            "ping.packet_loss_ratio",
            SampleStatus::CollectionFailed,
            ReasonCode::EngineNotAvailable,
        );
        validate_outcome(
            &outcome,
            &policy(Some(1), Some(1000)),
            TaskType::Ping,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn zero_budget_and_missing_budget_preserve_policy_status() {
        let capture = capture(10, 100);
        let zero = capture
            .capture(
                "127.0.0.1",
                &policy(Some(0), Some(1000)),
                CancellationToken::new(),
            )
            .await;
        assert!(zero.error.is_none());
        assert!(zero.events.is_empty());
        for sample in &zero.samples {
            assert_eq!(sample.status, SampleStatus::NotCollected);
            assert_eq!(
                sample.reason.as_ref().map(|reason| reason.code),
                Some(ReasonCode::WindowClosed)
            );
        }

        let missing = capture
            .capture("127.0.0.1", &policy(None, None), CancellationToken::new())
            .await;
        assert_eq!(
            missing.error.as_ref().map(|error| error.code.as_str()),
            Some("unknown")
        );
        for sample in &missing.samples {
            assert_eq!(sample.status, SampleStatus::Blocked);
            assert_eq!(
                sample.reason.as_ref().map(|reason| reason.code),
                Some(ReasonCode::PolicyBlocked)
            );
        }
        assert!(missing
            .events
            .iter()
            .any(|event| event.kind == TimelineEventKind::AccessBlock));
        validate_outcome(
            &zero,
            &policy(Some(0), Some(1000)),
            TaskType::Ping,
            Mode::Quick,
        );
        validate_outcome(
            &missing,
            &policy(None, None),
            TaskType::Ping,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn invalid_target_is_blocked_before_command() {
        let outcome = capture(10, 100)
            .capture(
                "-c",
                &policy(Some(1), Some(1000)),
                CancellationToken::new(),
            )
            .await;
        assert_eq!(
            outcome.error.as_ref().map(|error| error.code.as_str()),
            Some("unknown")
        );
        for sample in &outcome.samples {
            assert_eq!(sample.status, SampleStatus::Blocked);
            assert_eq!(
                sample.reason.as_ref().map(|reason| reason.code),
                Some(ReasonCode::PolicyBlocked)
            );
        }
        validate_outcome(
            &outcome,
            &policy(Some(1), Some(1000)),
            TaskType::Ping,
            Mode::Quick,
        );
    }
}
