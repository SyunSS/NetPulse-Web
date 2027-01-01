use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use tracing::warn;

use crate::capture::browser::{BrowserError, BrowserHost};
use crate::capture::light::download::{probe_target_transport, TARGET_PROBE_SOURCE_NAME};
use crate::capture::light::{DownloadCapture, PingCapture};
use crate::capture::outcome::CaptureOutcome;
use crate::capture::video::{VideoCapture, VideoCaptureHints};
use crate::capture::web::WebCapture;
use crate::measurement::catalog::{definition, mode_policy};
use crate::measurement::ids;
use crate::measurement::model::{ModePolicy, Sample, SampleStatus, Source, TaskType, Window};
use crate::platforms::PlatformRegistry;
use crate::v2::executor::ExecutorError;

use super::attempt::{engine_unavailable_outcome, now_or_after};
use super::config::{BrowserLaunchSpec, ExecutorConfig, VideoPoolSpec};
use super::store::TaskRecord;

pub struct CaptureDispatcher {
    website: WebsiteHostPool,
    video: VideoHostPool,
    download: DownloadCapture,
    ping: PingCapture,
    platforms: PlatformRegistry,
    probe_timeout: Duration,
}

impl CaptureDispatcher {
    pub fn new(config: &ExecutorConfig) -> Result<Self, ExecutorError> {
        let client = reqwest::Client::builder()
            .connect_timeout(config.http_connect_timeout)
            .build()
            .map_err(|error| ExecutorError::new(format!("build download http client: {error}")))?;
        let ping = PingCapture::new(
            config.ping.executable.clone(),
            config.ping.probe_interval,
            config.ping.reply_timeout,
        )
        .map_err(|error| ExecutorError::new(format!("configure ping capture: {error}")))?;
        Ok(Self {
            website: WebsiteHostPool::new(config.website.hosts, config.website.launch.clone()),
            video: VideoHostPool::new(&config.video),
            download: DownloadCapture::new(client),
            ping,
            platforms: PlatformRegistry::from_platforms(&config.video_platforms),
            probe_timeout: config.http_connect_timeout,
        })
    }

    pub fn video_platform(&self, target: &str) -> (String, bool) {
        let hints = self.platforms.hints_for(target);
        (hints.platform_key, hints.detect_only)
    }

    pub async fn capture(
        &self,
        task: &TaskRecord,
        target: &str,
        started_at: &str,
        cancel: CancellationToken,
    ) -> CaptureOutcome {
        let policy = mode_policy(task.task_type, task.mode);
        let probe_cancel = cancel.clone();
        let mut outcome = match task.task_type {
            TaskType::Website => {
                self.capture_website(task, target, policy, started_at, cancel)
                    .await
            }
            TaskType::Video => {
                self.capture_video(task, target, policy, started_at, cancel)
                    .await
            }
            TaskType::Download => self.download.capture(target, policy, cancel).await,
            TaskType::Ping => self.ping.capture(target, policy, cancel).await,
        };
        if matches!(task.task_type, TaskType::Website | TaskType::Video) {
            fill_missing_transport(
                &mut outcome,
                task.task_type,
                policy,
                target,
                self.probe_timeout,
                probe_cancel,
            )
            .await;
        }
        outcome
    }

    async fn capture_website(
        &self,
        task: &TaskRecord,
        target: &str,
        policy: &ModePolicy,
        started_at: &str,
        cancel: CancellationToken,
    ) -> CaptureOutcome {
        let host = match self.website.host().await {
            Ok(host) => host,
            Err(error) => {
                let finished = now_or_after(started_at);
                return engine_unavailable_outcome(
                    task,
                    started_at,
                    &finished,
                    &format!("Chrome 启动失败: {error}"),
                );
            }
        };
        self.website.capture(&host, target, policy, cancel).await
    }

    async fn capture_video(
        &self,
        task: &TaskRecord,
        target: &str,
        policy: &ModePolicy,
        started_at: &str,
        cancel: CancellationToken,
    ) -> CaptureOutcome {
        let hints = self.platforms.hints_for(target);
        match self
            .video
            .capture(target, policy, &hints, &task.user_id, cancel)
            .await
        {
            Ok(outcome) => outcome,
            Err(error) => {
                let finished = now_or_after(started_at);
                engine_unavailable_outcome(
                    task,
                    started_at,
                    &finished,
                    &format!("视频浏览器启动失败: {error}"),
                )
            }
        }
    }

    pub async fn shutdown(&self) {
        self.website.shutdown().await;
        self.video.shutdown().await;
    }
}

