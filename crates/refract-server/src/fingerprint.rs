use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use refract_ir::{CanonicalError, ErrorKind, Protocol};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::state::AppState;

const SOURCE: &str = "https://lm.ikale.io/data/";
const DETECTOR: &str = "shared_detector.bin";
const MANIFEST_LIMIT: usize = 1024 * 1024;
const COMPRESSED_LIMIT: usize = 16 * 1024 * 1024;
const DETECTOR_LIMIT: usize = 64 * 1024 * 1024;
const REFRESH_INTERVAL: Duration = Duration::from_secs(86_400);
const REFRESH_RETRY: Duration = Duration::from_secs(900);
pub(crate) const SAMPLE_LIMIT: usize = 64 * 1024;

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Model {
    pub id: String,
    display_name: String,
    family: String,
}

#[derive(Deserialize)]
struct Parts {
    sha256: String,
    bytes: usize,
    parts: Vec<String>,
}

#[derive(Deserialize)]
struct Manifest {
    schema: String,
    detector_schema: String,
    built_at: DateTime<Utc>,
    models: Vec<Model>,
    files: std::collections::BTreeMap<String, Parts>,
}

impl Manifest {
    fn detector(&self) -> Result<&Parts, String> {
        let file = self.files.get(DETECTOR).ok_or("指纹库清单缺少检测器")?;
        if self.schema != "lmfpd-data-v1"
            || self.detector_schema != "shared-detector-v2"
            || file.sha256.len() != 64
            || !file.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
            || !(1..=COMPRESSED_LIMIT).contains(&file.bytes)
            || !(1..=16).contains(&file.parts.len())
            || file.parts.iter().any(|part| {
                part.is_empty()
                    || part.len() > 128
                    || !part.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                    })
                    || part == "."
                    || part == ".."
            })
        {
            return Err("指纹库版本或文件清单不受支持".into());
        }
        Ok(file)
    }
}

pub(crate) struct Reference {
    manifest: Manifest,
    detector: lmfpd::Detector,
    slot: usize,
}

impl Reference {
    pub fn models(&self) -> &[Model] {
        &self.manifest.models
    }
    pub fn built_at(&self) -> DateTime<Utc> {
        self.manifest.built_at
    }
    fn has_model(&self, id: &str) -> bool {
        self.models().iter().any(|model| model.id == id)
    }
    fn version(&self) -> &str {
        &self.manifest.files[DETECTOR].sha256
    }

    fn read(root: &Path, slot: usize) -> Result<Self, String> {
        let path = root.join(slot.to_string());
        let raw =
            std::fs::read(path.join("unified_bank.json")).map_err(|error| error.to_string())?;
        let manifest: Manifest = serde_json::from_slice(&raw).map_err(|error| error.to_string())?;
        let file = manifest.detector()?;
        let bytes = std::fs::read(path.join(DETECTOR)).map_err(|error| error.to_string())?;
        if bytes.len() > DETECTOR_LIMIT || hex::encode(Sha256::digest(&bytes)) != file.sha256 {
            return Err("指纹库完整性校验失败".into());
        }
        let detector = lmfpd::Detector::load(&lmfpd::LoadOptions {
            sources: vec![path.to_string_lossy().into_owned()],
            ..Default::default()
        })
        .map_err(|error| error.to_string())?;
        Ok(Self {
            manifest,
            detector,
            slot,
        })
    }
}

#[derive(Default)]
struct Cache {
    reference: Option<Arc<Reference>>,
    checked_at: Option<Instant>,
    refreshing: bool,
}

#[derive(Clone, Default)]
pub(crate) struct Bank(Arc<Mutex<Cache>>);

