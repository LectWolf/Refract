use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use uuid::Uuid;

#[derive(Clone, Default)]
pub(crate) struct NodeControl(Option<Arc<LocalControl>>);

struct LocalControl {
    dir: PathBuf,
    state: RwLock<ControlState>,
}

#[derive(Default)]
struct ControlState {
    settings: NodeSettings,
    authority: Option<Authority>,
    resume: Option<ResumeRequest>,
    stopping: bool,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub(crate) struct NodeSettings {
    pub allow_without_standby: bool,
}

/// Written atomically by the local failover supervisor. Only the supervisor
/// can certify exclusive write access or acknowledge a recovery request.
#[derive(Deserialize)]
struct Authority {
    expires_at: DateTime<Utc>,
    origin_local: bool,
    can_write: bool,
    standby_available: bool,
    resumed_request_id: Option<Uuid>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct ResumeRequest {
    id: Uuid,
    expires_at: DateTime<Utc>,
}

#[derive(Serialize)]
pub(crate) struct NodeStatus {
    enabled: bool,
    allow_without_standby: bool,
    paused: bool,
    reason: Option<&'static str>,
    resume_pending: bool,
}

impl ControlState {
    fn status(&self, now: DateTime<Utc>) -> NodeStatus {
        let resume = self.resume.filter(|request| request.expires_at > now);
        let authority = self
            .authority
            .as_ref()
            .filter(|value| value.expires_at > now);
        let resumed = resume.is_some_and(|request| {
            authority.is_some_and(|value| value.resumed_request_id == Some(request.id))
        });
        let reason = match authority {
            None => Some("无法确认当前主站和写入权，本站已暂停接收业务请求"),
            Some(value) if !value.origin_local => Some("主域名当前由其他节点承接，本站已暂停服务"),
            Some(value) if !value.can_write => Some("本站尚未取得写入权，正在等待切换完成"),
            Some(value)
                if !value.standby_available && !self.settings.allow_without_standby && !resumed =>
            {
                Some("备用节点离线，本站未开启无备站运行")
            }
            Some(_) => None,
        };
        NodeStatus {
            enabled: true,
            allow_without_standby: self.settings.allow_without_standby,
            paused: reason.is_some(),
            reason,
            resume_pending: reason.is_some() && resume.is_some(),
        }
    }
}

impl NodeControl {
    pub(crate) fn new(dir: Option<&Path>) -> Self {
        Self(dir.map(|dir| {
            Arc::new(LocalControl {
                dir: dir.to_path_buf(),
                state: RwLock::new(ControlState {
                    settings: read_json(&dir.join("settings.json")).unwrap_or_default(),
                    authority: read_json(&dir.join("authority.json")),
                    resume: read_json(&dir.join("resume-request.json")),
                    stopping: false,
                }),
            })
        }))
    }

    pub(crate) fn spawn_refresh(&self) {
        let Some(control) = self.0.clone() else {
            return;
        };
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));
            loop {
                interval.tick().await;
                let path = control.dir.join("authority.json");
                let authority = tokio::task::spawn_blocking(move || read_json(&path))
                    .await
                    .ok()
                    .flatten();
                control.state.write().expect("node control lock").authority = authority;
            }
        });
    }

    pub(crate) fn status(&self) -> NodeStatus {
        self.0.as_ref().map_or(
            NodeStatus {
                enabled: false,
                allow_without_standby: false,
                paused: false,
                reason: None,
                resume_pending: false,
            },
            |control| {
                control
                    .state
                    .read()
                    .expect("node control lock")
                    .status(Utc::now())
            },
        )
    }

    pub(crate) fn begin_shutdown(&self) {
        if let Some(control) = self.0.as_ref() {
            control.state.write().expect("node control lock").stopping = true;
        }
    }

    pub(crate) fn draining(&self) -> bool {
        self.0.as_ref().is_some_and(|control| {
            let state = control.state.read().expect("node control lock");
            state.stopping
        })
    }

    pub(crate) fn paused(&self) -> bool {
        self.status().paused
    }

    pub(crate) fn can_persist(&self) -> bool {
        self.0.as_ref().is_none_or(|control| {
            control
                .state
                .read()
                .expect("node control lock")
                .authority
                .as_ref()
                .is_some_and(|value| value.origin_local && value.can_write && value.expires_at > Utc::now())
        })
    }

    pub(crate) fn save_settings(&self, settings: NodeSettings) -> io::Result<()> {
        let control = self.control()?;
        let mut state = control.state.write().expect("node control lock");
        write_json(&control.dir, "settings.json", &settings)?;
        state.settings = settings;
        Ok(())
    }

    pub(crate) fn request_resume(&self) -> io::Result<bool> {
        let control = self.control()?;
        let mut state = control.state.write().expect("node control lock");
        let now = Utc::now();
        let status = state.status(now);
        if !status.paused || status.resume_pending {
            return Ok(status.resume_pending);
        }
        let request = ResumeRequest {
            id: Uuid::now_v7(),
            expires_at: now + TimeDelta::minutes(5),
        };
        write_json(&control.dir, "resume-request.json", &request)?;
        state.resume = Some(request);
        Ok(true)
    }

    fn control(&self) -> io::Result<&LocalControl> {
        self.0
            .as_deref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "node control is disabled"))
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn write_json(dir: &Path, name: &str, value: &impl Serialize) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let temporary = dir.join(format!(".{name}.tmp"));
    fs::write(&temporary, serde_json::to_vec(value)?)?;
    fs::rename(temporary, dir.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_still_requires_local_origin_and_exclusive_write_access() {
        let now = Utc::now();
        let mut state = ControlState {
            authority: Some(Authority {
                expires_at: now + TimeDelta::seconds(30),
                origin_local: true,
                can_write: true,
                standby_available: false,
                resumed_request_id: None,
            }),
            ..Default::default()
        };
        assert!(state.status(now).paused);
        let request = ResumeRequest { id: Uuid::now_v7(), expires_at: now + TimeDelta::seconds(2) };
        state.resume = Some(request);
        state.authority.as_mut().unwrap().resumed_request_id = Some(request.id);
        assert!(!state.status(now).paused);
        assert!(state.status(now + TimeDelta::seconds(3)).paused);
        state.settings.allow_without_standby = true;
        assert!(!state.status(now).paused);
        state.authority.as_mut().unwrap().origin_local = false;
        assert!(state.status(now).paused);
        state.authority.as_mut().unwrap().origin_local = true;
        state.authority.as_mut().unwrap().can_write = false;
        assert!(state.status(now).paused);
        assert!(state.status(now + TimeDelta::seconds(31)).paused);
    }
}
