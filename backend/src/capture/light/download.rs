use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hickory_resolver::TokioAsyncResolver;
use tokio::net::TcpStream;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;
use url::{Host, Url};

use super::support::{error, event, outcome as build_outcome, CaptureClock, SampleSet, VERSION};
use crate::capture::outcome::CaptureOutcome;
use crate::measurement::model::{
    InvalidReason, ModePolicy, ReasonCode, SampleStatus, Source, SourceKind, TimelineEvent,
    TimelineEventKind,
};

const SOURCE_NAME: &str = "netpulse-light-download";
const PHASE_SOURCE_NAME: &str = "netpulse-light-download.phase-probe";
pub(crate) const TARGET_PROBE_SOURCE_NAME: &str = "netpulse-network-probe";
const RATE_SAMPLE_WINDOW: Duration = Duration::from_millis(100);

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct TransportTiming {
    pub dns_ms: Option<f64>,
    pub tcp_ms: Option<f64>,
}

pub(crate) async fn probe_target_transport(
    target: &str,
    timeout: Duration,
    cancel: &CancellationToken,
) -> TransportTiming {
    let Ok(parsed) = Url::parse(target) else {
        return TransportTiming::default();
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return TransportTiming::default();
    }
    let Some(host) = parsed.host() else {
        return TransportTiming::default();
    };
    let port = parsed.port_or_known_default().unwrap_or(443);
    let deadline = Some(tokio::time::Instant::now() + timeout);
    let mut timing = TransportTiming::default();
    let addresses = match host {
        Host::Ipv4(address) => vec![IpAddr::V4(address)],
        Host::Ipv6(address) => vec![IpAddr::V6(address)],
        Host::Domain(domain) => {
            let Ok(resolver) = TokioAsyncResolver::tokio_from_system_conf() else {
                return timing;
            };
            let started = Instant::now();
            let Ok(Ok(lookup)) = controlled(resolver.lookup_ip(domain), deadline, cancel).await
            else {
                return timing;
            };
            let addresses: Vec<IpAddr> = lookup.iter().collect();
            if addresses.is_empty() {
                return timing;
            }
            timing.dns_ms = Some(started.elapsed().as_secs_f64() * 1000.0);
            addresses
        }
    };
    let started = Instant::now();
    for address in addresses {
        if matches!(
            controlled(
                TcpStream::connect(SocketAddr::new(address, port)),
                deadline,
                cancel,
            )
            .await,
            Ok(Ok(_))
        ) {
            timing.tcp_ms = Some(started.elapsed().as_secs_f64() * 1000.0);
            break;
        }
        if cancel.is_cancelled()
            || deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline)
        {
            break;
        }
    }
    timing
}

pub struct DownloadCapture {
    client: reqwest::Client,
    tls_roots: RootCertStore,
}

impl DownloadCapture {
    pub fn new(client: reqwest::Client) -> Self {
        Self::with_tls_roots(client, default_tls_roots())
    }

    pub fn with_tls_roots(client: reqwest::Client, tls_roots: RootCertStore) -> Self {
        Self { client, tls_roots }
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    fn tls_connector(&self) -> Result<TlsConnector, String> {
        let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|error| format!("TLS 客户端配置失败: {error}"))?
            .with_root_certificates(self.tls_roots.clone())
            .with_no_client_auth();
        Ok(TlsConnector::from(Arc::new(config)))
    }