impl Bank {
    pub async fn get(&self, state: &AppState) -> Result<Arc<Reference>, CanonicalError> {
        let root = state
            .site_state_path
            .as_deref()
            .and_then(Path::parent)
            .unwrap_or_else(|| Path::new("data"))
            .join("lmfpd");
        let mut cache = self.0.lock().await;
        if cache.checked_at.is_none() && cache.reference.is_none() {
            let disk = root.clone();
            cache.reference = tokio::task::spawn_blocking(move || {
                [0, 1]
                    .into_iter()
                    .filter_map(|slot| Reference::read(&disk, slot).ok())
                    .max_by_key(Reference::built_at)
                    .map(Arc::new)
            })
            .await
            .ok()
            .flatten();
        }
        if let Some(reference) = cache.reference.clone() {
            if !cache.refreshing
                && cache
                    .checked_at
                    .is_none_or(|check| check.elapsed() >= REFRESH_INTERVAL)
            {
                cache.refreshing = true;
                cache.checked_at = Some(Instant::now());
                let current = reference.clone();
                let bank = self.clone();
                tokio::spawn(async move {
                    let update = download_reference(root, Some(&current)).await;
                    let mut cache = bank.0.lock().await;
                    cache.refreshing = false;
                    match update {
                        Ok(Some(reference)) => cache.reference = Some(Arc::new(reference)),
                        Ok(None) => {}
                        Err(error) => {
                            tracing::warn!(%error, "fingerprint reference refresh failed")
                        }
                    }
                });
            }
            return Ok(reference);
        }
        if cache
            .checked_at
            .is_some_and(|time| time.elapsed() < REFRESH_RETRY)
        {
            return Err(bank_unavailable());
        }
        cache.checked_at = Some(Instant::now());
        match download_reference(root, None).await {
            Ok(Some(reference)) => {
                let reference = Arc::new(reference);
                cache.reference = Some(reference.clone());
                Ok(reference)
            }
            Ok(None) => Err(bank_unavailable()),
            Err(error) => {
                tracing::warn!(%error, "fingerprint reference unavailable");
                Err(bank_unavailable())
            }
        }
    }

    async fn refresh_if_used(&self, state: &AppState) {
        let used = self.0.lock().await.reference.is_some();
        if used {
            let _ = self.get(state).await;
        }
    }
}

fn bank_unavailable() -> CanonicalError {
    CanonicalError::new(
        ErrorKind::UpstreamUnavailable,
        503,
        "LM 指纹库暂不可用，请稍后重试",
    )
}