async fn fill_missing_transport(
    outcome: &mut CaptureOutcome,
    task_type: TaskType,
    policy: &ModePolicy,
    target: &str,
    timeout: Duration,
    cancel: CancellationToken,
) {
    if cancel.is_cancelled() {
        return;
    }
    let (dns_metric, tcp_metric) = match task_type {
        TaskType::Website => ("website.dns_ms", "website.tcp_ms"),
        TaskType::Video => ("video.dns_ms", "video.tcp_ms"),
        _ => return,
    };
    let requested = |metric_id: &str| policy.metric_ids.iter().any(|id| id == metric_id);
    let observed = |metric_id: &str| {
        outcome
            .samples
            .iter()
            .any(|sample| sample.metric_id == metric_id && sample.status == SampleStatus::Observed)
    };
    let missing_dns = requested(dns_metric) && !observed(dns_metric);
    let missing_tcp = requested(tcp_metric) && !observed(tcp_metric);
    if !missing_dns && !missing_tcp {
        return;
    }
    let started_at = crate::executor::attempt::now_utc();
    let timing = probe_target_transport(target, timeout, &cancel).await;
    let ended_at = crate::executor::attempt::now_utc();
    for (metric_id, value, needed) in [
        (dns_metric, timing.dns_ms, missing_dns),
        (tcp_metric, timing.tcp_ms, missing_tcp),
    ] {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            continue;
        };
        if !needed {
            continue;
        }
        let metric = definition(metric_id)
            .unwrap_or_else(|| panic!("capture metric is absent from catalog: {metric_id}"));
        let factor = 10f64.powi(i32::from(metric.precision_digits));
        let sample = Sample {
            sample_id: ids::sample_id(),
            metric_id: metric.metric_id.clone(),
            definition_version: metric.version.clone(),
            status: SampleStatus::Observed,
            value: Some((value * factor).round() / factor),
            unit: metric.unit,
            source: Source {
                kind: metric.source_kind,
                name: TARGET_PROBE_SOURCE_NAME.to_string(),
                version: Some(env!("CARGO_PKG_VERSION").to_string()),
            },
            precision_digits: metric.precision_digits,
            observed_window: Window {
                started_at: started_at.clone(),
                ended_at: ended_at.clone(),
            },
            reason: None,
        };
        if let Some(existing) = outcome
            .samples
            .iter_mut()
            .find(|existing| existing.metric_id == metric_id)
        {
            *existing = sample;
        } else {
            outcome.samples.push(sample);
        }
    }
}

struct WebsiteHostPool {
    pool_size: usize,
    launch: BrowserLaunchSpec,
    capture: WebCapture,
    hosts: Mutex<Vec<Option<BrowserHost>>>,
    cursor: AtomicUsize,
}

impl WebsiteHostPool {
    fn new(pool_size: usize, launch: BrowserLaunchSpec) -> Self {
        let mut capture = WebCapture::new(launch.executable.clone())
            .with_headless(launch.headless)
            .with_launch_timeout(launch.launch_timeout)
            .with_shutdown_timeout(launch.shutdown_timeout);
        for argument in &launch.extra_args {
            capture = capture.with_extra_arg(argument.clone());
        }
        Self {
            pool_size: pool_size.max(1),
            launch,
            capture,
            hosts: Mutex::new(Vec::new()),
            cursor: AtomicUsize::new(0),
        }
    }

    async fn host(&self) -> Result<BrowserHost, BrowserError> {
        let index = self.cursor.fetch_add(1, Ordering::Relaxed) % self.pool_size;
        let mut hosts = self.hosts.lock().await;
        if hosts.len() <= index {
            hosts.resize_with(index + 1, || None);
        }
        if let Some(host) = hosts[index].as_ref() {
            if !host.is_closed() {
                return Ok(host.clone());
            }
        }
        let host = BrowserHost::launch(self.launch.options()).await?;
        hosts[index] = Some(host.clone());
        Ok(host)
    }

    async fn capture(
        &self,
        host: &BrowserHost,
        target: &str,
        policy: &ModePolicy,
        cancel: CancellationToken,
    ) -> CaptureOutcome {
        self.capture
            .capture_in_host(host, target, policy, cancel)
            .await
    }

    async fn shutdown(&self) {
        let hosts = {
            let mut guard = self.hosts.lock().await;
            std::mem::take(&mut *guard)
        };
        for host in hosts.into_iter().flatten() {
            let _ = host.shutdown().await;
        }
    }
}

struct VideoHostPool {
    spec: VideoPoolSpec,
    captures: Mutex<Vec<Option<Arc<VideoCapture>>>>,
    cursor: AtomicUsize,
}

enum ProfilePlan {
    Anonymous,
    Persistent(PathBuf),
}

impl VideoHostPool {
    fn new(spec: &VideoPoolSpec) -> Self {
        Self {
            spec: spec.clone(),
            captures: Mutex::new(Vec::new()),
            cursor: AtomicUsize::new(0),
        }
    }

