use std::{
    collections::{HashMap, VecDeque},
    io::ErrorKind,
    num::NonZeroU32,
    os::unix::net::SocketAddr,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::{
    net::UnixStream,
    time::{Instant, timeout_at},
};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidSettings,
    Denied,
    InvalidRequest,
    RateLimited,
    Unavailable,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Settings {
    schema_version: u32,
    #[serde(default)]
    integrations: Vec<Integration>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Integration {
    id: String,
    local_socket: PathBuf,
    #[serde(default)]
    allowed_project_ids: Vec<String>,
    #[serde(default)]
    allowed_operations: Vec<Operation>,
    requests_per_minute: NonZeroU32,
    #[serde(skip)]
    deliveries: VecDeque<Instant>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Operation {
    ReportProgress,
    ReportResult,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
enum Request {
    ReportProgress { message: String },
    ReportResult { success: bool },
}

impl Operation {
    fn parse(self, body: &[u8]) -> Result<Request, Error> {
        let limit = match self {
            Self::ReportProgress => 4096,
            Self::ReportResult => 128,
        };
        if body.len() > limit {
            return Err(Error::InvalidRequest);
        }
        let request = serde_json::from_slice(body).map_err(|_| Error::InvalidRequest)?;
        match (self, &request) {
            (Self::ReportProgress, Request::ReportProgress { message })
                if !message.trim().is_empty() && message.chars().count() <= 400 =>
            {
                Ok(request)
            }
            (Self::ReportResult, Request::ReportResult { .. }) => Ok(request),
            _ => Err(Error::InvalidRequest),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Allocation {
    allocation_id: String,
    project_id: String,
    caller: String,
}

pub struct Grant {
    owner: Arc<Allocation>,
    integration: String,
    operation: Operation,
    expires: Instant,
}

pub struct Router {
    integrations: HashMap<String, Integration>,
    owners: HashMap<String, Arc<Allocation>>,
}

impl Router {
    pub fn from_json(json: &[u8]) -> Result<Self, Error> {
        let shape: serde_json::Value =
            serde_json::from_slice(json).map_err(|_| Error::InvalidSettings)?;
        if !shape.is_object()
            || shape
                .get("integrations")
                .and_then(|v| v.as_array())
                .is_some_and(|entries| entries.iter().any(|entry| !entry.is_object()))
        {
            return Err(Error::InvalidSettings);
        }
        let settings: Settings =
            serde_json::from_slice(json).map_err(|_| Error::InvalidSettings)?;
        if settings.schema_version != 1 {
            return Err(Error::InvalidSettings);
        }
        let mut integrations = HashMap::new();
        for entry in settings.integrations {
            if entry.id.trim().is_empty()
                || !entry.local_socket.is_absolute()
                || SocketAddr::from_pathname(&entry.local_socket).is_err()
                || entry
                    .local_socket
                    .as_os_str()
                    .as_encoded_bytes()
                    .contains(&0)
                || entry
                    .allowed_project_ids
                    .iter()
                    .any(|id| id.trim().is_empty())
                || integrations.insert(entry.id.clone(), entry).is_some()
            {
                return Err(Error::InvalidSettings);
            }
        }
        Ok(Self {
            integrations,
            owners: HashMap::new(),
        })
    }

    pub fn rotate(
        &mut self,
        allocation_id: &str,
        project_id: &str,
        caller: &str,
    ) -> Result<(), Error> {
        if [allocation_id, project_id, caller]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            return Err(Error::Denied);
        }
        self.owners.insert(
            allocation_id.into(),
            Arc::new(Allocation {
                allocation_id: allocation_id.into(),
                project_id: project_id.into(),
                caller: caller.into(),
            }),
        );
        Ok(())
    }

    pub fn revoke(&mut self, allocation_id: &str) {
        self.owners.remove(allocation_id);
    }

    pub fn grant(
        &self,
        allocation_id: &str,
        integration: &str,
        operation: Operation,
        ttl: Duration,
    ) -> Result<Grant, Error> {
        let owner = self.owners.get(allocation_id).ok_or(Error::Denied)?;
        let route = self.integrations.get(integration).ok_or(Error::Denied)?;
        if !route.allowed_project_ids.contains(&owner.project_id)
            || !route.allowed_operations.contains(&operation)
            || ttl.is_zero()
            || ttl > Duration::from_secs(3600)
        {
            return Err(Error::Denied);
        }
        Ok(Grant {
            owner: owner.clone(),
            integration: integration.into(),
            operation,
            expires: Instant::now() + ttl,
        })
    }

    pub async fn forward(&mut self, caller: &str, grant: &Grant, body: &[u8]) -> Result<(), Error> {
        let owner = self
            .owners
            .get(&grant.owner.allocation_id)
            .ok_or(Error::Denied)?;
        if !Arc::ptr_eq(owner, &grant.owner)
            || owner.caller != caller
            || Instant::now() >= grant.expires
        {
            return Err(Error::Denied);
        }
        let request = grant.operation.parse(body)?;
        let route = self
            .integrations
            .get_mut(&grant.integration)
            .ok_or(Error::Denied)?;
        while route
            .deliveries
            .front()
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(60))
        {
            route.deliveries.pop_front();
        }
        if route.deliveries.len() >= route.requests_per_minute.get() as usize {
            return Err(Error::RateLimited);
        }

        let mut frame = serde_json::to_vec(&serde_json::json!({
            "integrationId": route.id,
            "context": **owner,
            "request": request,
        }))
        .map_err(|_| Error::InvalidRequest)?;
        frame.push(b'\n');
        let deadline = (Instant::now() + Duration::from_secs(2)).min(grant.expires);
        let delivery = timeout_at(deadline, async {
            let socket = UnixStream::connect(&route.local_socket).await?;
            let mut remaining = frame.as_slice();
            while !remaining.is_empty() {
                socket.writable().await?;
                if Instant::now() >= deadline {
                    return Err(ErrorKind::TimedOut.into());
                }
                match socket.try_write(remaining) {
                    Ok(0) => return Err(ErrorKind::WriteZero.into()),
                    Ok(n) => remaining = &remaining[n..],
                    Err(e) if e.kind() == ErrorKind::WouldBlock => continue,
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        })
        .await;
        match delivery {
            Ok(Ok(())) => {}
            _ if Instant::now() >= grant.expires => return Err(Error::Denied),
            _ => return Err(Error::Unavailable),
        }
        route.deliveries.push_back(Instant::now());
        Ok(())
    }
}