async fn bounded_get(client: &reqwest::Client, url: &str, limit: usize) -> Result<Vec<u8>, String> {
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if bytes.len() + chunk.len() > limit {
            return Err("指纹库文件超过大小限制".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn download_reference(
    root: PathBuf,
    current: Option<&Reference>,
) -> Result<Option<Reference>, String> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(45))
        .build()
        .map_err(|error| error.to_string())?;
    let raw = bounded_get(&client, &format!("{SOURCE}bundle.json"), MANIFEST_LIMIT).await?;
    let manifest: Manifest = serde_json::from_slice(&raw).map_err(|error| error.to_string())?;
    let file = manifest.detector()?;
    if current.is_some_and(|old| old.version() == file.sha256 || old.built_at() > manifest.built_at)
    {
        return Ok(None);
    }
    let mut compressed = Vec::with_capacity(file.bytes);
    for part in &file.parts {
        compressed.extend(
            bounded_get(
                &client,
                &format!("{SOURCE}chunks/{part}"),
                file.bytes - compressed.len(),
            )
            .await?,
        );
    }
    if compressed.len() != file.bytes {
        return Err("指纹库分片不完整".into());
    }
    let slot = current.map_or(0, |old| 1 - old.slot);
    let expected_hash = file.sha256.clone();
    tokio::task::spawn_blocking(move || {
        let mut bytes = Vec::new();
        zstd::stream::read::Decoder::new(compressed.as_slice())
            .map_err(|error| error.to_string())?
            .take((DETECTOR_LIMIT + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() > DETECTOR_LIMIT || hex::encode(Sha256::digest(&bytes)) != expected_hash {
            return Err("指纹库完整性校验失败".into());
        }
        let path = root.join(slot.to_string());
        std::fs::create_dir_all(&path).map_err(|error| error.to_string())?;
        std::fs::write(path.join(DETECTOR), bytes).map_err(|error| error.to_string())?;
        std::fs::write(path.join("unified_bank.json"), raw).map_err(|error| error.to_string())?;
        Reference::read(&root, slot).map(Some)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Settings {
    pub model: String,
    pub reference_model: String,
    pub protocol: Protocol,
    pub interval_minutes: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct Monitor {
    pub settings: Settings,
    pub revision: Uuid,
    pub next_at: DateTime<Utc>,
    pub last: Option<Review>,
    pub paused_model: Option<String>,
    pub mismatch_streak: u8,
}

impl Monitor {
    pub fn new(settings: Settings) -> Self {
        let revision = Uuid::now_v7();
        let seconds =
            i64::from(settings.interval_minutes) * 60 + i64::from(revision.as_bytes()[15] % 60);
        Self {
            settings,
            revision,
            next_at: Utc::now() + chrono::Duration::seconds(seconds),
            last: None,
            paused_model: None,
            mismatch_streak: 0,
        }
    }

    fn record(&mut self, review: Review, model: &str) {
        match review.verdict {
            Verdict::Match => {
                self.mismatch_streak = 0;
                if self.paused_model.as_deref() == Some(model) {
                    self.paused_model = None;
                }
            }
            Verdict::Mismatch => {
                let repeated = self.last.as_ref().is_some_and(|previous| {
                    previous.verdict == Verdict::Mismatch
                        && previous.reference_version == review.reference_version
                        && previous.tested_model == review.tested_model
                        && previous.candidates.first().map(|top| &top.model)
                            == review.candidates.first().map(|top| &top.model)
                });
                self.mismatch_streak = if repeated {
                    self.mismatch_streak.saturating_add(1)
                } else {
                    1
                };
                if self.mismatch_streak >= 2 {
                    self.paused_model = Some(model.to_owned());
                }
            }
            Verdict::Inconclusive => self.mismatch_streak = 0,
        }
        self.last = Some(review);
        self.next_at =
            Utc::now() + chrono::Duration::minutes(i64::from(self.settings.interval_minutes));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Verdict {
    Match,
    Mismatch,
    Inconclusive,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct Review {
    pub verdict: Verdict,
    pub reason: String,
    pub valid_samples: usize,
    pub candidates: Vec<lmfpd::AnalysisResult>,
    pub reference_built_at: Option<DateTime<Utc>>,
    pub reference_version: Option<String>,
    pub tested_model: Option<String>,
    pub tested_at: DateTime<Utc>,
}

impl Review {
    fn insufficient(reason: &str) -> Self {
        Self {
            verdict: Verdict::Inconclusive,
            reason: reason.into(),
            valid_samples: 0,
            candidates: vec![],
            reference_built_at: None,
            reference_version: None,
            tested_model: None,
            tested_at: Utc::now(),
        }
    }
}

pub(crate) async fn score(
    reference: Arc<Reference>,
    expected: String,
    outputs: Vec<lmfpd::Output>,
) -> Review {
    tokio::task::spawn_blocking(move || {
        let mut review = Review::insufficient("样本分析失败，暂无法确认");
        review.reference_built_at = Some(reference.built_at());
        review.reference_version = Some(reference.version().to_owned());
        if !reference.has_model(&expected) {
            review.reason = "当前指纹库未收录预期模型".into();
            return review;
        }
        let Ok(result) = reference.detector.analyze(&outputs, false) else {
            return review;
        };
        review.valid_samples = result.used_outputs;
        review.candidates = result.results.iter().take(3).cloned().collect();
        if result.decision == lmfpd::Decision::Partial {
            review.reason = "已根据有效样本列出候选排名。补齐 3 份样本后可计算概率并判断是否匹配。".into();
            return review;
        }
        if result.decision == lmfpd::Decision::NotModel {
            review.reason = "数字序列与指纹库中的模型回复特征差异较大，暂无法确认".into();
            return review;
        }
        if result.used_outputs < 3 {
            review.reason = "有效样本不足，请检查回复是否按题目要求输出了足够的数字".into();
            return review;
        }
        if result.decision != lmfpd::Decision::Scored
            || result.probability_status != lmfpd::ProbabilityStatus::ReferenceCalibrated {
            review.reason = "未获得已校准的指纹结果，暂无法确认".into();
            return review;
        }
        let (Some(top), Some(second)) = (result.results.first(), result.results.get(1)) else {
            review.reason = "可比对的候选模型不足，暂无法确认".into();
            return review;
        };
        let probability = top.probability.unwrap_or_default();
        let gap = probability - second.probability.unwrap_or_default();
        let expected_candidate = result
            .results
            .iter()
            .find(|candidate| candidate.model == expected);
        let same_family =
            expected_candidate.is_some_and(|candidate| candidate.family == top.family);
        let astra_neighbors = matches!(
            (top.model.as_str(), expected.as_str()),
            ("gpt-6.2-astra", "gpt-6.3-astra") | ("gpt-6.3-astra", "gpt-6.2-astra")
        );
        if (astra_neighbors && second.model == expected)
            || probability < if same_family { 0.98 } else { 0.95 }
            || gap < 0.45
        {
            review.reason = "候选指纹接近，暂无法确认".into();
            return review;
        }
        let agrees = outputs
            .iter()
            .filter(|output| {
                reference
                    .detector
                    .analyze(std::slice::from_ref(output), false)
                    .ok()
                    .and_then(|sample| {
                        sample
                            .results
                            .first()
                            .map(|candidate| candidate.model == top.model)
                    })
                    .unwrap_or(false)
            })
            .count();
        if agrees < 2 {
            review.reason = "不同样本的排序不一致，暂无法确认".into();
            return review;
        }
        (review.verdict, review.reason) = if top.model == expected {
            (Verdict::Match, "与预期指纹一致".into())
        } else {
            (Verdict::Mismatch, "有效样本明确指向另一个模型".into())
        };
        review
    })
    .await
    .unwrap_or_else(|_| Review::insufficient("指纹分析未完成"))
}

pub(crate) fn challenges() -> Result<Vec<lmfpd::Challenge>, CanonicalError> {
    lmfpd::generate_challenges(3).map_err(|_| CanonicalError::bad_request("暂时无法生成指纹样本"))
}

pub(crate) fn valid_outputs(outputs: &[lmfpd::Output]) -> bool {
    (1..=3).contains(&outputs.len())
        && outputs.iter().all(|sample| {
            sample.text.len() <= SAMPLE_LIMIT && valid_sample_count(sample.expected_count)
        })
}

pub(crate) fn valid_sample_count(count: u64) -> bool {
    (292..=332).contains(&count)
}

pub(crate) fn valid_settings(settings: &Settings) -> bool {
    (30..=1440).contains(&settings.interval_minutes)
        && [settings.model.as_str(), settings.reference_model.as_str()]
            .into_iter()
            .all(|value| {
                !value.is_empty()
                    && value.trim() == value
                    && value.len() <= 256
                    && !value.contains('*')
            })
        && matches!(
            settings.protocol,
            Protocol::OpenAiChat
                | Protocol::OpenAiResponses
                | Protocol::AnthropicMessages
                | Protocol::GeminiGenAi
        )
}

pub(crate) fn spawn(state: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(15));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if state.is_shutting_down() { break; }
            state.fingerprint_bank.refresh_if_used(&state).await;
            let due = {
                let records = state.records.read().await;
                records
                    .accounts
                    .values()
                    .filter(|account| {
                        account.enabled
                            && account.owner_tenant_id.is_none_or(|owner| {
                                records.tenants.get(&owner).is_some_and(|tenant| {
                                    tenant.active && tenant.allow_self_accounts
                                })
                            })
                    })
                    .filter_map(|account| {
                        account
                            .fingerprint_monitor
                            .as_ref()
                            .map(|monitor| (account, monitor))
                    })
                    .filter(|(_, monitor)| monitor.next_at <= Utc::now())
                    .min_by_key(|(_, monitor)| monitor.next_at)
                    .map(|(account, monitor)| (account.clone(), monitor.clone()))
            };
            let Some((account, monitor)) = due else {
                continue;
            };
            let model = account
                .upstream_model_for_group(None, &monitor.settings.model, false)
                .to_owned();
            let mut review = match state.fingerprint_bank.get(&state).await {
                Ok(reference) if reference.has_model(&monitor.settings.reference_model) => {
                    match challenges() {
                        Ok(challenges) => {
                            match crate::routes::collect_fingerprint_samples(
                                &state,
                                &account,
                                &monitor.settings,
                                &model,
                                challenges,
                            )
                            .await
                            {
                                Ok(outputs) => {
                                    score(
                                        reference,
                                        monitor.settings.reference_model.clone(),
                                        outputs,
                                    )
                                    .await
                                }
                                Err(reason) => Review::insufficient(reason),
                            }
                        }
                        Err(_) => Review::insufficient("未能生成指纹样本"),
                    }
                }
                Ok(_) => Review::insufficient("当前指纹库未收录预期模型"),
                Err(_) => Review::insufficient("指纹库暂不可用"),
            };
            review.tested_model = Some(model.clone());
            let mut records = state.records.write().await;
            let Some(current) = records.accounts.get_mut(&account.id) else {
                continue;
            };
            if !current.enabled
                || current.owner_tenant_id != account.owner_tenant_id
                || current.runtime.endpoint != account.runtime.endpoint
                || current.runtime.proxy != account.runtime.proxy
                || current.upstream_model_for_group(None, &monitor.settings.model, false) != model
            {
                continue;
            }
            let Some(target) = current
                .fingerprint_monitor
                .as_mut()
                .filter(|target| target.revision == monitor.revision)
            else {
                continue;
            };
            target.record(review, &model);
            drop(records);
            state.persist_site_state().await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduled_mismatches_require_two_consistent_rounds_and_only_match_recovers() {
        let mut monitor = Monitor::new(Settings {
            model: "alias".into(),
            reference_model: "gpt-6.3-astra".into(),
            protocol: Protocol::OpenAiResponses,
            interval_minutes: 60,
        });
        let review = |verdict, version: &str, winner: &str| Review {
            verdict,
            reference_version: Some(version.into()),
            tested_model: Some("upstream".into()),
            candidates: vec![lmfpd::AnalysisResult {
                model: winner.into(),
                display_name: winner.into(),
                family: "gpt".into(),
                family_name: "GPT".into(),
                score: 0.0,
                probability: Some(0.99),
            }],
            ..Review::insufficient("test")
        };
        monitor.record(review(Verdict::Mismatch, "1", "other"), "upstream");
        monitor.record(review(Verdict::Mismatch, "2", "other"), "upstream");
        assert_eq!(monitor.mismatch_streak, 1);
        assert!(monitor.paused_model.is_none());
        monitor.record(review(Verdict::Mismatch, "2", "other"), "upstream");
        assert_eq!(monitor.paused_model.as_deref(), Some("upstream"));
        monitor.record(
            review(Verdict::Inconclusive, "2", "gpt-6.2-astra"),
            "upstream",
        );
        assert_eq!(monitor.paused_model.as_deref(), Some("upstream"));
        monitor.record(review(Verdict::Match, "2", "gpt-6.3-astra"), "upstream");
        assert!(monitor.paused_model.is_none());
    }
}