    pub async fn capture(
        &self,
        target: &str,
        policy: &ModePolicy,
        cancel: CancellationToken,
    ) -> CaptureOutcome {
        let clock = CaptureClock::start();
        let mut samples = SampleSet::new(&policy.metric_ids, SOURCE_NAME);
        let event_source = source(SourceKind::Http);
        let mut events = Vec::new();

        if policy.window.max_wall_ms == Some(0) {
            samples.fill_pending(
                SampleStatus::NotCollected,
                ReasonCode::WindowClosed,
                Some("策略窗口为零，未发起下载".into()),
            );
            return outcome(samples, &clock, events, None);
        }

        let parsed = match Url::parse(target) {
            Ok(parsed)
                if matches!(parsed.scheme(), "http" | "https") && parsed.host().is_some() =>
            {
                parsed
            }
            Ok(_) => {
                return blocked_outcome(
                    samples,
                    &clock,
                    events,
                    event_source,
                    &policy.metric_ids,
                    "下载目标仅支持带主机名的 HTTP 或 HTTPS URL".into(),
                )
            }
            Err(error) => {
                return blocked_outcome(
                    samples,
                    &clock,
                    events,
                    event_source,
                    &policy.metric_ids,
                    format!("下载目标无法解析: {error}"),
                )
            }
        };

        mark_not_applicable_phases(&mut samples, &parsed);
        let deadline = policy
            .window
            .max_wall_ms
            .map(|millis| tokio::time::Instant::now() + Duration::from_millis(millis));
        let phase_error = match probe_phases(self, &parsed, deadline, &cancel, &mut samples).await {
            PhaseOutcome::Completed(error) => error,
            PhaseOutcome::Cancelled(message) => {
                events.push(event(
                    TimelineEventKind::Canceled,
                    &event_source,
                    &clock,
                    Some(message.clone()),
                    &policy.metric_ids,
                ));
                return cancelled_outcome(samples, &clock, events, message);
            }
            PhaseOutcome::TimedOut(message) => {
                events.push(event(
                    TimelineEventKind::CollectTimeout,
                    &event_source,
                    &clock,
                    Some(message.clone()),
                    &policy.metric_ids,
                ));
                return timed_out_outcome(samples, &clock, events, message);
            }
        };

        let request_started = Instant::now();
        let cancelled = cancel.cancelled();
        tokio::pin!(cancelled);
        let deadline_wait = wait_until(deadline);
        tokio::pin!(deadline_wait);

        let send = self.client.get(parsed).send();
        tokio::pin!(send);
        let response = tokio::select! {
            biased;
            _ = &mut cancelled => {
                let message = "下载请求收到取消".to_string();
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
                let message = "下载请求在收到响应头前超时".to_string();
                events.push(event(
                    TimelineEventKind::CollectTimeout,
                    &event_source,
                    &clock,
                    Some(message.clone()),
                    &policy.metric_ids,
                ));
                return timed_out_outcome(samples, &clock, events, message);
            }
            result = &mut send => match result {
                Ok(response) => response,
                Err(failure) => {
                    let message = failure.to_string();
                    let reason = if failure.is_redirect() {
                        ReasonCode::ProtocolError
                    } else if failure.is_timeout() {
                        ReasonCode::Timeout
                    } else {
                        ReasonCode::NetworkFailure
                    };
                    samples.fill_pending(SampleStatus::CollectionFailed, reason, Some(message.clone()));
                    let code = if failure.is_redirect() {
                        "protocol_error"
                    } else if failure.is_timeout() {
                        "timeout"
                    } else {
                        "unknown"
                    };
                    if failure.is_timeout() {
                        events.push(event(
                            TimelineEventKind::CollectTimeout,
                            &event_source,
                            &clock,
                            Some(message.clone()),
                            &policy.metric_ids,
                        ));
                    }
                    return outcome(samples, &clock, events, Some(error(code, message)));
                }
            }
        };

        let headers_at = Instant::now();
        let ttfb_ms = headers_at.duration_since(request_started).as_secs_f64() * 1000.0;
        let status = response.status().as_u16();
        events.push(event(
            TimelineEventKind::DownloadStart,
            &event_source,
            &clock,
            Some(format!("HTTP {status}")),
            &policy.metric_ids,
        ));
        samples.observe("download.ttfb_ms", ttfb_ms);
        samples.observe("download.response_status", f64::from(status));

        if !(200..=399).contains(&status) {
            let message = format!("下载响应状态码为 {status}");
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

        let transfer_started = headers_at;
        let mut response = response;
        let max_bytes = policy.window.max_bytes;
        let mut total_bytes = 0u64;
        let mut peak_rate = 0.0f64;
        let mut bucket_bytes = 0u64;
        let mut bucket_started = transfer_started;
        let mut first_byte_seen = false;
        let mut stop = if max_bytes == Some(0) {
            Stop::ByteBudget
        } else {
            Stop::Complete
        };

        if !matches!(stop, Stop::ByteBudget) {
            loop {
                let remaining = max_bytes.map(|limit| limit.saturating_sub(total_bytes));
                if remaining == Some(0) {
                    stop = Stop::ByteBudget;
                    break;
                }
                let chunk = tokio::select! {
                    biased;
                    _ = &mut cancelled => {
                        stop = Stop::Cancelled;
                        break;
                    }
                    _ = &mut deadline_wait => {
                        stop = Stop::TimedOut;
                        break;
                    }
                    result = response.chunk() => result,
                };
                match chunk {
                    Ok(None) => {
                        stop = Stop::Complete;
                        break;
                    }
                    Ok(Some(bytes)) => {
                        let accept = remaining
                            .map(|limit| (bytes.len() as u64).min(limit))
                            .unwrap_or(bytes.len() as u64);
                        if accept == 0 {
                            continue;
                        }
                        let now = Instant::now();
                        if !first_byte_seen {
                            first_byte_seen = true;
                            events.push(event(
                                TimelineEventKind::FirstByte,
                                &event_source,
                                &clock,
                                Some(format!("首块 {accept} 字节")),
                                &policy.metric_ids,
                            ));
                        }
                        total_bytes += accept;
                        bucket_bytes += accept;
                        let bucket_elapsed = now.duration_since(bucket_started);
                        if bucket_elapsed >= RATE_SAMPLE_WINDOW {
                            if bucket_bytes > 0 {
                                let rate = bucket_bytes as f64 / bucket_elapsed.as_secs_f64();
                                peak_rate = peak_rate.max(rate);
                            }
                            bucket_bytes = 0;
                            bucket_started = now;
                        }
                        if accept < bytes.len() as u64
                            || max_bytes.is_some_and(|limit| total_bytes >= limit)
                        {
                            stop = Stop::ByteBudget;
                            break;
                        }
                    }
                    Err(error) => {
                        let message = error.to_string();
                        stop = if error.is_timeout() {
                            Stop::TimedOut
                        } else if error.is_redirect() {
                            Stop::Protocol(message)
                        } else {
                            Stop::Network(message)
                        };
                        break;
                    }
                }
            }
        }

        let ended_at = Instant::now();
        let duration = ended_at.duration_since(transfer_started);
        match stop {
            Stop::Complete | Stop::ByteBudget => {
                let seconds = duration.as_secs_f64();
                let average_rate = if seconds > 0.0 {
                    total_bytes as f64 / seconds
                } else {
                    0.0
                };
                if total_bytes > 0 {
                    let final_elapsed = ended_at.duration_since(bucket_started).as_secs_f64();
                    if final_elapsed > 0.0 && bucket_bytes > 0 {
                        peak_rate = peak_rate.max(bucket_bytes as f64 / final_elapsed);
                    }
                    peak_rate = peak_rate.max(average_rate);
                }
                samples.observe("download.transfer_bytes", total_bytes as f64);
                samples.observe("download.duration_ms", seconds * 1000.0);
                if seconds > 0.0 || total_bytes == 0 {
                    samples.observe("download.rate_bytes_per_second", average_rate);
                    samples.observe("download.peak_rate_bytes_per_second", peak_rate);
                } else {
                    let message = "非零传输在计时分辨率内耗时为零，无法计算速率".to_string();
                    samples.unavailable(
                        "download.rate_bytes_per_second",
                        SampleStatus::CollectionFailed,
                        ReasonCode::ProtocolError,
                        Some(message.clone()),
                    );
                    samples.unavailable(
                        "download.peak_rate_bytes_per_second",
                        SampleStatus::CollectionFailed,
                        ReasonCode::ProtocolError,
                        Some(message),
                    );
                }
                outcome(samples, &clock, events, phase_error)
            }
            Stop::Cancelled => {
                if total_bytes > 0 {
                    samples.observe("download.transfer_bytes", total_bytes as f64);
                }
                let message = format!("下载被取消，已接收 {total_bytes} 字节");
                events.push(event(
                    TimelineEventKind::Canceled,
                    &event_source,
                    &clock,
                    Some(message.clone()),
                    &policy.metric_ids,
                ));
                cancelled_outcome(samples, &clock, events, message)
            }
            Stop::TimedOut => {
                if total_bytes > 0 {
                    samples.observe("download.transfer_bytes", total_bytes as f64);
                }
                let message = format!("下载在策略窗口内超时，已接收 {total_bytes} 字节");
                events.push(event(
                    TimelineEventKind::CollectTimeout,
                    &event_source,
                    &clock,
                    Some(message.clone()),
                    &policy.metric_ids,
                ));
                timed_out_outcome(samples, &clock, events, message)
            }
            Stop::Network(message) => {
                if total_bytes > 0 {
                    samples.observe("download.transfer_bytes", total_bytes as f64);
                }
                samples.fill_pending(
                    SampleStatus::CollectionFailed,
                    ReasonCode::NetworkFailure,
                    Some(message.clone()),
                );
                outcome(samples, &clock, events, Some(error("unknown", message)))
            }
            Stop::Protocol(message) => {
                if total_bytes > 0 {
                    samples.observe("download.transfer_bytes", total_bytes as f64);
                }
                samples.fill_pending(
                    SampleStatus::CollectionFailed,
                    ReasonCode::ProtocolError,
                    Some(message.clone()),
                );
                outcome(
                    samples,
                    &clock,
                    events,
                    Some(error("protocol_error", message)),
                )
            }
        }
    }
}

enum Stop {
    Complete,
    ByteBudget,
    Cancelled,
    TimedOut,
    Network(String),
    Protocol(String),
}

fn source(kind: SourceKind) -> Source {
    Source {
        kind,
        name: SOURCE_NAME.to_string(),
        version: Some(VERSION.to_string()),
    }
}

fn default_tls_roots() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    roots
}

