//! AWS credentials: where an agent's AWS calls get their identity, and
//! short-lived STS sessions scoped to each agent's capabilities.
//!
//! An agent's identity is, in order: the profile its agent.md names
//! (`aws.profile`), the long-term key in the OS keychain, or the sign-in
//! profile in Settings → Cloud credentials (`AWS_PROFILE`, else the SDK's
//! default chain). Long-term keys are narrowed to the agent's grants with
//! GetFederationToken. Temporary keys (SSO, assume-role,
//! credential_process) can't be narrowed without a role to assume, so they
//! serve only the host's `/aws` proxy, which checks every call against the
//! grants, and never enter a container.
//!
//! Secrets never appear in logs, errors, or `Debug` output.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::BoxFuture;
use sha2::{Digest, Sha256};

use crate::services::secrets::Secrets;

pub const ACCESS_KEY_ENTRY: &str = "nandi.aws.access_key";
pub const SECRET_KEY_ENTRY: &str = "nandi.aws.secret_key";
pub const REGION_ENTRY: &str = "nandi.aws.region";
pub const DEFAULT_REGION: &str = "us-east-1";

/// STS sessions are reused until this long before they expire
const REFRESH_MARGIN: Duration = Duration::from_secs(60);
/// How long temporary sign-in keys without an expiry are reused
const SIGN_IN_REUSE: Duration = Duration::from_secs(15 * 60);
/// GetFederationToken's allowed range
const MIN_DURATION_SECS: u32 = 900;
const MAX_DURATION_SECS: u32 = 129_600;
/// AssumeRole with chained credentials (SSO, assume-role): one hour
const MAX_ASSUME_ROLE_SECS: u32 = 3600;

#[derive(Clone, PartialEq)]
pub struct AwsCredentials {
    pub access_key: String,
    pub secret_key: String,
    pub region: String,
}

impl fmt::Debug for AwsCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AwsCredentials")
            .field("access_key", &redact(&self.access_key))
            .field("secret_key", &"<redacted>")
            .field("region", &self.region)
            .finish()
    }
}

/// Temporary credentials from STS.
#[derive(Clone, PartialEq)]
pub struct StsCredentials {
    pub access_key: String,
    pub secret_key: String,
    pub session_token: String,
    pub expires_at: SystemTime,
}

impl fmt::Debug for StsCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StsCredentials")
            .field("access_key", &redact(&self.access_key))
            .field("secret_key", &"<redacted>")
            .field("session_token", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

impl StsCredentials {
    /// Whether more than `min_remaining` is left at `now`
    fn is_fresh(&self, now: SystemTime, min_remaining: Duration) -> bool {
        self.expires_at
            .checked_sub(min_remaining)
            .is_some_and(|refresh_at| now < refresh_at)
    }
}

/// Keys from an AWS profile or the environment, as the SDK resolved them.
#[derive(Clone, PartialEq)]
pub struct SignInKeys {
    pub access_key: String,
    pub secret_key: String,
    /// Set for temporary keys (SSO, assume-role, credential_process)
    pub session_token: Option<String>,
    pub expires_at: Option<SystemTime>,
    pub region: String,
}

impl fmt::Debug for SignInKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignInKeys")
            .field("access_key", &redact(&self.access_key))
            .field("secret_key", &"<redacted>")
            .field(
                "session_token",
                &self.session_token.as_ref().map(|_| "<redacted>"),
            )
            .field("expires_at", &self.expires_at)
            .field("region", &self.region)
            .finish()
    }
}

/// Why an agent's AWS keys couldn't be resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AwsKeysError {
    /// The sign-in needs a new login. Shown as [`EXPIRED_MESSAGE`], never
    /// as AWS's own text.
    Expired,
    /// Temporary keys and no role to assume ([`NEEDS_ROLE_MESSAGE`])
    NeedsRole,
    Other(String),
}

/// The one message for an expired AWS sign-in
pub const EXPIRED_MESSAGE: &str =
    "Your AWS sign-in expired. Log in again in Nandi (Settings → Cloud credentials)";

/// What to do when a sign-in gives temporary keys and no role is named
pub const NEEDS_ROLE_MESSAGE: &str = "This sign-in gives temporary keys. Pick a role agents can assume (your AWS admin can create one that trusts your sign-in role).";

impl fmt::Display for AwsKeysError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Expired => f.write_str(EXPIRED_MESSAGE),
            Self::NeedsRole => f.write_str(NEEDS_ROLE_MESSAGE),
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl From<String> for AwsKeysError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

/// Resolves a profile's keys; `None`: the sign-in profile in Settings.
pub type SignInFn = Arc<
    dyn Fn(Option<String>) -> BoxFuture<'static, Result<SignInKeys, AwsKeysError>> + Send + Sync,
>;

/// Whose keys an agent's AWS calls start from, and the role they assume.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AwsIdentity {
    /// `None`: the keychain key, else the sign-in profile
    pub profile: Option<String>,
    /// A role ARN to assume with the sign-in's keys (`aws.role`)
    pub role: Option<String>,
}