    async fn capture(
        &self,
        target: &str,
        policy: &ModePolicy,
        hints: &VideoCaptureHints,
        user_id: &str,
        cancel: CancellationToken,
    ) -> Result<CaptureOutcome, BrowserError> {
        match self.profile_plan(user_id, &hints.platform_key) {
            ProfilePlan::Anonymous => {
                let capture = self.capture_slot().await?;
                Ok(capture
                    .capture_with_hints(target, policy, hints, cancel)
                    .await)
            }
            ProfilePlan::Persistent(dir) => match self.launch_persistent(&dir).await {
                Ok(capture) => {
                    let outcome = capture
                        .capture_with_hints_in_profile(target, policy, hints, cancel)
                        .await;
                    let _ = capture.host().shutdown().await;
                    Ok(outcome)
                }
                Err(BrowserError::ProfileInUse(_)) => {
                    warn!("登录资料正被其他会话或任务占用，视频采集改用匿名隔离上下文");
                    let capture = self.capture_slot().await?;
                    Ok(capture
                        .capture_with_hints(target, policy, hints, cancel)
                        .await)
                }
                Err(error) => Err(error),
            },
        }
    }

    fn profile_plan(&self, user_id: &str, platform_key: &str) -> ProfilePlan {
        if let Some(directory) = &self.spec.user_data_dir {
            return ProfilePlan::Persistent(directory.clone());
        }
        if let Some(root) = &self.spec.login_profile_root {
            let directory = crate::login_browser::profile::profile_dir(root, user_id, platform_key);
            if directory.is_dir() {
                return ProfilePlan::Persistent(directory);
            }
        }
        ProfilePlan::Anonymous
    }

    async fn launch_persistent(&self, directory: &Path) -> Result<Arc<VideoCapture>, BrowserError> {
        let options = self
            .spec
            .launch
            .options()
            .with_user_data_dir(directory.to_path_buf());
        let capture = VideoCapture::launch(options, self.spec.capture.clone()).await?;
        Ok(Arc::new(capture))
    }

    async fn capture_slot(&self) -> Result<Arc<VideoCapture>, BrowserError> {
        let index = self.cursor.fetch_add(1, Ordering::Relaxed) % self.spec.hosts.max(1);
        let mut captures = self.captures.lock().await;
        if captures.len() <= index {
            captures.resize_with(index + 1, || None);
        }
        if let Some(capture) = captures[index].as_ref() {
            if !capture.host().is_closed() {
                return Ok(capture.clone());
            }
        }
        let mut options = self.spec.launch.options();
        if let Some(directory) = &self.spec.user_data_dir {
            options = options.with_user_data_dir(directory.clone());
        }
        let capture = Arc::new(VideoCapture::launch(options, self.spec.capture.clone()).await?);
        captures[index] = Some(capture.clone());
        Ok(capture)
    }

    async fn shutdown(&self) {
        let captures = {
            let mut guard = self.captures.lock().await;
            std::mem::take(&mut *guard)
        };
        for capture in captures.into_iter().flatten() {
            let _ = capture.host().shutdown().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;
    use crate::measurement::model::Mode;

    #[tokio::test]
    async fn probe_fills_only_missing_transport_metrics_for_web_and_video() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accept = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                drop(stream);
            }
        });
        let target = format!("http://localhost:{port}/watch");

        let website_policy = mode_policy(TaskType::Website, Mode::Quick);
        let mut website = CaptureOutcome::valid();
        let dns_metric = definition("website.dns_ms").unwrap();
        website.samples.push(Sample {
            sample_id: ids::sample_id(),
            metric_id: dns_metric.metric_id.clone(),
            definition_version: dns_metric.version.clone(),
            status: SampleStatus::Observed,
            value: Some(123.4),
            unit: dns_metric.unit,
            source: Source {
                kind: dns_metric.source_kind,
                name: "browser".to_string(),
                version: None,
            },
            precision_digits: dns_metric.precision_digits,
            observed_window: Window {
                started_at: "2027-01-01T00:00:00.000Z".to_string(),
                ended_at: "2027-01-01T00:00:01.000Z".to_string(),
            },
            reason: None,
        });
        fill_missing_transport(
            &mut website,
            TaskType::Website,
            website_policy,
            &target,
            Duration::from_secs(3),
            CancellationToken::new(),
        )
        .await;
        let dns = website
            .samples
            .iter()
            .find(|sample| sample.metric_id == "website.dns_ms")
            .unwrap();
        assert_eq!(dns.value, Some(123.4));
        assert_eq!(dns.source.name, "browser");
        let tcp = website
            .samples
            .iter()
            .find(|sample| sample.metric_id == "website.tcp_ms")
            .unwrap();
        assert_eq!(tcp.status, SampleStatus::Observed);
        assert_eq!(tcp.source.name, TARGET_PROBE_SOURCE_NAME);
        assert!(tcp.value.is_some());

        let video_policy = mode_policy(TaskType::Video, Mode::Quick);
        let mut video = CaptureOutcome::valid();
        fill_missing_transport(
            &mut video,
            TaskType::Video,
            video_policy,
            &target,
            Duration::from_secs(3),
            CancellationToken::new(),
        )
        .await;
        for metric_id in ["video.dns_ms", "video.tcp_ms"] {
            let sample = video
                .samples
                .iter()
                .find(|sample| sample.metric_id == metric_id)
                .unwrap();
            assert_eq!(sample.status, SampleStatus::Observed);
            assert_eq!(sample.source.name, TARGET_PROBE_SOURCE_NAME);
            assert!(sample.value.is_some());
        }
        accept.abort();
    }
}