fn mark_not_applicable_phases(samples: &mut SampleSet, parsed: &Url) {
    if matches!(parsed.host(), Some(Host::Ipv4(_) | Host::Ipv6(_))) {
        samples.unavailable(
            "download.dns_ms",
            SampleStatus::Nullable,
            ReasonCode::NotApplicable,
            Some("URL 使用 IP 字面量，连接探测无需 DNS 解析".into()),
        );
    }
    if parsed.scheme() == "http" {
        samples.unavailable(
            "download.tls_ms",
            SampleStatus::Nullable,
            ReasonCode::NotApplicable,
            Some("HTTP URL 的连接探测不执行 TLS 握手".into()),
        );
    }
}

fn outcome(
    samples: SampleSet,
    clock: &CaptureClock,
    events: Vec<TimelineEvent>,
    error: Option<crate::measurement::model::AttemptError>,
) -> CaptureOutcome {
    let mut result = build_outcome(samples, clock, events, error);
    relabel_phase_sources(&mut result.samples);
    result
}

fn relabel_phase_sources(samples: &mut [crate::measurement::model::Sample]) {
    for sample in samples {
        if matches!(
            sample.metric_id.as_str(),
            "download.dns_ms" | "download.tcp_ms" | "download.tls_ms"
        ) {
            sample.source.name = PHASE_SOURCE_NAME.to_string();
        }
    }
}

enum PhaseOutcome {
    Completed(Option<crate::measurement::model::AttemptError>),
    Cancelled(String),
    TimedOut(String),
}

enum PhaseAbort {
    Cancelled,
    TimedOut,
}

async fn probe_phases(
    capture: &DownloadCapture,
    parsed: &Url,
    deadline: Option<tokio::time::Instant>,
    cancel: &CancellationToken,
    samples: &mut SampleSet,
) -> PhaseOutcome {
    let is_https = parsed.scheme() == "https";
    let port = parsed
        .port_or_known_default()
        .unwrap_or(if is_https { 443 } else { 80 });
    let host_name = match parsed.host() {
        Some(Host::Domain(domain)) => domain.to_string(),
        Some(Host::Ipv4(ip)) => ip.to_string(),
        Some(Host::Ipv6(ip)) => ip.to_string(),
        None => return PhaseOutcome::Completed(None),
    };

    let addresses = match parsed.host() {
        Some(Host::Ipv4(ip)) => vec![IpAddr::V4(ip)],
        Some(Host::Ipv6(ip)) => vec![IpAddr::V6(ip)],
        Some(Host::Domain(domain)) => {
            let resolver = match TokioAsyncResolver::tokio_from_system_conf() {
                Ok(resolver) => resolver,
                Err(resolve_error) => {
                    let message =
                        format!("读取系统 DNS 配置失败，无法解析 {host_name}: {resolve_error}");
                    samples.unavailable(
                        "download.dns_ms",
                        SampleStatus::CollectionFailed,
                        ReasonCode::ProtocolError,
                        Some(message.clone()),
                    );
                    mark_transport_after_dns_failure(samples, is_https, &message);
                    return PhaseOutcome::Completed(Some(error("protocol_error", message)));
                }
            };
            let started = Instant::now();
            let lookup = match controlled(resolver.lookup_ip(domain), deadline, cancel).await {
                Ok(Ok(lookup)) => lookup,
                Ok(Err(resolve_error)) => {
                    let message = format!("独立 DNS 解析失败 {host_name}: {resolve_error}");
                    samples.unavailable(
                        "download.dns_ms",
                        SampleStatus::CollectionFailed,
                        ReasonCode::NetworkFailure,
                        Some(message.clone()),
                    );
                    mark_transport_after_dns_failure(samples, is_https, &message);
                    return PhaseOutcome::Completed(Some(error("unknown", message)));
                }
                Err(PhaseAbort::Cancelled) => {
                    return PhaseOutcome::Cancelled("独立连接探测在 DNS 阶段被取消".into());
                }
                Err(PhaseAbort::TimedOut) => {
                    return PhaseOutcome::TimedOut("独立连接探测在 DNS 阶段达到策略期限".into());
                }
            };
            let addresses: Vec<IpAddr> = lookup.iter().collect();
            if addresses.is_empty() {
                let message = format!("独立 DNS 解析未返回地址 {host_name}");
                samples.unavailable(
                    "download.dns_ms",
                    SampleStatus::CollectionFailed,
                    ReasonCode::NetworkFailure,
                    Some(message.clone()),
                );
                mark_transport_after_dns_failure(samples, is_https, &message);
                return PhaseOutcome::Completed(Some(error("unknown", message)));
            }
            samples.observe("download.dns_ms", started.elapsed().as_secs_f64() * 1000.0);
            addresses
        }
        None => return PhaseOutcome::Completed(None),
    };

    let tcp_started = Instant::now();
    let mut connected = None;
    let mut tcp_errors = Vec::new();
    for address in addresses {
        let socket = SocketAddr::new(address, port);
        match controlled(TcpStream::connect(socket), deadline, cancel).await {
            Ok(Ok(stream)) => {
                connected = Some(stream);
                break;
            }
            Ok(Err(connect_error)) => {
                tcp_errors.push(format!("{socket}: {connect_error}"));
            }
            Err(PhaseAbort::Cancelled) => {
                return PhaseOutcome::Cancelled("独立连接探测在 TCP 阶段被取消".into());
            }
            Err(PhaseAbort::TimedOut) => {
                return PhaseOutcome::TimedOut("独立连接探测在 TCP 阶段达到策略期限".into());
            }
        }
    }
    let Some(stream) = connected else {
        let message = format!(
            "独立 TCP 连接失败 {host_name}:{port}: {}",
            tcp_errors.join("; ")
        );
        samples.unavailable(
            "download.tcp_ms",
            SampleStatus::CollectionFailed,
            ReasonCode::NetworkFailure,
            Some(message.clone()),
        );
        if is_https {
            samples.unavailable(
                "download.tls_ms",
                SampleStatus::CollectionFailed,
                ReasonCode::NetworkFailure,
                Some(message.clone()),
            );
        }
        return PhaseOutcome::Completed(Some(error("unknown", message)));
    };
    samples.observe(
        "download.tcp_ms",
        tcp_started.elapsed().as_secs_f64() * 1000.0,
    );

    if !is_https {
        return PhaseOutcome::Completed(None);
    }

    let server_name = match tls_server_name(parsed) {
        Ok(server_name) => server_name,
        Err(message) => {
            samples.unavailable(
                "download.tls_ms",
                SampleStatus::CollectionFailed,
                ReasonCode::ProtocolError,
                Some(message.clone()),
            );
            return PhaseOutcome::Completed(Some(error("protocol_error", message)));
        }
    };
    let connector = match capture.tls_connector() {
        Ok(connector) => connector,
        Err(message) => {
            samples.unavailable(
                "download.tls_ms",
                SampleStatus::CollectionFailed,
                ReasonCode::ProtocolError,
                Some(message.clone()),
            );
            return PhaseOutcome::Completed(Some(error("protocol_error", message)));
        }
    };
    let tls_started = Instant::now();
    match controlled(connector.connect(server_name, stream), deadline, cancel).await {
        Ok(Ok(_stream)) => {
            samples.observe(
                "download.tls_ms",
                tls_started.elapsed().as_secs_f64() * 1000.0,
            );
            PhaseOutcome::Completed(None)
        }
        Ok(Err(tls_error)) => {
            let message = format!("独立 TLS 握手失败 {host_name}:{port}: {tls_error}");
            samples.unavailable(
                "download.tls_ms",
                SampleStatus::CollectionFailed,
                ReasonCode::ProtocolError,
                Some(message.clone()),
            );
            PhaseOutcome::Completed(Some(error("protocol_error", message)))
        }
        Err(PhaseAbort::Cancelled) => {
            PhaseOutcome::Cancelled("独立连接探测在 TLS 阶段被取消".into())
        }
        Err(PhaseAbort::TimedOut) => {
            PhaseOutcome::TimedOut("独立连接探测在 TLS 阶段达到策略期限".into())
        }
    }
}