impl AwsIdentity {
    fn cache_source(&self) -> String {
        let profile = self
            .profile
            .as_deref()
            .map_or_else(|| "default".to_string(), |p| format!("profile:{p}"));
        match &self.role {
            Some(role) => format!("{profile}|role:{role}"),
            None => profile,
        }
    }
}

/// How the source keys become a session scoped to the agent's grants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Issue {
    /// Long-term keys: STS GetFederationToken
    Federate,
    /// Temporary keys: STS AssumeRole with a session policy
    AssumeRole { role: String },
}

/// What an AssumeRole issuer gets.
#[derive(Clone)]
pub struct AssumeRoleRequest {
    pub source: SignInKeys,
    pub role: String,
    pub session_name: String,
    /// The session policy: the session gets role permissions intersected
    /// with it
    pub policy: String,
    pub duration_secs: u32,
}

impl fmt::Debug for AssumeRoleRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AssumeRoleRequest")
            .field("source", &self.source)
            .field("role", &self.role)
            .field("session_name", &self.session_name)
            .field("duration_secs", &self.duration_secs)
            .finish_non_exhaustive()
    }
}

/// Assumes a role with the sign-in's keys.
pub type AssumeRoleFn = Arc<
    dyn Fn(AssumeRoleRequest) -> BoxFuture<'static, Result<StsCredentials, String>> + Send + Sync,
>;

/// An agent's AWS session and the region its calls go to.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentSession {
    pub credentials: StsCredentials,
    pub region: String,
}

/// `AKIA…WXYZ`: enough to recognize a key, not to use it.
pub fn redact(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 8 {
        return "…".to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

/// Stores the long-term key. Empty `access_key` and `secret_key` remove it.
pub fn set_aws_credentials(
    secrets: &Secrets,
    access_key: &str,
    secret_key: &str,
) -> Result<(), String> {
    let (access_key, secret_key) = (access_key.trim(), secret_key.trim());
    if access_key.is_empty() && secret_key.is_empty() {
        secrets.delete(ACCESS_KEY_ENTRY)?;
        return secrets.delete(SECRET_KEY_ENTRY);
    }
    if access_key.is_empty() || secret_key.is_empty() {
        return Err("Both the access key ID and the secret access key are required".to_string());
    }
    if !access_key.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("The access key ID should contain only letters and digits".to_string());
    }
    secrets.set(ACCESS_KEY_ENTRY, access_key)?;
    secrets.set(SECRET_KEY_ENTRY, secret_key)
}

pub fn set_aws_region(secrets: &Secrets, region: &str) -> Result<(), String> {
    let region = region.trim();
    let valid = !region.is_empty()
        && region.len() <= 32
        && region
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !valid {
        return Err(format!("'{region}' is not a valid AWS region"));
    }
    secrets.set(REGION_ENTRY, region)
}

pub fn get_aws_region(secrets: &Secrets) -> Result<String, String> {
    Ok(secrets
        .get(REGION_ENTRY)?
        .unwrap_or_else(|| DEFAULT_REGION.to_string()))
}

/// The configured long-term key, if both halves are present.
pub fn get_aws_credentials(secrets: &Secrets) -> Result<Option<AwsCredentials>, String> {
    let (Some(access_key), Some(secret_key)) = (
        secrets.get(ACCESS_KEY_ENTRY)?,
        secrets.get(SECRET_KEY_ENTRY)?,
    ) else {
        return Ok(None);
    };
    Ok(Some(AwsCredentials {
        access_key,
        secret_key,
        region: get_aws_region(secrets)?,
    }))
}

/// Exchanges the long-term key for a scoped session:
/// `(credentials, session name, policy, duration)`.
pub type IssueFn = Arc<
    dyn Fn(
            AwsCredentials,
            String,
            String,
            u32,
        ) -> BoxFuture<'static, Result<StsCredentials, String>>
        + Send
        + Sync,
>;

/// `(agent_id, policy_hash, source)`: a session never outlives a change
/// of the agent's grants, profile or role
type SessionKey = (String, String, String);

/// Source keys and when to resolve them again
type SourceEntry = (SignInKeys, SystemTime);

/// Issues and caches agents' AWS sessions.
///
/// Two steps: [`source_keys`](Self::source_keys) resolves the host's keys
/// (the company's sign-in tool, cached so a browser login runs once, not
/// once per agent), and [`issue`](Self::issue) turns them into a session
/// scoped to the agent's grants.
pub struct CredentialsManager {
    secrets: Secrets,
    cache: Mutex<HashMap<SessionKey, AgentSession>>,
    sources: Mutex<HashMap<String, SourceEntry>>,
    /// Held while the sign-in runs, so concurrent callers share one run
    resolving: tokio::sync::Mutex<()>,
    issue: IssueFn,
    assume: AssumeRoleFn,
    /// Set once AWS sign-in is available (after start-up)
    sign_in: OnceLock<SignInFn>,
}

impl CredentialsManager {
    pub fn new(secrets: Secrets) -> Self {
        Self::with_issuers(
            secrets,
            Arc::new(|creds, name, policy, duration| {
                Box::pin(get_federation_token(creds, name, policy, duration))
            }),
            Arc::new(|request| Box::pin(assume_role(request))),
        )
    }

    /// Tests: a fake federation issuer; assuming a role is refused, so no
    /// test reaches AWS by accident.
    #[cfg(test)]
    pub fn with_issuer(secrets: Secrets, issue: IssueFn) -> Self {
        Self::with_issuers(
            secrets,
            issue,
            Arc::new(|_| Box::pin(async { Err("No AssumeRole issuer in this test".to_string()) })),
        )
    }

    pub fn with_issuers(secrets: Secrets, issue: IssueFn, assume: AssumeRoleFn) -> Self {
        Self {
            secrets,
            cache: Mutex::default(),
            sources: Mutex::default(),
            resolving: tokio::sync::Mutex::new(()),
            issue,
            assume,
            sign_in: OnceLock::new(),
        }
    }

    /// Where profile and sign-in keys come from. Only the first call counts.
    pub fn set_sign_in(&self, sign_in: SignInFn) {
        let _ = self.sign_in.set(sign_in);
    }

    pub fn secrets(&self) -> &Secrets {
        &self.secrets
    }

    /// A session for `agent_id`'s AWS calls as `identity`, limited to
    /// `session_policy`. Reused until 60s before it expires.
    ///
    /// Long-term keys go through STS GetFederationToken, which needs no
    /// role to assume. Temporary keys (SSO, assume-role, credential_process)
    /// can only be narrowed by assuming a role with the policy, so without
    /// `identity.role` they are refused: nothing would limit them.
    pub async fn session(
        &self,
        agent_id: &str,
        identity: &AwsIdentity,
        session_policy: &str,
        duration_secs: u32,
    ) -> Result<AgentSession, String> {
        self.session_for(
            agent_id,
            identity,
            session_policy,
            duration_secs,
            REFRESH_MARGIN,
        )
        .await
        .map_err(|e| e.to_string())
    }

    /// [`session`](Self::session) with a cached session reused only while
    /// more than `min_remaining` is left on it, and the reason a session
    /// can't be had as a type: a caller that fetches keys for a container
    /// answers an expired sign-in differently from a missing role.
    pub async fn session_for(
        &self,
        agent_id: &str,
        identity: &AwsIdentity,
        session_policy: &str,
        duration_secs: u32,
        min_remaining: Duration,
    ) -> Result<AgentSession, AwsKeysError> {
        let key = (
            agent_id.to_string(),
            policy_hash(session_policy),
            identity.cache_source(),
        );
        if let Some(cached) = self
            .lock()
            .get(&key)
            .filter(|s| s.credentials.is_fresh(SystemTime::now(), min_remaining))
        {
            return Ok(cached.clone());
        }

        let source = self.source_keys(identity.profile.as_deref()).await?;
        let how = match (&identity.role, &source.session_token) {
            (Some(role), _) => Issue::AssumeRole { role: role.clone() },
            (None, None) => Issue::Federate,
            (None, Some(_)) => return Err(AwsKeysError::NeedsRole),
        };
        let session = self
            .issue(agent_id, source, &how, session_policy, duration_secs)
            .await?;
        self.lock().insert(key, session.clone());
        Ok(session)
    }

    /// The host's own keys for `profile` (`None`: the keychain key, else the
    /// sign-in profile). Sign-in results are reused until 60s before they
    /// expire (15 minutes when they carry no expiry), so the company's
    /// tool runs once per host session, not once per agent.
    pub async fn source_keys(&self, profile: Option<&str>) -> Result<SignInKeys, AwsKeysError> {
        if profile.is_none() {
            if let Some(long_term) = get_aws_credentials(&self.secrets)? {
                return Ok(SignInKeys {
                    access_key: long_term.access_key,
                    secret_key: long_term.secret_key,
                    session_token: None,
                    expires_at: None,
                    region: long_term.region,
                });
            }
        }
        // Not `default`: no profile means the environment's (`AWS_PROFILE`,
        // else the SDK's chain), which a profile named `default` isn't
        let cache_key = profile.map_or_else(
            || "environment".to_string(),
            |profile| format!("profile:{profile}"),
        );
        let fresh = |sources: &HashMap<String, SourceEntry>| {
            sources
                .get(&cache_key)
                .filter(|(_, until)| SystemTime::now() < *until)
                .map(|(keys, _)| keys.clone())
        };
        if let Some(keys) = fresh(&self.lock_sources()) {
            return Ok(keys);
        }
        let _one_at_a_time = self.resolving.lock().await;
        if let Some(keys) = fresh(&self.lock_sources()) {
            return Ok(keys);
        }
        let keys = self.sign_in(profile).await?;
        let now = SystemTime::now();
        let until = match keys.expires_at {
            Some(expires) => expires.checked_sub(REFRESH_MARGIN).unwrap_or(now),
            None => now + SIGN_IN_REUSE,
        };
        self.lock_sources().insert(cache_key, (keys.clone(), until));
        Ok(keys)
    }

    /// Turns `source` into a session scoped to `session_policy`.
    pub async fn issue(
        &self,
        agent_id: &str,
        source: SignInKeys,
        how: &Issue,
        session_policy: &str,
        duration_secs: u32,
    ) -> Result<AgentSession, AwsKeysError> {
        let region = source.region.clone();
        let issued = match how {
            Issue::Federate => {
                let long_term = AwsCredentials {
                    access_key: source.access_key,
                    secret_key: source.secret_key,
                    region: source.region,
                };
                let duration = duration_secs.clamp(MIN_DURATION_SECS, MAX_DURATION_SECS);
                (self.issue)(
                    long_term,
                    session_name(agent_id),
                    session_policy.to_string(),
                    duration,
                )
                .await
            }
            Issue::AssumeRole { role } => {
                // Role chaining caps a session at an hour
                let duration = duration_secs.clamp(MIN_DURATION_SECS, MAX_ASSUME_ROLE_SECS);
                (self.assume)(AssumeRoleRequest {
                    source,
                    role: role.clone(),
                    session_name: session_name(agent_id),
                    policy: session_policy.to_string(),
                    duration_secs: duration,
                })
                .await
            }
        };
        let credentials = issued.map_err(|e| self.explain_issue_error(e))?;
        log::info!(
            "Issued AWS session {} for agent '{agent_id}'",
            redact(&credentials.access_key)
        );
        Ok(AgentSession {
            credentials,
            region,
        })
    }

    /// AWS's own words for an expired sign-in never reach the person.
    fn explain_issue_error(&self, error: String) -> AwsKeysError {
        if error.contains("ExpiredToken") {
            // The cached source is what expired: resolve it again
            self.lock_sources().clear();
            return AwsKeysError::Expired;
        }
        AwsKeysError::Other(error)
    }

    async fn sign_in(&self, profile: Option<&str>) -> Result<SignInKeys, AwsKeysError> {
        const NOT_CONFIGURED: &str = "AWS credentials are not configured. Add an access key or sign in under Settings → Cloud credentials";
        let sign_in = self
            .sign_in
            .get()
            .ok_or_else(|| AwsKeysError::Other(NOT_CONFIGURED.to_string()))?;
        sign_in(profile.map(str::to_string))
            .await
            .map_err(|e| match (profile, e) {
                (None, AwsKeysError::Other(e)) => {
                    AwsKeysError::Other(format!("{NOT_CONFIGURED} ({e})"))
                }
                (_, e) => e,
            })
    }

    /// Unexpired cached sessions.
    pub fn active_sessions(&self) -> usize {
        let now = SystemTime::now();
        self.lock()
            .values()
            .filter(|s| s.credentials.is_fresh(now, REFRESH_MARGIN))
            .count()
    }

    /// Drops every cached session and source key (e.g. after the key
    /// changes or a new login).
    pub fn clear_sessions(&self) {
        self.lock().clear();
        self.lock_sources().clear();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SessionKey, AgentSession>> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock_sources(&self) -> std::sync::MutexGuard<'_, HashMap<String, SourceEntry>> {
        self.sources.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn policy_hash(policy: &str) -> String {
    Sha256::digest(policy.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// STS federated user names: 2–32 of `[\w+=,.@-]`.
fn session_name(agent_id: &str) -> String {
    let name: String = format!("nandi-{agent_id}")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "_+=,.@-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .take(32)
        .collect();
    name
}

async fn get_federation_token(
    creds: AwsCredentials,
    name: String,
    policy: String,
    duration_secs: u32,
) -> Result<StsCredentials, String> {
    use aws_sdk_sts::config::{BehaviorVersion, Credentials, Region};
    use aws_sdk_sts::error::DisplayErrorContext;

    let config = aws_sdk_sts::Config::builder()
        .behavior_version(BehaviorVersion::latest())
        .region(Region::new(creds.region))
        .credentials_provider(Credentials::new(
            creds.access_key,
            creds.secret_key,
            None,
            None,
            "nandi-keychain",
        ))
        .build();
    let output = aws_sdk_sts::Client::from_conf(config)
        .get_federation_token()
        .name(name)
        .policy(policy)
        .duration_seconds(duration_secs as i32)
        .send()
        .await
        .map_err(|e| format!("AWS STS request failed: {}", DisplayErrorContext(&e)))?;
    let session = output
        .credentials
        .ok_or("AWS STS returned no credentials")?;
    let expires_at = UNIX_EPOCH
        + Duration::from_secs(u64::try_from(session.expiration.secs()).unwrap_or_default());
    Ok(StsCredentials {
        access_key: session.access_key_id,
        secret_key: session.secret_access_key,
        session_token: session.session_token,
        expires_at,
    })
}

async fn assume_role(request: AssumeRoleRequest) -> Result<StsCredentials, String> {
    use aws_sdk_sts::config::{BehaviorVersion, Credentials, Region};
    use aws_sdk_sts::error::DisplayErrorContext;

    let source = request.source;
    let config = aws_sdk_sts::Config::builder()
        .behavior_version(BehaviorVersion::latest())
        .region(Region::new(source.region))
        .credentials_provider(Credentials::new(
            source.access_key,
            source.secret_key,
            source.session_token,
            source.expires_at,
            "nandi-sign-in",
        ))
        .build();
    let output = aws_sdk_sts::Client::from_conf(config)
        .assume_role()
        .role_arn(request.role)
        .role_session_name(request.session_name)
        .policy(request.policy)
        .duration_seconds(request.duration_secs as i32)
        .send()
        .await
        .map_err(|e| format!("AWS STS request failed: {}", DisplayErrorContext(&e)))?;
    let session = output
        .credentials
        .ok_or("AWS STS returned no credentials")?;
    let expires_at = UNIX_EPOCH
        + Duration::from_secs(u64::try_from(session.expiration.secs()).unwrap_or_default());
    Ok(StsCredentials {
        access_key: session.access_key_id,
        secret_key: session.secret_access_key,
        session_token: session.session_token,
        expires_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn configured() -> Secrets {
        let secrets = Secrets::in_memory();
        set_aws_credentials(&secrets, "AKIAEXAMPLE12345", "s3cr3t").unwrap();
        secrets
    }

    /// Counts issues; sessions last `lifetime`.
    fn counting_manager(
        secrets: Secrets,
        lifetime: Duration,
    ) -> (CredentialsManager, Arc<AtomicU32>) {
        let count = Arc::new(AtomicU32::new(0));
        let counter = count.clone();
        let manager = CredentialsManager::with_issuer(
            secrets,
            Arc::new(move |creds, name, _policy, _duration| {
                let n = counter.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    Ok(StsCredentials {
                        access_key: format!("ASIA{n}{name}"),
                        secret_key: format!("from-{}", creds.access_key),
                        session_token: "token".into(),
                        expires_at: SystemTime::now() + lifetime,
                    })
                })
            }),
        );
        (manager, count)
    }

    #[test]
    fn stores_and_removes_credentials() {
        let secrets = Secrets::in_memory();
        assert!(get_aws_credentials(&secrets).unwrap().is_none());

        set_aws_credentials(&secrets, " AKIAEXAMPLE12345 ", "s3cr3t").unwrap();
        set_aws_region(&secrets, "eu-west-2").unwrap();
        let creds = get_aws_credentials(&secrets).unwrap().unwrap();
        assert_eq!(creds.access_key, "AKIAEXAMPLE12345");
        assert_eq!(creds.region, "eu-west-2");
        assert_eq!(
            secrets.get(SECRET_KEY_ENTRY).unwrap().as_deref(),
            Some("s3cr3t")
        );

        set_aws_credentials(&secrets, "", "").unwrap();
        assert!(get_aws_credentials(&secrets).unwrap().is_none());
    }

    #[test]
    fn validates_input() {
        let secrets = Secrets::in_memory();
        assert!(set_aws_credentials(&secrets, "AKIA", "").is_err());
        assert!(set_aws_credentials(&secrets, "AKIA X", "s").is_err());
        assert!(set_aws_region(&secrets, "Not A Region").is_err());
        assert_eq!(get_aws_region(&secrets).unwrap(), DEFAULT_REGION);
    }

    #[test]
    fn debug_output_redacts_secrets() {
        let creds = StsCredentials {
            access_key: "ASIAEXAMPLE98765".into(),
            secret_key: "very-secret".into(),
            session_token: "session-token".into(),
            expires_at: UNIX_EPOCH,
        };
        let shown = format!("{creds:?}");
        assert!(!shown.contains("very-secret"));
        assert!(!shown.contains("session-token"));
        assert!(!shown.contains("ASIAEXAMPLE98765"));
        assert!(shown.contains("ASIA…8765"));

        let creds = get_aws_credentials(&configured()).unwrap().unwrap();
        assert!(!format!("{creds:?}").contains("s3cr3t"));
    }

    /// A session as the keychain key or the sign-in profile
    async fn proxy_session(
        manager: &CredentialsManager,
        agent_id: &str,
        policy: &str,
    ) -> Result<AgentSession, String> {
        manager
            .session(agent_id, &AwsIdentity::default(), policy, 3600)
            .await
    }

    const ROLE: &str = "arn:aws:iam::123456789012:role/nandi-agents";

    fn as_role(profile: Option<&str>) -> AwsIdentity {
        AwsIdentity {
            profile: profile.map(str::to_string),
            role: Some(ROLE.into()),
        }
    }

    /// Sign-in that resolves `profile` (`None` → `"signed-in"`) to
    /// temporary keys, or to long-term ones for `"static"`; `"expired"`
    /// needs a new login
    fn sign_in() -> SignInFn {
        Arc::new(|profile: Option<String>| {
            Box::pin(async move {
                let name = profile.unwrap_or_else(|| "signed-in".into());
                if name == "missing" {
                    return Err(AwsKeysError::Other(format!(
                        "AWS profile '{name}': not found"
                    )));
                }
                if name == "expired" {
                    return Err(AwsKeysError::Expired);
                }
                Ok(SignInKeys {
                    access_key: format!("KEY-{name}"),
                    secret_key: "profile-secret".into(),
                    session_token: (name != "static").then(|| format!("token-{name}")),
                    expires_at: None,
                    region: "eu-west-1".into(),
                })
            })
        })
    }

    /// Sign-in that counts its runs; its keys last `lifetime`
    fn counting_sign_in(lifetime: Duration) -> (SignInFn, Arc<AtomicU32>) {
        let runs = Arc::new(AtomicU32::new(0));
        let counter = runs.clone();
        let sign_in: SignInFn = Arc::new(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                Ok(SignInKeys {
                    access_key: "ASIASOURCE".into(),
                    secret_key: "source-secret".into(),
                    session_token: Some("source-token".into()),
                    expires_at: Some(SystemTime::now() + lifetime),
                    region: "eu-west-1".into(),
                })
            })
        });
        (sign_in, runs)
    }

    /// Records what the AssumeRole issuer was asked
    type Asked = Arc<Mutex<Vec<AssumeRoleRequest>>>;

    fn assuming_manager(secrets: Secrets) -> (CredentialsManager, Asked, Arc<AtomicU32>) {
        let asked = Asked::default();
        let recorder = asked.clone();
        let federated = Arc::new(AtomicU32::new(0));
        let federations = federated.clone();
        let manager = CredentialsManager::with_issuers(
            secrets,
            Arc::new(move |creds, _name, _policy, _duration| {
                federations.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    Ok(StsCredentials {
                        access_key: "ASIAFEDERATED".into(),
                        secret_key: format!("from-{}", creds.access_key),
                        session_token: "token".into(),
                        expires_at: SystemTime::now() + Duration::from_secs(3600),
                    })
                })
            }),
            Arc::new(move |request| {
                recorder.lock().unwrap().push(request);
                Box::pin(async {
                    Ok(StsCredentials {
                        access_key: "ASIAASSUMED".into(),
                        secret_key: "assumed-secret".into(),
                        session_token: "assumed-token".into(),
                        expires_at: SystemTime::now() + Duration::from_secs(3600),
                    })
                })
            }),
        );
        (manager, asked, federated)
    }

    #[tokio::test]
    async fn caches_per_agent_and_policy() {
        let (manager, count) = counting_manager(configured(), Duration::from_secs(3600));

        let first = proxy_session(&manager, "writer", "{}").await.unwrap();
        let again = proxy_session(&manager, "writer", "{}").await.unwrap();
        assert_eq!(first, again);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert!(first.credentials.secret_key.ends_with("AKIAEXAMPLE12345"));
        assert_eq!(first.region, DEFAULT_REGION);

        proxy_session(&manager, "writer", "{\"x\":1}")
            .await
            .unwrap();
        proxy_session(&manager, "reader", "{}").await.unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 3);
        assert_eq!(manager.active_sessions(), 3);

        manager.clear_sessions();
        proxy_session(&manager, "writer", "{}").await.unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn refreshes_sessions_near_expiry() {
        // Inside the 60s margin, so never reused
        let (manager, count) = counting_manager(configured(), Duration::from_secs(30));
        proxy_session(&manager, "writer", "{}").await.unwrap();
        proxy_session(&manager, "writer", "{}").await.unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert_eq!(manager.active_sessions(), 0);
    }

    #[tokio::test]
    async fn requires_configured_credentials() {
        let (manager, count) = counting_manager(Secrets::in_memory(), Duration::from_secs(3600));
        let err = proxy_session(&manager, "writer", "{}").await.unwrap_err();
        assert!(err.contains("not configured"), "{err}");
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn long_term_keys_still_federate() {
        let (manager, asked, federated) = assuming_manager(Secrets::in_memory());
        manager.set_sign_in(sign_in());

        let session = manager
            .session(
                "writer",
                &AwsIdentity {
                    profile: Some("static".into()),
                    role: None,
                },
                "{}",
                3600,
            )
            .await
            .unwrap();
        assert_eq!(session.credentials.secret_key, "from-KEY-static");
        assert_eq!(session.region, "eu-west-1");
        assert_eq!(federated.load(Ordering::SeqCst), 1);
        assert!(asked.lock().unwrap().is_empty());

        // The keychain key too
        let (manager, asked, federated) = assuming_manager(configured());
        let session = proxy_session(&manager, "writer", "{}").await.unwrap();
        assert!(session.credentials.secret_key.ends_with("AKIAEXAMPLE12345"));
        assert_eq!(federated.load(Ordering::SeqCst), 1);
        assert!(asked.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn temporary_keys_are_scoped_with_assume_role() {
        let (manager, asked, federated) = assuming_manager(Secrets::in_memory());
        manager.set_sign_in(sign_in());
        let policy = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":["ec2:Describe*"],"Resource":["*"]}]}"#;

        let session = manager
            .session("writer", &as_role(None), policy, 3600)
            .await
            .unwrap();
        assert_eq!(session.credentials.access_key, "ASIAASSUMED");
        assert_eq!(session.region, "eu-west-1");
        assert_eq!(federated.load(Ordering::SeqCst), 0);

        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        let request = &asked[0];
        assert_eq!(request.role, ROLE);
        assert_eq!(request.policy, policy, "the exact session policy");
        assert_eq!(request.session_name, "nandi-writer");
        assert_eq!(request.duration_secs, 3600);
        // Assumed with the sign-in's own temporary keys
        assert_eq!(request.source.access_key, "KEY-signed-in");
        assert_eq!(
            request.source.session_token.as_deref(),
            Some("token-signed-in")
        );
        assert!(!format!("{request:?}").contains("token-signed-in"));
    }

    #[tokio::test]
    async fn keys_mode_without_role_and_temporary_source_explains_the_role() {
        let (manager, asked, _) = assuming_manager(Secrets::in_memory());
        manager.set_sign_in(sign_in());
        let err = manager
            .session("writer", &AwsIdentity::default(), "{}", 3600)
            .await
            .unwrap_err();
        assert_eq!(err, NEEDS_ROLE_MESSAGE);
        assert!(err.contains("Pick a role"), "{err}");
        assert!(asked.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn proxy_mode_without_role_and_temporary_source_is_refused() {
        // The same refusal for every caller: the host's `/aws` proxy would
        // otherwise sign with the person's full rights
        let (manager, asked, federated) = assuming_manager(Secrets::in_memory());
        manager.set_sign_in(sign_in());
        let err = manager
            .session(
                "writer",
                &AwsIdentity {
                    profile: Some("work".into()),
                    role: None,
                },
                "{}",
                3600,
            )
            .await
            .unwrap_err();
        assert_eq!(err, NEEDS_ROLE_MESSAGE);
        assert!(asked.lock().unwrap().is_empty());
        assert_eq!(federated.load(Ordering::SeqCst), 0);
        assert_eq!(manager.active_sessions(), 0, "nothing cached");

        // With a role the same sign-in works
        manager
            .session("writer", &as_role(Some("work")), "{}", 3600)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn source_keys_cached_until_60s_before_expiry() {
        let (manager, _, _) = assuming_manager(Secrets::in_memory());
        let (sign_in, runs) = counting_sign_in(Duration::from_secs(3600));
        manager.set_sign_in(sign_in);

        // Many agents and policies, one run of the company's tool
        for agent in ["a", "b", "c"] {
            manager
                .session(
                    agent,
                    &as_role(None),
                    &format!("{{\"for\":\"{agent}\"}}"),
                    3600,
                )
                .await
                .unwrap();
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        manager.source_keys(None).await.unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        // Within 60s of expiry the keys are resolved again every time
        let (manager, _, _) = assuming_manager(Secrets::in_memory());
        let (sign_in, runs) = counting_sign_in(Duration::from_secs(30));
        manager.set_sign_in(sign_in);
        manager.source_keys(None).await.unwrap();
        manager.source_keys(None).await.unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 2);

        // A different profile is a different source
        let (manager, _, _) = assuming_manager(Secrets::in_memory());
        let (sign_in, runs) = counting_sign_in(Duration::from_secs(3600));
        manager.set_sign_in(sign_in);
        manager.source_keys(Some("one")).await.unwrap();
        manager.source_keys(Some("two")).await.unwrap();
        manager.source_keys(Some("one")).await.unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 2);
        manager.clear_sessions();
        manager.source_keys(Some("one")).await.unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_profile_named_default_is_not_the_environment_default() {
        let runs = Arc::new(AtomicU32::new(0));
        let counter = runs.clone();
        let (manager, _, _) = assuming_manager(Secrets::in_memory());
        manager.set_sign_in(Arc::new(move |profile: Option<String>| {
            counter.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                Ok(SignInKeys {
                    access_key: profile.unwrap_or_else(|| "FROM-ENVIRONMENT".into()),
                    secret_key: "s".into(),
                    session_token: Some("t".into()),
                    expires_at: None,
                    region: "eu-west-1".into(),
                })
            })
        }));

        let environment = manager.source_keys(None).await.unwrap();
        let named = manager.source_keys(Some("default")).await.unwrap();
        assert_eq!(environment.access_key, "FROM-ENVIRONMENT");
        assert_eq!(named.access_key, "default");
        assert_eq!(runs.load(Ordering::SeqCst), 2);

        // Each is cached under its own key
        assert_eq!(manager.source_keys(None).await.unwrap(), environment);
        assert_eq!(manager.source_keys(Some("default")).await.unwrap(), named);
        assert_eq!(runs.load(Ordering::SeqCst), 2);

        // And a role is assumed with the right one's keys
        let (manager, asked, _) = assuming_manager(Secrets::in_memory());
        manager.set_sign_in(sign_in());
        manager
            .session("a", &as_role(None), "{}", 3600)
            .await
            .unwrap();
        manager
            .session("b", &as_role(Some("default")), "{}", 3600)
            .await
            .unwrap();
        let asked = asked.lock().unwrap();
        assert_eq!(asked[0].source.access_key, "KEY-signed-in");
        assert_eq!(asked[1].source.access_key, "KEY-default");
    }

    #[tokio::test]
    async fn an_expired_source_reaches_the_caller_as_the_fixed_message() {
        let (manager, asked, _) = assuming_manager(Secrets::in_memory());
        manager.set_sign_in(sign_in());
        let err = manager
            .session("writer", &as_role(Some("expired")), "{}", 3600)
            .await
            .unwrap_err();
        assert_eq!(err, EXPIRED_MESSAGE);
        assert!(asked.lock().unwrap().is_empty());

        // AWS's own ExpiredToken text is replaced the same way
        let manager = CredentialsManager::with_issuers(
            Secrets::in_memory(),
            Arc::new(|_, _, _, _| Box::pin(async { Err("unused".to_string()) })),
            Arc::new(|_| {
                Box::pin(async {
                    Err("AWS STS request failed: ExpiredToken: The security token included in the request is expired (request id 1234)".to_string())
                })
            }),
        );
        manager.set_sign_in(sign_in());
        let err = manager
            .session("writer", &as_role(None), "{}", 3600)
            .await
            .unwrap_err();
        assert_eq!(err, EXPIRED_MESSAGE);
        assert!(!err.contains("1234"));
    }

    #[tokio::test]
    async fn assume_role_duration_clamped_15_to_60_min() {
        let (manager, asked, _) = assuming_manager(Secrets::in_memory());
        manager.set_sign_in(sign_in());
        for (seconds, expected) in [(60, 900), (1800, 1800), (12 * 3600, 3600)] {
            manager
                .session(
                    "writer",
                    &as_role(None),
                    &format!("{{\"d\":{seconds}}}"),
                    seconds,
                )
                .await
                .unwrap();
            let last = asked.lock().unwrap().last().unwrap().duration_secs;
            assert_eq!(last, expected, "{seconds}s");
        }
    }

    #[tokio::test]
    async fn an_agent_s_own_profile_wins_over_the_key() {
        let (manager, asked, federated) = assuming_manager(configured());
        manager.set_sign_in(sign_in());

        let own = manager
            .session("writer", &as_role(Some("work")), "{}", 3600)
            .await
            .unwrap();
        assert_eq!(own.credentials.access_key, "ASIAASSUMED");
        assert_eq!(asked.lock().unwrap()[0].source.access_key, "KEY-work");
        assert_eq!(federated.load(Ordering::SeqCst), 0);

        // Long-term profile keys are narrowed like the keychain key
        let narrowed = manager
            .session(
                "writer",
                &AwsIdentity {
                    profile: Some("static".into()),
                    role: None,
                },
                "{}",
                3600,
            )
            .await
            .unwrap();
        assert_eq!(narrowed.credentials.secret_key, "from-KEY-static");
        assert_eq!(narrowed.region, "eu-west-1");
        assert_eq!(federated.load(Ordering::SeqCst), 1);

        // Cached per profile: the keychain key's session is separate
        let keychain = proxy_session(&manager, "writer", "{}").await.unwrap();
        assert!(keychain
            .credentials
            .secret_key
            .ends_with("AKIAEXAMPLE12345"));
        assert_eq!(federated.load(Ordering::SeqCst), 2);
        assert_eq!(manager.active_sessions(), 3);

        let err = manager
            .session("writer", &as_role(Some("missing")), "{}", 3600)
            .await
            .unwrap_err();
        assert!(err.contains("'missing'"), "{err}");
    }

    #[test]
    fn sign_in_keys_debug_redacts_secrets() {
        let keys = SignInKeys {
            access_key: "ASIAEXAMPLE98765".into(),
            secret_key: "very-secret".into(),
            session_token: Some("session-token".into()),
            expires_at: None,
            region: "eu-west-1".into(),
        };
        let shown = format!("{keys:?}");
        assert!(!shown.contains("very-secret") && !shown.contains("session-token"));
        assert!(!shown.contains("ASIAEXAMPLE98765"));
    }

    #[test]
    fn session_names_fit_sts_rules() {
        assert_eq!(session_name("writer"), "nandi-writer");
        let long = session_name(&"a".repeat(64));
        assert_eq!(long.len(), 32);
        assert_eq!(redact("short"), "…");
    }
}