fn mark_transport_after_dns_failure(samples: &mut SampleSet, is_https: bool, message: &str) {
    samples.unavailable(
        "download.tcp_ms",
        SampleStatus::CollectionFailed,
        ReasonCode::NetworkFailure,
        Some(format!("{message}；未建立独立 TCP 连接")),
    );
    if is_https {
        samples.unavailable(
            "download.tls_ms",
            SampleStatus::CollectionFailed,
            ReasonCode::NetworkFailure,
            Some(format!("{message}；未执行独立 TLS 握手")),
        );
    }
}

fn tls_server_name(parsed: &Url) -> Result<ServerName<'static>, String> {
    match parsed.host() {
        Some(Host::Domain(domain)) => ServerName::try_from(domain.to_string())
            .map_err(|error| format!("TLS 主机名无效 {domain}: {error}")),
        Some(Host::Ipv4(ip)) => Ok(ServerName::from(IpAddr::V4(ip))),
        Some(Host::Ipv6(ip)) => Ok(ServerName::from(IpAddr::V6(ip))),
        None => Err("TLS 探测缺少主机名".into()),
    }
}

async fn controlled<F: std::future::Future>(
    future: F,
    deadline: Option<tokio::time::Instant>,
    cancel: &CancellationToken,
) -> Result<F::Output, PhaseAbort> {
    tokio::pin!(future);
    let cancelled = cancel.cancelled();
    tokio::pin!(cancelled);
    let deadline_wait = wait_until(deadline);
    tokio::pin!(deadline_wait);
    tokio::select! {
        biased;
        _ = &mut cancelled => Err(PhaseAbort::Cancelled),
        _ = &mut deadline_wait => Err(PhaseAbort::TimedOut),
        value = &mut future => Ok(value),
    }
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
    relabel_phase_sources(&mut result.samples);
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
    use std::net::SocketAddr;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;
    use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use tokio_rustls::rustls::ServerConfig;
    use tokio_rustls::TlsAcceptor;
    use uuid::Uuid;

    #[derive(Default)]
    struct ServerStats {
        connections: AtomicUsize,
        requests: AtomicUsize,
    }

    struct TestServer {
        address: SocketAddr,
        accept_task: JoinHandle<()>,
        stats: Arc<ServerStats>,
    }

    impl TestServer {
        async fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let stats = Arc::new(ServerStats::default());
            let accept_stats = stats.clone();
            let accept_task = tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        break;
                    };
                    accept_stats.connections.fetch_add(1, Ordering::SeqCst);
                    tokio::spawn(handle_connection(stream, accept_stats.clone()));
                }
            });
            Self {
                address,
                accept_task,
                stats,
            }
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.accept_task.abort();
        }
    }

    async fn handle_connection<S>(mut stream: S, stats: Arc<ServerStats>)
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let mut request = vec![0u8; 8192];
        let mut length = 0usize;
        loop {
            let Ok(read) = stream.read(&mut request[length..]).await else {
                return;
            };
            if read == 0 {
                return;
            }
            length += read;
            if request[..length]
                .windows(4)
                .any(|window| window == b"\r\n\r\n")
            {
                break;
            }
            if length == request.len() {
                return;
            }
        }
        let request = String::from_utf8_lossy(&request[..length]);
        let path = request
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .unwrap_or("/");
        stats.requests.fetch_add(1, Ordering::SeqCst);

        if let Some(size) = path.strip_prefix("/body/") {
            let Ok(size) = size.parse::<u64>() else {
                return;
            };
            let header =
                format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n");
            if stream.write_all(header.as_bytes()).await.is_err() {
                return;
            }
            write_bytes(&mut stream, size).await;
        } else if path == "/empty" {
            let _ = stream
                .write_all(
                    b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
        } else if path == "/slow" {
            let header = "HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\nConnection: close\r\n\r\n";
            if stream.write_all(header.as_bytes()).await.is_err() {
                return;
            }
            if stream.write_all(&[b'x'; 128]).await.is_err() {
                return;
            }
            let _ = stream.flush().await;
            tokio::time::sleep(Duration::from_secs(2)).await;
            write_bytes(&mut stream, 1000000 - 128).await;
        } else if path == "/status/503" {
            let _ = stream
                .write_all(
                    b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
        } else {
            let _ = stream
                .write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
        }
    }

    async fn write_bytes<S>(stream: &mut S, mut remaining: u64)
    where
        S: AsyncWrite + Unpin,
    {
        let chunk = [b'x'; 8192];
        while remaining > 0 {
            let size = remaining.min(chunk.len() as u64) as usize;
            if stream.write_all(&chunk[..size]).await.is_err() {
                return;
            }
            remaining -= size as u64;
        }
    }

    fn run_openssl(command: &mut Command) {
        let output = command.output().expect("启动 openssl 失败");
        assert!(
            output.status.success(),
            "openssl 命令失败: {command:?}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    struct IssuedCertificate {
        cert_der: Vec<u8>,
        key_der: Vec<u8>,
    }

    struct CertificateAuthority {
        dir: PathBuf,
        cert_pem: String,
        cert_der: Vec<u8>,
    }

    impl CertificateAuthority {
        fn create(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "np-download-ca-{}-{}",
                std::process::id(),
                Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(&dir).expect("创建临时证书目录失败");
            run_openssl(
                Command::new("openssl")
                    .arg("req")
                    .arg("-x509")
                    .arg("-newkey")
                    .arg("rsa:2048")
                    .arg("-nodes")
                    .arg("-keyout")
                    .arg(dir.join("ca.key"))
                    .arg("-out")
                    .arg(dir.join("ca.pem"))
                    .arg("-days")
                    .arg("2")
                    .arg("-sha256")
                    .arg("-subj")
                    .arg(format!("/CN={label}"))
                    .arg("-addext")
                    .arg("basicConstraints=critical,CA:TRUE")
                    .arg("-addext")
                    .arg("keyUsage=critical,keyCertSign,cRLSign"),
            );
            run_openssl(
                Command::new("openssl")
                    .arg("x509")
                    .arg("-in")
                    .arg(dir.join("ca.pem"))
                    .arg("-outform")
                    .arg("der")
                    .arg("-out")
                    .arg(dir.join("ca.der")),
            );
            let cert_pem = std::fs::read_to_string(dir.join("ca.pem")).expect("读取 CA 证书失败");
            let cert_der = std::fs::read(dir.join("ca.der")).expect("读取 CA 证书 DER 失败");
            Self {
                dir,
                cert_pem,
                cert_der,
            }
        }

        fn issue(&self, san: &str) -> IssuedCertificate {
            let dir = self.dir.as_path();
            run_openssl(
                Command::new("openssl")
                    .arg("req")
                    .arg("-newkey")
                    .arg("rsa:2048")
                    .arg("-nodes")
                    .arg("-keyout")
                    .arg(dir.join("server.key"))
                    .arg("-out")
                    .arg(dir.join("server.csr"))
                    .arg("-subj")
                    .arg("/CN=download-test-server"),
            );
            let extensions = dir.join("server.ext");
            std::fs::write(
                &extensions,
                format!(
                    "subjectAltName={san}\nbasicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n"
                ),
            )
            .expect("写入证书扩展失败");
            run_openssl(
                Command::new("openssl")
                    .arg("x509")
                    .arg("-req")
                    .arg("-in")
                    .arg(dir.join("server.csr"))
                    .arg("-CA")
                    .arg(dir.join("ca.pem"))
                    .arg("-CAkey")
                    .arg(dir.join("ca.key"))
                    .arg("-CAcreateserial")
                    .arg("-out")
                    .arg(dir.join("server.pem"))
                    .arg("-days")
                    .arg("2")
                    .arg("-sha256")
                    .arg("-extfile")
                    .arg(&extensions),
            );
            run_openssl(
                Command::new("openssl")
                    .arg("x509")
                    .arg("-in")
                    .arg(dir.join("server.pem"))
                    .arg("-outform")
                    .arg("der")
                    .arg("-out")
                    .arg(dir.join("server.der")),
            );
            run_openssl(
                Command::new("openssl")
                    .arg("pkcs8")
                    .arg("-topk8")
                    .arg("-nocrypt")
                    .arg("-in")
                    .arg(dir.join("server.key"))
                    .arg("-outform")
                    .arg("der")
                    .arg("-out")
                    .arg(dir.join("server-key.der")),
            );
            IssuedCertificate {
                cert_der: std::fs::read(dir.join("server.der")).expect("读取服务端证书失败"),
                key_der: std::fs::read(dir.join("server-key.der")).expect("读取服务端私钥失败"),
            }
        }
    }

    impl Drop for CertificateAuthority {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn root_store(cert_der: &[u8]) -> RootCertStore {
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(cert_der.to_vec()))
            .expect("加入测试 CA 失败");
        roots
    }

    fn trusted_client(ca_pem: &str) -> reqwest::Client {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::limited(5))
            .add_root_certificate(
                reqwest::Certificate::from_pem(ca_pem.as_bytes()).expect("解析测试 CA 失败"),
            )
            .build()
            .unwrap()
    }

    struct TlsServer {
        address: SocketAddr,
        accept_task: JoinHandle<()>,
        stats: Arc<ServerStats>,
    }

    impl TlsServer {
        async fn start(identity: IssuedCertificate) -> Self {
            let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
            let config = ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(identity.cert_der)],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.key_der)),
                )
                .unwrap();
            let acceptor = TlsAcceptor::from(Arc::new(config));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let stats = Arc::new(ServerStats::default());
            let accept_stats = stats.clone();
            let accept_task = tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        break;
                    };
                    accept_stats.connections.fetch_add(1, Ordering::SeqCst);
                    let acceptor = acceptor.clone();
                    let connection_stats = accept_stats.clone();
                    tokio::spawn(async move {
                        let Ok(stream) = acceptor.accept(stream).await else {
                            return;
                        };
                        handle_connection(stream, connection_stats).await;
                    });
                }
            });
            Self {
                address,
                accept_task,
                stats,
            }
        }
    }

    impl Drop for TlsServer {
        fn drop(&mut self) {
            self.accept_task.abort();
        }
    }

    struct StalledServer {
        address: SocketAddr,
        accept_task: JoinHandle<()>,
        handshake_bytes: Arc<AtomicUsize>,
    }

    impl StalledServer {
        async fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let handshake_bytes = Arc::new(AtomicUsize::new(0));
            let accept_bytes = handshake_bytes.clone();
            let accept_task = tokio::spawn(async move {
                let mut held = Vec::new();
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        break;
                    };
                    let mut initial = [0u8; 1];
                    if stream.read(&mut initial).await.unwrap_or(0) > 0 {
                        accept_bytes.fetch_add(1, Ordering::SeqCst);
                    }
                    held.push(stream);
                }
            });
            Self {
                address,
                accept_task,
                handshake_bytes,
            }
        }
    }

    impl Drop for StalledServer {
        fn drop(&mut self) {
            self.accept_task.abort();
        }
    }

    fn assert_fully_accounted(outcome: &CaptureOutcome) {
        for sample in &outcome.samples {
            assert!(
                matches!(
                    sample.status,
                    SampleStatus::Observed | SampleStatus::Nullable
                ),
                "{} 状态为 {:?}",
                sample.metric_id,
                sample.status
            );
        }
    }

    fn assert_phase_failure(outcome: &CaptureOutcome, message_fragment: &str) {
        let tls = sample(outcome, "download.tls_ms");
        assert_eq!(tls.status, SampleStatus::CollectionFailed);
        assert_eq!(tls.value, None);
        let reason = tls.reason.as_ref().expect("TLS 失败缺少原因");
        assert_eq!(reason.code, ReasonCode::ProtocolError);
        assert!(
            reason
                .message
                .as_deref()
                .is_some_and(|message| message.contains(message_fragment)),
            "TLS 失败说明未包含 {message_fragment}: {:?}",
            reason.message
        );
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()
            .unwrap()
    }

    fn policy(max_wall_ms: u64, max_bytes: Option<u64>) -> ModePolicy {
        let mut policy = mode_policy(TaskType::Download, Mode::Quick).clone();
        policy.window.max_wall_ms = Some(max_wall_ms);
        policy.window.max_bytes = max_bytes;
        policy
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
        sample
            .value
            .unwrap_or_else(|| panic!("missing value {metric_id}"))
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
    async fn real_http_transfer_and_empty_body_keep_observed_zero() {
        let server = TestServer::start().await;
        let capture = DownloadCapture::new(client());
        let body_url = format!("http://{}/body/65536", server.address);
        let outcome = capture
            .capture(&body_url, &policy(5000, None), CancellationToken::new())
            .await;

        assert_eq!(outcome.validity, Validity::Valid);
        assert!(outcome.error.is_none());
        assert!(outcome.playback.is_none());
        assert_eq!(assert_observed(&outcome, "download.response_status"), 200.0);
        assert_eq!(
            assert_observed(&outcome, "download.transfer_bytes"),
            65536.0
        );
        assert!(assert_observed(&outcome, "download.ttfb_ms") >= 0.0);
        assert!(assert_observed(&outcome, "download.duration_ms") >= 0.0);
        let rate = assert_observed(&outcome, "download.rate_bytes_per_second");
        let peak = assert_observed(&outcome, "download.peak_rate_bytes_per_second");
        assert!(rate > 0.0);
        assert!(peak + 1.0 >= rate);
        for metric_id in ["download.dns_ms", "download.tls_ms"] {
            assert_unavailable(
                &outcome,
                metric_id,
                SampleStatus::Nullable,
                ReasonCode::NotApplicable,
            );
        }
        assert!(assert_observed(&outcome, "download.tcp_ms") >= 0.0);
        assert_fully_accounted(&outcome);
        assert_eq!(server.stats.requests.load(Ordering::SeqCst), 1);
        let kinds: Vec<_> = outcome.events.iter().map(|event| event.kind).collect();
        assert_eq!(
            kinds,
            vec![
                TimelineEventKind::DownloadStart,
                TimelineEventKind::FirstByte
            ]
        );

        let empty_url = format!("http://{}/empty", server.address);
        let empty = capture
            .capture(&empty_url, &policy(5000, None), CancellationToken::new())
            .await;
        assert_eq!(empty.validity, Validity::Valid);
        assert!(empty.error.is_none());
        assert_eq!(assert_observed(&empty, "download.response_status"), 204.0);
        assert_eq!(assert_observed(&empty, "download.transfer_bytes"), 0.0);
        assert_eq!(
            assert_observed(&empty, "download.rate_bytes_per_second"),
            0.0
        );
        assert_eq!(
            assert_observed(&empty, "download.peak_rate_bytes_per_second"),
            0.0
        );
        assert!(empty
            .events
            .iter()
            .all(|event| event.kind != TimelineEventKind::FirstByte));
        assert_unavailable(
            &empty,
            "download.dns_ms",
            SampleStatus::Nullable,
            ReasonCode::NotApplicable,
        );
        assert_unavailable(
            &empty,
            "download.tls_ms",
            SampleStatus::Nullable,
            ReasonCode::NotApplicable,
        );
        assert!(assert_observed(&empty, "download.tcp_ms") >= 0.0);
        assert_fully_accounted(&empty);
        assert_eq!(server.stats.requests.load(Ordering::SeqCst), 2);
        validate_outcome(
            &outcome,
            &policy(5000, None),
            TaskType::Download,
            Mode::Quick,
        );
        validate_outcome(&empty, &policy(5000, None), TaskType::Download, Mode::Quick);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn domain_http_target_observes_dns_phase() {
        let server = TestServer::start().await;
        let capture = DownloadCapture::new(client());
        let url = format!("http://localhost:{}/body/4096", server.address.port());
        let outcome = capture
            .capture(&url, &policy(5000, None), CancellationToken::new())
            .await;

        assert_eq!(outcome.validity, Validity::Valid);
        assert!(outcome.error.is_none());
        assert_eq!(assert_observed(&outcome, "download.response_status"), 200.0);
        assert_eq!(assert_observed(&outcome, "download.transfer_bytes"), 4096.0);
        assert!(assert_observed(&outcome, "download.dns_ms") >= 0.0);
        assert!(assert_observed(&outcome, "download.tcp_ms") >= 0.0);
        assert_unavailable(
            &outcome,
            "download.tls_ms",
            SampleStatus::Nullable,
            ReasonCode::NotApplicable,
        );
        assert_fully_accounted(&outcome);
        assert_eq!(server.stats.requests.load(Ordering::SeqCst), 1);
        validate_outcome(
            &outcome,
            &policy(5000, None),
            TaskType::Download,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn https_handshake_observes_phases_and_completes_transfer() {
        let ca = CertificateAuthority::create("NetPulse Test CA");
        let server = TlsServer::start(ca.issue("IP:127.0.0.1")).await;
        let capture =
            DownloadCapture::with_tls_roots(trusted_client(&ca.cert_pem), root_store(&ca.cert_der));
        let url = format!("https://{}/body/65536", server.address);
        let outcome = capture
            .capture(&url, &policy(5000, None), CancellationToken::new())
            .await;

        assert_eq!(outcome.validity, Validity::Valid);
        assert!(outcome.error.is_none());
        assert_eq!(assert_observed(&outcome, "download.response_status"), 200.0);
        assert_eq!(
            assert_observed(&outcome, "download.transfer_bytes"),
            65536.0
        );
        assert_unavailable(
            &outcome,
            "download.dns_ms",
            SampleStatus::Nullable,
            ReasonCode::NotApplicable,
        );
        assert!(assert_observed(&outcome, "download.tcp_ms") >= 0.0);
        assert!(assert_observed(&outcome, "download.tls_ms") >= 0.0);
        assert_fully_accounted(&outcome);
        assert_eq!(server.stats.requests.load(Ordering::SeqCst), 1);
        assert!(server.stats.connections.load(Ordering::SeqCst) >= 2);
        validate_outcome(
            &outcome,
            &policy(5000, None),
            TaskType::Download,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn https_rejects_untrusted_certificate() {
        let trusted = CertificateAuthority::create("NetPulse Trusted CA");
        let untrusted = CertificateAuthority::create("NetPulse Untrusted CA");
        let server = TlsServer::start(untrusted.issue("IP:127.0.0.1")).await;
        let capture = DownloadCapture::with_tls_roots(
            trusted_client(&trusted.cert_pem),
            root_store(&trusted.cert_der),
        );
        let url = format!("https://{}/body/1024", server.address);
        let outcome = capture
            .capture(&url, &policy(5000, None), CancellationToken::new())
            .await;

        assert_eq!(outcome.validity, Validity::Valid);
        assert!(outcome.error.is_some());
        assert_phase_failure(&outcome, "UnknownIssuer");
        assert!(assert_observed(&outcome, "download.tcp_ms") >= 0.0);
        assert_eq!(server.stats.requests.load(Ordering::SeqCst), 0);
        validate_outcome(
            &outcome,
            &policy(5000, None),
            TaskType::Download,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn https_rejects_certificate_name_mismatch() {
        let ca = CertificateAuthority::create("NetPulse Test CA");
        let server = TlsServer::start(ca.issue("DNS:wrong.example")).await;
        let capture =
            DownloadCapture::with_tls_roots(trusted_client(&ca.cert_pem), root_store(&ca.cert_der));
        let url = format!("https://{}/body/1024", server.address);
        let outcome = capture
            .capture(&url, &policy(5000, None), CancellationToken::new())
            .await;

        assert_eq!(outcome.validity, Validity::Valid);
        assert!(outcome.error.is_some());
        assert_phase_failure(&outcome, "certificate not valid for name");
        assert!(assert_observed(&outcome, "download.tcp_ms") >= 0.0);
        assert_eq!(server.stats.requests.load(Ordering::SeqCst), 0);
        validate_outcome(
            &outcome,
            &policy(5000, None),
            TaskType::Download,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn probe_respects_deadline_before_main_download() {
        let server = StalledServer::start().await;
        let capture = DownloadCapture::new(client());
        let url = format!("https://{}/body/1", server.address);
        let started = Instant::now();
        let outcome = capture
            .capture(&url, &policy(300, None), CancellationToken::new())
            .await;

        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(outcome.validity, Validity::Valid);
        assert_eq!(
            outcome.error.as_ref().map(|error| error.code.as_str()),
            Some("timeout")
        );
        let tls = sample(&outcome, "download.tls_ms");
        assert_eq!(tls.status, SampleStatus::CollectionFailed);
        assert_eq!(tls.value, None);
        assert_eq!(
            tls.reason.as_ref().map(|reason| reason.code),
            Some(ReasonCode::Timeout)
        );
        assert!(assert_observed(&outcome, "download.tcp_ms") >= 0.0);
        assert_unavailable(
            &outcome,
            "download.dns_ms",
            SampleStatus::Nullable,
            ReasonCode::NotApplicable,
        );
        assert!(outcome.events.iter().any(|event| {
            event.kind == TimelineEventKind::CollectTimeout
                && event
                    .detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains("TLS 阶段"))
        }));
        validate_outcome(
            &outcome,
            &policy(300, None),
            TaskType::Download,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn probe_respects_cancellation() {
        let server = StalledServer::start().await;
        let url = format!("https://{}/body/1", server.address);
        let token = CancellationToken::new();
        let capture_token = token.clone();
        let capture = DownloadCapture::new(client());
        let task = tokio::spawn(async move {
            capture
                .capture(&url, &policy(5000, None), capture_token)
                .await
        });
        let wait_deadline = Instant::now() + Duration::from_secs(2);
        while server.handshake_bytes.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < wait_deadline, "探测未进入 TLS 握手");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        token.cancel();
        let outcome = task.await.unwrap();

        assert_eq!(outcome.validity, Validity::Invalid);
        assert_eq!(
            outcome.invalid_reasons,
            vec![InvalidReason::CanceledPartial]
        );
        assert_eq!(
            outcome.error.as_ref().map(|error| error.code.as_str()),
            Some("canceled_by_user")
        );
        let tls = sample(&outcome, "download.tls_ms");
        assert_eq!(tls.status, SampleStatus::NotCollected);
        assert_eq!(tls.value, None);
        assert_eq!(
            tls.reason.as_ref().map(|reason| reason.code),
            Some(ReasonCode::CanceledPartial)
        );
        assert!(assert_observed(&outcome, "download.tcp_ms") >= 0.0);
        assert!(outcome.events.iter().any(|event| {
            event.kind == TimelineEventKind::Canceled
                && event
                    .detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains("TLS 阶段"))
        }));
        validate_outcome(
            &outcome,
            &policy(5000, None),
            TaskType::Download,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn byte_budget_stops_real_stream_at_exact_count() {
        let server = TestServer::start().await;
        let capture = DownloadCapture::new(client());
        let url = format!("http://{}/body/4194304", server.address);
        let outcome = capture
            .capture(&url, &policy(5000, Some(4096)), CancellationToken::new())
            .await;

        assert_eq!(outcome.validity, Validity::Valid);
        assert!(outcome.error.is_none());
        assert_eq!(assert_observed(&outcome, "download.transfer_bytes"), 4096.0);
        assert!(assert_observed(&outcome, "download.duration_ms") >= 0.0);
        assert!(assert_observed(&outcome, "download.rate_bytes_per_second") >= 0.0);
        assert!(assert_observed(&outcome, "download.peak_rate_bytes_per_second") >= 0.0);
        validate_outcome(
            &outcome,
            &policy(5000, Some(4096)),
            TaskType::Download,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancellation_retains_partial_bytes_without_final_throughput() {
        let server = TestServer::start().await;
        let url = format!("http://{}/slow", server.address);
        let token = CancellationToken::new();
        let capture_token = token.clone();
        let capture = DownloadCapture::new(client());
        let task = tokio::spawn(async move {
            capture
                .capture(&url, &policy(5000, None), capture_token)
                .await
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        token.cancel();
        let outcome = task.await.unwrap();

        assert_eq!(outcome.validity, Validity::Invalid);
        assert_eq!(
            outcome.invalid_reasons,
            vec![InvalidReason::CanceledPartial]
        );
        assert_eq!(
            outcome.error.as_ref().map(|error| error.code.as_str()),
            Some("canceled_by_user")
        );
        assert_eq!(assert_observed(&outcome, "download.transfer_bytes"), 128.0);
        assert_observed(&outcome, "download.ttfb_ms");
        for metric_id in [
            "download.duration_ms",
            "download.rate_bytes_per_second",
            "download.peak_rate_bytes_per_second",
        ] {
            assert_unavailable(
                &outcome,
                metric_id,
                SampleStatus::NotCollected,
                ReasonCode::CanceledPartial,
            );
        }
        assert!(outcome
            .events
            .iter()
            .any(|event| event.kind == TimelineEventKind::Canceled));
        validate_outcome(
            &outcome,
            &policy(5000, None),
            TaskType::Download,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn wall_timeout_preserves_headers_and_partial_bytes() {
        let server = TestServer::start().await;
        let capture = DownloadCapture::new(client());
        let url = format!("http://{}/slow", server.address);
        let outcome = capture
            .capture(&url, &policy(300, None), CancellationToken::new())
            .await;

        assert_eq!(outcome.validity, Validity::Valid);
        assert_eq!(
            outcome.error.as_ref().map(|error| error.code.as_str()),
            Some("timeout")
        );
        assert_eq!(assert_observed(&outcome, "download.transfer_bytes"), 128.0);
        assert_observed(&outcome, "download.ttfb_ms");
        for metric_id in [
            "download.duration_ms",
            "download.rate_bytes_per_second",
            "download.peak_rate_bytes_per_second",
        ] {
            assert_unavailable(
                &outcome,
                metric_id,
                SampleStatus::CollectionFailed,
                ReasonCode::Timeout,
            );
        }
        assert!(outcome
            .events
            .iter()
            .any(|event| event.kind == TimelineEventKind::CollectTimeout));
        validate_outcome(
            &outcome,
            &policy(300, None),
            TaskType::Download,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn http_failure_keeps_status_without_fabricating_zero_bytes() {
        let server = TestServer::start().await;
        let capture = DownloadCapture::new(client());
        let url = format!("http://{}/status/503", server.address);
        let outcome = capture
            .capture(&url, &policy(5000, None), CancellationToken::new())
            .await;

        assert_eq!(outcome.validity, Validity::Valid);
        assert_eq!(
            outcome.error.as_ref().map(|error| error.code.as_str()),
            Some("protocol_error")
        );
        assert_eq!(assert_observed(&outcome, "download.response_status"), 503.0);
        assert_observed(&outcome, "download.ttfb_ms");
        assert_unavailable(
            &outcome,
            "download.transfer_bytes",
            SampleStatus::CollectionFailed,
            ReasonCode::ProtocolError,
        );
        assert!(outcome
            .events
            .iter()
            .all(|event| event.kind != TimelineEventKind::FirstByte));
        validate_outcome(
            &outcome,
            &policy(5000, None),
            TaskType::Download,
            Mode::Quick,
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn policy_blocks_non_http_target_and_zero_window_is_not_collected() {
        let capture = DownloadCapture::new(client());
        let blocked = capture
            .capture(
                "ftp://127.0.0.1/archive",
                &policy(5000, None),
                CancellationToken::new(),
            )
            .await;
        assert_eq!(blocked.validity, Validity::Valid);
        assert_eq!(
            blocked.error.as_ref().map(|error| error.code.as_str()),
            Some("unknown")
        );
        for sample in &blocked.samples {
            assert_eq!(sample.status, SampleStatus::Blocked);
            assert_eq!(
                sample.reason.as_ref().map(|reason| reason.code),
                Some(ReasonCode::PolicyBlocked)
            );
        }
        assert!(blocked
            .events
            .iter()
            .any(|event| event.kind == TimelineEventKind::AccessBlock));

        let zero = capture
            .capture(
                "http://127.0.0.1/never-requested",
                &policy(0, None),
                CancellationToken::new(),
            )
            .await;
        assert_eq!(zero.validity, Validity::Valid);
        assert!(zero.error.is_none());
        assert!(zero.events.is_empty());
        for sample in &zero.samples {
            assert_eq!(sample.status, SampleStatus::NotCollected);
            assert_eq!(
                sample.reason.as_ref().map(|reason| reason.code),
                Some(ReasonCode::WindowClosed)
            );
        }
        validate_outcome(
            &blocked,
            &policy(5000, None),
            TaskType::Download,
            Mode::Quick,
        );
        validate_outcome(&zero, &policy(0, None), TaskType::Download, Mode::Quick);
    }

    #[tokio::test]
    async fn target_transport_probe_measures_local_dns_and_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accept = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                drop(stream);
            }
        });
        let timing = probe_target_transport(
            &format!("http://localhost:{port}/"),
            Duration::from_secs(3),
            &CancellationToken::new(),
        )
        .await;
        accept.abort();
        assert!(timing.dns_ms.is_some(), "localhost DNS was not measured");
        assert!(timing.tcp_ms.is_some(), "localhost TCP was not measured");
        assert!(timing.dns_ms.unwrap() >= 0.0);
        assert!(timing.tcp_ms.unwrap() >= 0.0);
    }
}
