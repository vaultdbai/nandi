//! The `aws` connector: operations tools for an ops agent. It covers
//! CloudWatch alarms, metrics and Logs (Insights queries and recent events),
//! AWS Batch jobs, ECS services, EC2 instance status, S3 listings, Cost
//! Explorer summaries, Lambda functions and CloudFormation stacks. Restarting
//! a failed job, terminating a job and redeploying an ECS service wait for the
//! user's approval.
//!
//! Three generic tools cover the rest of the AWS API. `whoami` says who the
//! calls run as. `read` makes any read-only call (`describe-`, `list-`,
//! `get-` and similar). `write` makes any call and always waits for the
//! user's approval. Both take the API's own parameters as one JSON object
//! passed with `--cli-input-json`, never as free CLI arguments, and refuse
//! commands that act on the host or hand back a credential (`check_call`).
//!
//! The calls run on the host through the AWS CLI (`aws … --output json`)
//! under the profile and region set in Setup, so whatever the profile uses
//! (keys, SSO, a `credential_process`) works and refreshes on its own, and
//! no credential ever reaches an agent's container.

use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use serde_json::{json, Value};

use super::{Connector, ToolDef};

/// One AWS CLI call must answer within this
const CALL_TIMEOUT: Duration = Duration::from_secs(60);
/// A Logs Insights query is polled this long before giving up
const QUERY_WAIT: Duration = Duration::from_secs(60);
const QUERY_POLL: Duration = Duration::from_secs(1);
const MAX_MINUTES: u64 = 7 * 24 * 60;
const MAX_ROWS: u64 = 200;
const MAX_MESSAGE_CHARS: usize = 1_000;
/// ECS describe-services takes at most this many services per call
const MAX_SERVICES: usize = 10;
/// The latest events kept per ECS service
const SERVICE_EVENTS: usize = 5;
/// S3 objects, Lambda functions and CloudFormation stacks per call
const MAX_ITEMS: u64 = 200;
const DEFAULT_ITEMS: u64 = 50;
/// Cost Explorer groups kept per period (the biggest first)
const MAX_COST_GROUPS: usize = 30;
/// Cost Explorer only answers in this region
const COST_REGION: &str = "us-east-1";
const DEFAULT_COST_DAYS: i64 = 30;
/// The longest range Cost Explorer is asked for, by granularity
const MAX_MONTHLY_RANGE_MONTHS: u32 = 12;
const MAX_DAILY_RANGE_MONTHS: u32 = 3;
const MAX_REASON_CHARS: usize = 500;
/// The longest service or operation name
const MAX_NAME_CHARS: usize = 64;
const MAX_QUERY_CHARS: usize = 1_000;
/// The largest answer (serialized JSON) `read` and `write` hand back
const MAX_RESULT_CHARS: usize = 200_000;

/// Services that act on the host or are not API calls, with the operations
/// refused (empty: the whole service)
const HOST_COMMANDS: &[(&str, &[&str])] = &[
    ("configure", &[]),
    ("sso", &[]),
    ("login", &[]),
    ("logout", &[]),
    ("history", &[]),
    ("s3", &[]),
    ("deploy", &[]),
    ("cli-dev", &[]),
    ("help", &[]),
    ("ec2-instance-connect", &[]),
    ("ssm", &["start-session"]),
    ("ecs", &["execute-command"]),
    ("emr", &["ssh", "sock", "get", "put"]),
    ("cloudformation", &["package"]),
    ("eks", &["update-kubeconfig"]),
    ("codecommit", &["credential-helper"]),
];

/// Calls that hand back a credential or a secret. A guard against the
/// obvious leaks, not a complete list: the agent's AWS role is the real limit.
const SECRET_COMMANDS: &[(&str, &[&str])] = &[
    (
        "secretsmanager",
        &["get-secret-value", "batch-get-secret-value"],
    ),
    (
        "sts",
        &[
            "get-session-token",
            "get-federation-token",
            "assume-role",
            "assume-role-with-saml",
            "assume-role-with-web-identity",
            "assume-root",
        ],
    ),
    ("ecr", &["get-login-password", "get-authorization-token"]),
    (
        "ecr-public",
        &["get-login-password", "get-authorization-token"],
    ),
    ("codeartifact", &["get-authorization-token"]),
    ("eks", &["get-token"]),
    ("rds", &["generate-db-auth-token"]),
    (
        "lightsail",
        &[
            "get-instance-access-details",
            "get-relational-database-master-user-password",
            "download-default-key-pair",
        ],
    ),
    (
        "cognito-identity",
        &[
            "get-credentials-for-identity",
            "get-open-id-token",
            "get-open-id-token-for-developer-identity",
        ],
    ),
    ("sso", &["get-role-credentials"]),
    (
        "iam",
        &[
            "create-access-key",
            "create-service-specific-credential",
            "reset-service-specific-credential",
        ],
    ),
    (
        "kms",
        &[
            "decrypt",
            "generate-data-key",
            "generate-data-key-without-plaintext",
            "generate-data-key-pair",
            "generate-data-key-pair-without-plaintext",
            "generate-mac",
        ],
    ),
    (
        "redshift",
        &[
            "get-cluster-credentials",
            "get-cluster-credentials-with-iam",
        ],
    ),
    ("redshift-serverless", &["get-credentials"]),
    ("cloudfront", &["sign"]),
    ("ec2", &["get-password-data", "create-key-pair"]),
    ("lightsail", &["create-key-pair"]),
    (
        "dsql",
        &[
            "generate-db-connect-auth-token",
            "generate-db-connect-admin-auth-token",
        ],
    ),
    (
        "cognito-idp",
        &[
            "initiate-auth",
            "admin-initiate-auth",
            "respond-to-auth-challenge",
            "admin-respond-to-auth-challenge",
            "get-tokens-from-refresh-token",
        ],
    ),
    ("sso-oidc", &["create-token", "create-token-with-iam"]),
    ("iot", &["create-keys-and-certificate"]),
    (
        "gamelift",
        &[
            "get-instance-access",
            "get-compute-access",
            "get-compute-auth-token",
        ],
    ),
    ("connect", &["get-federation-token"]),
    ("emr", &["get-cluster-session-credentials"]),
    (
        "sagemaker",
        &[
            "create-presigned-domain-url",
            "create-presigned-notebook-instance-url",
        ],
    ),
];

/// Calls that hand back a secret depending on one parameter: the service,
/// the operations, the parameter, and the value that keeps the secret back
/// (a missing parameter counts as `false`, the API's default)
const SECRET_SWITCHES: &[(&str, &[&str], &str, bool)] = &[
    (
        "ssm",
        &[
            "get-parameter",
            "get-parameters",
            "get-parameters-by-path",
            "get-parameter-history",
        ],
        "WithDecryption",
        false,
    ),
    (
        "glue",
        &["get-connection", "get-connections"],
        "HidePassword",
        true,
    ),
    ("apigateway", &["get-api-key"], "includeValue", false),
    ("apigateway", &["get-api-keys"], "includeValues", false),
];

/// Whether the parameters switch a secret on (see [`SECRET_SWITCHES`])
fn reveals_secret(service: &str, operation: &str, params: &Value) -> bool {
    SECRET_SWITCHES.iter().any(|(s, ops, param, safe)| {
        *s == service
            && ops.contains(&operation)
            && params[*param].as_bool().unwrap_or(false) != *safe
    })
}

/// Operation prefixes `read` accepts, and the two exact names
const READ_PREFIXES: &[&str] = &[
    "describe-",
    "list-",
    "get-",
    "batch-get-",
    "head-",
    "lookup-",
    "search-",
    "filter-",
];
const READ_NAMES: &[&str] = &["scan", "query"];

/// Runs `aws <args> --output json` and returns the parsed JSON (tests fake it)
pub trait AwsRunner: Send + Sync {
    fn run(&self, args: Vec<String>) -> BoxFuture<'_, Result<Value, String>>;
}

/// The real AWS CLI, with the connector's profile and region
pub struct CliRunner {
    profile: Option<String>,
    region: Option<String>,
}

impl CliRunner {
    pub fn new(profile: Option<String>, region: Option<String>) -> Self {
        Self { profile, region }
    }
}

impl AwsRunner for CliRunner {
    fn run(&self, args: Vec<String>) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move {
            let mut command = tokio::process::Command::new("aws");
            command.args(&args).args(["--output", "json"]);
            if let Some(profile) = &self.profile {
                command.args(["--profile", profile]);
            }
            // A tool that needs a fixed region (Cost Explorer) passes its own
            let region_set = has_flag(&args, "--region");
            if let (Some(region), false) = (&self.region, region_set) {
                command.args(["--region", region]);
            }
            command
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true);
            #[cfg(windows)]
            {
                // No console window flashing up for aws.exe
                command.creation_flags(0x0800_0000);
            }
            let output = tokio::time::timeout(CALL_TIMEOUT, command.output())
                .await
                .map_err(|_| "The AWS CLI didn't answer within 60 seconds".to_string())?
                .map_err(|e| match e.kind() {
                    std::io::ErrorKind::NotFound => {
                        "The AWS CLI isn't installed: install it, then set the profile in Setup"
                            .to_string()
                    }
                    _ => format!("Couldn't run the AWS CLI: {e}"),
                })?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(explain_error(stderr.trim()));
            }
            let stdout = String::from_utf8_lossy(&output.stdout);
            if stdout.trim().is_empty() {
                return Ok(Value::Null);
            }
            serde_json::from_str(&stdout)
                .map_err(|e| format!("Unexpected output from the AWS CLI: {e}"))
        })
    }
}

/// The CLI's error, with the next step when it's about signing in
pub(super) fn explain_error(stderr: &str) -> String {
    let first = stderr
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(stderr);
    let lower = stderr.to_lowercase();
    if lower.contains("sso") && (lower.contains("expired") || lower.contains("token")) {
        format!("{first}\nThe AWS SSO sign-in expired: run `aws sso login` for this profile, then try again.")
    } else if lower.contains("could not be found") && lower.contains("profile") {
        format!("{first}\nThat AWS profile doesn't exist: choose one from ~/.aws/config in Setup.")
    } else if lower.contains("unable to locate credentials") || lower.contains("expiredtoken") {
        format!("{first}\nThe profile has no working credentials: sign in or refresh them, then try again.")
    } else if lower.contains("accessdenied") || lower.contains("not authorized") {
        format!("{first}\nThe profile isn't allowed to do this: ask for the permission, or use another profile.")
    } else {
        first.to_string()
    }
}

/// Whether an `aws` executable is on PATH (no process started)
pub(super) fn cli_on_path() -> bool {
    let names: &[&str] = if cfg!(windows) {
        &["aws.exe", "aws.cmd", "aws"]
    } else {
        &["aws"]
    };
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| names.iter().any(|n| dir.join(n).is_file()))
    })
}

pub struct AwsConnector {
    runner: Arc<dyn AwsRunner>,
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Missing string argument '{key}'"))
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn num(args: &Value, key: &str, default: u64, max: u64) -> u64 {
    args.get(key)
        .and_then(Value::as_u64)
        .unwrap_or(default)
        .clamp(1, max)
}

fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Epoch ms (or s) as UTC, e.g. `2026-10-24 22:13 UTC`
fn when(value: &Value) -> Value {
    let Some(n) = value.as_i64() else {
        return Value::Null;
    };
    let ms = if n < 10_000_000_000 { n * 1000 } else { n };
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| Value::from(t.format("%Y-%m-%d %H:%M UTC").to_string()))
        .unwrap_or(Value::Null)
}

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| s.to_string()).collect()
}

/// A string array argument, trimmed, without blanks, at most `max`
fn str_list(args: &Value, key: &str, max: usize) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| {
            v.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .take(max)
        .collect()
}

/// Whether `flag` is in flag position in a call built here: a flag takes the
/// next argument as its value, so a value that spells `--region` isn't one
fn has_flag(args: &[String], flag: &str) -> bool {
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag {
            return true;
        }
        i += if args[i].starts_with("--") { 2 } else { 1 };
    }
    false
}

/// Characters that never belong in an argument we build (control and shell
/// ones, even though no shell runs). An apostrophe is fine
fn has_unsafe_chars(text: &str) -> bool {
    text.chars()
        .any(|c| c.is_control() || ";|&`$\\\"<>".contains(c))
}

/// An S3 bucket name: 3 to 63 of a-z, 0-9, `.` and `-`, edges alphanumeric
fn bucket_name(args: &Value) -> Result<Option<&str>, String> {
    let Some(name) = opt_str(args, "bucket") else {
        return Ok(None);
    };
    let edge = |c: Option<char>| c.is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let valid = (3..=63).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-')
        && edge(name.chars().next())
        && edge(name.chars().last());
    if valid {
        Ok(Some(name))
    } else {
        Err(format!("'{name}' isn't a valid S3 bucket name"))
    }
}

/// An S3 key prefix: no control or shell characters, no leading `-`
fn s3_prefix(args: &Value) -> Result<Option<&str>, String> {
    let Some(prefix) = opt_str(args, "prefix") else {
        return Ok(None);
    };
    if prefix.len() > 1024 || prefix.starts_with('-') || has_unsafe_chars(prefix) {
        return Err("The prefix has characters that aren't allowed".into());
    }
    Ok(Some(prefix))
}

/// An AWS Batch job ID (a UUID): letters, digits and `-`, not starting with `-`
fn job_id(args: &Value) -> Result<&str, String> {
    let id = str_arg(args, "job_id")?;
    let valid = id.len() <= 128
        && !id.starts_with('-')
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if valid {
        Ok(id)
    } else {
        Err(format!("'{id}' isn't a valid AWS Batch job ID"))
    }
}

/// Free text that goes in one argument: bounded, no control or shell characters
fn reason_text(args: &Value) -> Result<&str, String> {
    let reason = str_arg(args, "reason")?;
    if reason.chars().count() > MAX_REASON_CHARS
        || reason.starts_with('-')
        || has_unsafe_chars(reason)
    {
        return Err(format!(
            "The reason must be plain text of at most {MAX_REASON_CHARS} characters"
        ));
    }
    Ok(reason)
}

/// `^[a-z0-9][a-z0-9-]*$`, at most [`MAX_NAME_CHARS`]
fn is_cli_name(name: &str) -> bool {
    name.len() <= MAX_NAME_CHARS
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// `^[a-z]{2}(-[a-z]+)+-\d+$`, like `us-east-1`
fn is_region(region: &str) -> bool {
    let parts: Vec<&str> = region.split('-').collect();
    let [first, middle @ .., last] = parts.as_slice() else {
        return false;
    };
    !middle.is_empty()
        && first.len() == 2
        && first.chars().all(|c| c.is_ascii_lowercase())
        && middle
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_lowercase()))
        && !last.is_empty()
        && last.chars().all(|c| c.is_ascii_digit())
}

fn listed(table: &[(&str, &[&str])], service: &str, operation: &str) -> bool {
    table
        .iter()
        .any(|(s, ops)| *s == service && (ops.is_empty() || ops.contains(&operation)))
}

/// A string value anywhere in `value` that would make the CLI read a host file
fn has_file_reference(value: &Value) -> bool {
    match value {
        Value::String(text) => {
            let lower = text.trim_start().to_ascii_lowercase();
            lower.starts_with("file://") || lower.starts_with("fileb://")
        }
        Value::Array(items) => items.iter().any(has_file_reference),
        Value::Object(map) => map.values().any(has_file_reference),
        _ => false,
    }
}

/// A checked generic call
struct AwsCall<'a> {
    service: &'a str,
    operation: &'a str,
    params: Value,
    region: Option<&'a str>,
    query: Option<&'a str>,
}

impl AwsCall<'_> {
    /// `[service, operation, --cli-input-json, <params>]` plus the options.
    /// The parameters travel as one JSON value, so nothing the agent sends
    /// can become a CLI option.
    fn cli_args(&self) -> Vec<String> {
        let mut args = owned(&[
            self.service,
            self.operation,
            "--cli-input-json",
            &self.params.to_string(),
        ]);
        if let Some(region) = self.region {
            args.extend(owned(&["--region", region]));
        }
        if let Some(query) = self.query {
            args.extend(owned(&["--query", query]));
        }
        args
    }
}

/// The checks `read` and `write` share
fn check_call(args: &Value) -> Result<AwsCall<'_>, String> {
    let service = str_arg(args, "service")?;
    let operation = str_arg(args, "operation")?;
    if !is_cli_name(service) || !is_cli_name(operation) {
        return Err(format!(
            "'{service} {operation}' isn't a valid AWS service and operation: use lowercase \
             names like 'ec2' and 'describe-instances'"
        ));
    }
    if service == "s3" {
        return Err("The 's3' commands work with files on this computer: use 's3api'".into());
    }
    if operation == "help" || listed(HOST_COMMANDS, service, operation) {
        return Err(format!(
            "'aws {service} {operation}' acts on this computer or isn't an API call, so it isn't available"
        ));
    }
    let params = match args.get("params") {
        None | Some(Value::Null) => json!({}),
        Some(p @ Value::Object(_)) => p.clone(),
        Some(_) => return Err("'params' must be a JSON object".into()),
    };
    if listed(SECRET_COMMANDS, service, operation) || reveals_secret(service, operation, &params) {
        return Err(format!(
            "'aws {service} {operation}' hands back a credential or a secret. Nandi never hands a secret to an agent"
        ));
    }
    if has_file_reference(&params) {
        return Err("'params' can't read files from this computer (file:// and fileb://)".into());
    }
    let region = opt_str(args, "region");
    if let Some(region) = region {
        if !is_region(region) {
            return Err(format!("'{region}' isn't an AWS region like us-east-1"));
        }
    }
    let query = opt_str(args, "query");
    if query.is_some_and(|q| q.chars().count() > MAX_QUERY_CHARS) {
        return Err(format!(
            "The query must be at most {MAX_QUERY_CHARS} characters"
        ));
    }
    Ok(AwsCall {
        service,
        operation,
        params,
        region,
        query,
    })
}

/// Whether `operation` only reads
fn is_read_only(operation: &str) -> bool {
    READ_PREFIXES.iter().any(|p| operation.starts_with(p)) || READ_NAMES.contains(&operation)
}

/// A `YYYY-MM-DD` date argument
fn date_arg(args: &Value, key: &str) -> Result<Option<chrono::NaiveDate>, String> {
    opt_str(args, key)
        .map(|text| {
            // Exactly a date: no padding or trailing control characters
            let exact = args[key].as_str() == Some(text);
            chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
                .ok()
                .filter(|_| exact)
                .ok_or_else(|| format!("'{key}' must be a date like 2026-10-31"))
        })
        .transpose()
}

/// The Cost Explorer window: `start` (default 30 days before the end) up to
/// `end` (exclusive, default today), at most `max_months` long
fn cost_window(
    args: &Value,
    today: chrono::NaiveDate,
    max_months: u32,
) -> Result<(chrono::NaiveDate, chrono::NaiveDate), String> {
    let end = date_arg(args, "end")?.unwrap_or(today);
    let start =
        date_arg(args, "start")?.unwrap_or_else(|| end - chrono::Duration::days(DEFAULT_COST_DAYS));
    if start >= end {
        return Err("'start' must be before 'end'".into());
    }
    let limit = start
        .checked_add_months(chrono::Months::new(max_months))
        .ok_or("The date range is out of bounds")?;
    if end > limit {
        return Err(format!(
            "The range is longer than {max_months} months for this granularity: ask for a shorter one (DAILY allows {MAX_DAILY_RANGE_MONTHS}, MONTHLY {MAX_MONTHLY_RANGE_MONTHS})"
        ));
    }
    Ok((start, end))
}

/// The currency Cost Explorer answered in (from the first amount it returned)
fn cost_unit(out: &Value) -> Value {
    out["ResultsByTime"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|p| {
            let total = &p["Total"]["UnblendedCost"]["Unit"];
            let group = &p["Groups"][0]["Metrics"]["UnblendedCost"]["Unit"];
            total.as_str().or(group.as_str()).map(Value::from)
        })
        .unwrap_or(Value::Null)
}

/// The last N minutes as the CLI's ISO 8601 start and end times
fn iso_window(minutes: u64) -> (String, String) {
    let end = chrono::Utc::now();
    let start = end - chrono::Duration::minutes(minutes as i64);
    let iso = |t: chrono::DateTime<chrono::Utc>| t.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    (iso(start), iso(end))
}

/// An ECS service's PRIMARY deployment (the one rolling out)
fn primary_deployment(service: &Value) -> Value {
    service["deployments"]
        .as_array()
        .and_then(|d| d.iter().find(|d| d["status"] == "PRIMARY"))
        .cloned()
        .unwrap_or(Value::Null)
}

impl AwsConnector {
    pub fn new(runner: Arc<dyn AwsRunner>) -> Self {
        Self { runner }
    }

    pub fn tool_defs() -> Vec<ToolDef> {
        let tool = |name: &str, description: &str, schema: Value, sensitive: bool| ToolDef {
            name: name.into(),
            description: description.into(),
            input_schema: schema,
            sensitive,
        };
        vec![
            tool(
                "alarms",
                "CloudWatch alarms in a state (default ALARM): name, reason, metric, when it changed.",
                json!({"type": "object", "properties": {
                    "state": {"type": "string", "enum": ["ALARM", "OK", "INSUFFICIENT_DATA"]},
                    "prefix": {"type": "string", "description": "alarm name prefix"},
                }}),
                false,
            ),
            tool(
                "log_groups",
                "CloudWatch log group names, optionally starting with a prefix (e.g. /aws/batch).",
                json!({"type": "object", "properties": {"prefix": {"type": "string"}}}),
                false,
            ),
            tool(
                "logs_query",
                "Run a CloudWatch Logs Insights query over the last N minutes and return its rows. Keep queries narrow (filter, stats, limit).",
                json!({"type": "object", "properties": {
                    "log_group": {"type": "string"},
                    "query": {"type": "string", "description": "Logs Insights query, e.g. fields @timestamp, @message | filter @message like /ERROR/ | sort @timestamp desc"},
                    "minutes": {"type": "integer", "minimum": 1, "maximum": MAX_MINUTES, "description": "default 60"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": MAX_ROWS, "description": "default 50"},
                }, "required": ["log_group", "query"]}),
                false,
            ),
            tool(
                "logs_tail",
                "Recent log events from a log group (or one stream), optionally matching a filter pattern.",
                json!({"type": "object", "properties": {
                    "log_group": {"type": "string"},
                    "stream": {"type": "string", "description": "one log stream, e.g. a Batch job's"},
                    "filter": {"type": "string", "description": "CloudWatch filter pattern, e.g. ERROR"},
                    "minutes": {"type": "integer", "minimum": 1, "maximum": MAX_MINUTES, "description": "default 60"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": MAX_ROWS, "description": "default 50"},
                }, "required": ["log_group"]}),
                false,
            ),
            tool(
                "batch_jobs",
                "AWS Batch jobs in a queue with a status (default FAILED): id, name, status, reason, when.",
                json!({"type": "object", "properties": {
                    "queue": {"type": "string"},
                    "status": {"type": "string", "enum": ["SUBMITTED", "PENDING", "RUNNABLE", "STARTING", "RUNNING", "SUCCEEDED", "FAILED"]},
                    "limit": {"type": "integer", "minimum": 1, "maximum": MAX_ROWS},
                }, "required": ["queue"]}),
                false,
            ),
            tool(
                "batch_describe",
                "Details of AWS Batch jobs: status, reason, exit code, definition, queue, parameters, and the log group and stream with their output.",
                json!({"type": "object", "properties": {
                    "job_ids": {"type": "array", "items": {"type": "string"}, "maxItems": 20},
                }, "required": ["job_ids"]}),
                false,
            ),
            tool(
                "metrics",
                "A CloudWatch metric over the last N minutes (e.g. AWS/ECS CPUUtilization, AWS/EC2 StatusCheckFailed): one datapoint per period, oldest first.",
                json!({"type": "object", "properties": {
                    "namespace": {"type": "string", "description": "e.g. AWS/ECS, AWS/EC2, AWS/Batch, or a custom one"},
                    "metric": {"type": "string", "description": "metric name, e.g. CPUUtilization"},
                    "dimensions": {"type": "object", "additionalProperties": {"type": "string"}, "description": "dimension name to value, e.g. ClusterName and ServiceName"},
                    "statistic": {"type": "string", "enum": ["Average", "Sum", "Minimum", "Maximum", "SampleCount"], "description": "default Average"},
                    "minutes": {"type": "integer", "minimum": 1, "maximum": MAX_MINUTES, "description": "default 60"},
                    "period": {"type": "integer", "minimum": 60, "maximum": 86400, "description": "seconds per datapoint, default 300"},
                }, "required": ["namespace", "metric"]}),
                false,
            ),
            tool(
                "ecs_services",
                "ECS services in a cluster (or the ones named): status, desired / running / pending tasks, task definition, the rollout's state and the latest events.",
                json!({"type": "object", "properties": {
                    "cluster": {"type": "string"},
                    "services": {"type": "array", "items": {"type": "string"}, "maxItems": MAX_SERVICES, "description": "default: the cluster's first 10"},
                }, "required": ["cluster"]}),
                false,
            ),
            tool(
                "ec2_status",
                "EC2 instance status: state, system and instance status checks, and scheduled events. Default: only instances with a failing check or an event.",
                json!({"type": "object", "properties": {
                    "instance_ids": {"type": "array", "items": {"type": "string"}, "maxItems": 50},
                    "all": {"type": "boolean", "description": "include healthy and stopped instances (default false)"},
                }}),
                false,
            ),
            tool(
                "ecs_redeploy",
                "Start a new deployment of an ECS service with its current task definition (replaces its tasks). Waits for the user's approval; give the reason and the evidence.",
                json!({"type": "object", "properties": {
                    "cluster": {"type": "string"},
                    "service": {"type": "string"},
                    "reason": {"type": "string", "description": "why, with the evidence"},
                }, "required": ["cluster", "service", "reason"]}),
                true,
            ),
            tool(
                "batch_restart",
                "Resubmit a failed AWS Batch job with the same definition, queue and parameters. Waits for the user's approval; give the reason and the evidence.",
                json!({"type": "object", "properties": {
                    "job_id": {"type": "string"},
                    "reason": {"type": "string", "description": "why, with the evidence"},
                }, "required": ["job_id", "reason"]}),
                true,
            ),
            tool(
                "s3_list",
                "List S3 buckets (no bucket given), or the objects in a bucket under an optional prefix: key, size, last modified. Capped; says when there is more.",
                json!({"type": "object", "properties": {
                    "bucket": {"type": "string"},
                    "prefix": {"type": "string"},
                    "max_items": {"type": "integer", "minimum": 1, "maximum": MAX_ITEMS, "description": "default 50"},
                }}),
                false,
            ),
            tool(
                "cost_summary",
                "AWS cost from Cost Explorer for a date range (default the last 30 days, at most 12 months): unblended cost per period, optionally per service. Dates are YYYY-MM-DD, the end is exclusive.",
                json!({"type": "object", "properties": {
                    "start": {"type": "string", "description": "YYYY-MM-DD"},
                    "end": {"type": "string", "description": "YYYY-MM-DD, exclusive; default today"},
                    "granularity": {"type": "string", "enum": ["DAILY", "MONTHLY"], "description": "default MONTHLY"},
                    "group_by_service": {"type": "boolean", "description": "split each period by AWS service (default false)"},
                }}),
                false,
            ),
            tool(
                "lambda_list",
                "Lambda functions: name, runtime, memory, timeout, last modified. Capped; says when there is more.",
                json!({"type": "object", "properties": {
                    "max_items": {"type": "integer", "minimum": 1, "maximum": MAX_ITEMS, "description": "default 50"},
                }}),
                false,
            ),
            tool(
                "cloudformation_stacks",
                "CloudFormation stacks (not deleted ones) with their status and the reason for it. Capped; says when there is more.",
                json!({"type": "object", "properties": {
                    "max_items": {"type": "integer", "minimum": 1, "maximum": MAX_ITEMS, "description": "default 50"},
                }}),
                false,
            ),
            tool(
                "batch_terminate",
                "Terminate an AWS Batch job (cancels it if it hasn't started, stops it if it runs). Waits for the user's approval; give the reason and the evidence.",
                json!({"type": "object", "properties": {
                    "job_id": {"type": "string"},
                    "reason": {"type": "string", "description": "why, with the evidence"},
                }, "required": ["job_id", "reason"]}),
                true,
            ),
            tool(
                "whoami",
                "Who the AWS calls run as: the account, the ARN and the user ID.",
                json!({"type": "object", "properties": {}}),
                false,
            ),
            tool(
                "read",
                "Any read-only AWS API call (operations that describe, list, get, search or look up). Parameters go in `params` with the API's own names, for example {\"InstanceIds\": [\"i-1\"]}. Narrow big answers with `query` (JMESPath) or the API's paging and filter parameters.",
                json!({"type": "object", "properties": {
                    "service": {"type": "string", "description": "for example ec2"},
                    "operation": {"type": "string", "description": "the CLI name, for example describe-instances"},
                    "params": {"type": "object", "description": "the API's parameters, by their API names"},
                    "region": {"type": "string", "description": "for example us-west-2; default: the Setup region"},
                    "query": {"type": "string", "description": "a JMESPath expression that trims the answer"},
                }, "required": ["service", "operation"]}),
                false,
            ),
            tool(
                "write",
                "Any AWS API call, including ones that change things. Waits for the user's approval on every call; give the reason and the evidence. Same input as `read`, plus `reason`.",
                json!({"type": "object", "properties": {
                    "service": {"type": "string", "description": "for example ec2"},
                    "operation": {"type": "string", "description": "the CLI name, for example stop-instances"},
                    "params": {"type": "object", "description": "the API's parameters, by their API names"},
                    "region": {"type": "string", "description": "for example us-west-2; default: the Setup region"},
                    "query": {"type": "string", "description": "a JMESPath expression that trims the answer"},
                    "reason": {"type": "string", "description": "why, with the evidence"},
                }, "required": ["service", "operation", "reason"]}),
                true,
            ),
        ]
    }

    async fn aws(&self, args: Vec<String>) -> Result<Value, String> {
        self.runner.run(args).await
    }

    async fn alarms(&self, args: &Value) -> Result<Value, String> {
        let state = opt_str(args, "state").unwrap_or("ALARM");
        let mut call = owned(&["cloudwatch", "describe-alarms", "--state-value", state]);
        if let Some(prefix) = opt_str(args, "prefix") {
            call.extend(owned(&["--alarm-name-prefix", prefix]));
        }
        let out = self.aws(call).await?;
        let alarms: Vec<Value> = out["MetricAlarms"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|a| {
                json!({
                    "name": a["AlarmName"],
                    "state": a["StateValue"],
                    "reason": a["StateReason"],
                    "metric": a["MetricName"],
                    "namespace": a["Namespace"],
                    "since": a["StateUpdatedTimestamp"],
                })
            })
            .collect();
        Ok(json!({"state": state, "count": alarms.len(), "alarms": alarms}))
    }

    async fn log_groups(&self, args: &Value) -> Result<Value, String> {
        let mut call = owned(&["logs", "describe-log-groups", "--max-items", "50"]);
        if let Some(prefix) = opt_str(args, "prefix") {
            call.extend(owned(&["--log-group-name-prefix", prefix]));
        }
        let out = self.aws(call).await?;
        let groups: Vec<Value> = out["logGroups"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|g| g["logGroupName"].clone())
            .collect();
        Ok(json!({"log_groups": groups}))
    }

    async fn logs_query(&self, args: &Value) -> Result<Value, String> {
        let group = str_arg(args, "log_group")?;
        let query = str_arg(args, "query")?;
        let minutes = num(args, "minutes", 60, MAX_MINUTES);
        let limit = num(args, "limit", 50, MAX_ROWS);
        let end = now_ms() / 1000;
        let start = end - (minutes as i64) * 60;
        let started = self
            .aws(vec![
                "logs".into(),
                "start-query".into(),
                "--log-group-name".into(),
                group.into(),
                "--start-time".into(),
                start.to_string(),
                "--end-time".into(),
                end.to_string(),
                "--query-string".into(),
                query.into(),
                "--limit".into(),
                limit.to_string(),
            ])
            .await?;
        let query_id = started["queryId"]
            .as_str()
            .ok_or("CloudWatch Logs didn't start the query")?
            .to_string();
        let deadline = tokio::time::Instant::now() + QUERY_WAIT;
        loop {
            let out = self
                .aws(owned(&[
                    "logs",
                    "get-query-results",
                    "--query-id",
                    &query_id,
                ]))
                .await?;
            let status = out["status"].as_str().unwrap_or_default();
            match status {
                "Complete" => {
                    let rows: Vec<Value> = out["results"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|row| {
                            let mut map = serde_json::Map::new();
                            for cell in row.as_array().into_iter().flatten() {
                                if let (Some(field), Some(value)) =
                                    (cell["field"].as_str(), cell["value"].as_str())
                                {
                                    if field != "@ptr" {
                                        map.insert(field.into(), cut(value, MAX_MESSAGE_CHARS).into());
                                    }
                                }
                            }
                            Value::Object(map)
                        })
                        .collect();
                    return Ok(json!({
                        "log_group": group,
                        "minutes": minutes,
                        "rows": rows,
                        "statistics": out["statistics"],
                    }));
                }
                "Failed" | "Cancelled" | "Timeout" => {
                    return Err(format!("The Logs Insights query ended as {status}"))
                }
                _ if tokio::time::Instant::now() > deadline => {
                    return Err("The Logs Insights query took over a minute: narrow the time range or the filter".into())
                }
                _ => tokio::time::sleep(QUERY_POLL).await,
            }
        }
    }

    async fn logs_tail(&self, args: &Value) -> Result<Value, String> {
        let group = str_arg(args, "log_group")?;
        let minutes = num(args, "minutes", 60, MAX_MINUTES);
        let limit = num(args, "limit", 50, MAX_ROWS);
        let start = now_ms() - (minutes as i64) * 60_000;
        let mut call = vec![
            "logs".into(),
            "filter-log-events".into(),
            "--log-group-name".into(),
            group.into(),
            "--start-time".into(),
            start.to_string(),
            "--max-items".into(),
            limit.to_string(),
        ];
        if let Some(stream) = opt_str(args, "stream") {
            call.extend(owned(&["--log-stream-names", stream]));
        }
        if let Some(filter) = opt_str(args, "filter") {
            call.extend(owned(&["--filter-pattern", filter]));
        }
        let out = self.aws(call).await?;
        let events: Vec<Value> = out["events"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| {
                json!({
                    "time": when(&e["timestamp"]),
                    "stream": e["logStreamName"],
                    "message": cut(e["message"].as_str().unwrap_or_default().trim_end(), MAX_MESSAGE_CHARS),
                })
            })
            .collect();
        Ok(json!({"log_group": group, "minutes": minutes, "events": events}))
    }

    async fn batch_jobs(&self, args: &Value) -> Result<Value, String> {
        let queue = str_arg(args, "queue")?;
        let status = opt_str(args, "status").unwrap_or("FAILED");
        let limit = num(args, "limit", 25, MAX_ROWS);
        let out = self
            .aws(owned(&[
                "batch",
                "list-jobs",
                "--job-queue",
                queue,
                "--job-status",
                status,
                "--max-items",
                &limit.to_string(),
            ]))
            .await?;
        let jobs: Vec<Value> = out["jobSummaryList"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|j| {
                json!({
                    "id": j["jobId"],
                    "name": j["jobName"],
                    "status": j["status"],
                    "reason": j["statusReason"],
                    "created": when(&j["createdAt"]),
                    "stopped": when(&j["stoppedAt"]),
                })
            })
            .collect();
        Ok(json!({"queue": queue, "status": status, "jobs": jobs}))
    }

    async fn describe(&self, ids: &[String]) -> Result<Vec<Value>, String> {
        let mut call = owned(&["batch", "describe-jobs", "--jobs"]);
        call.extend(ids.iter().cloned());
        let out = self.aws(call).await?;
        Ok(out["jobs"].as_array().cloned().unwrap_or_default())
    }

    async fn batch_describe(&self, args: &Value) -> Result<Value, String> {
        let ids: Vec<String> = args
            .get("job_ids")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| {
                v.as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .take(20)
            .collect();
        if ids.is_empty() {
            return Err("Give at least one job ID in 'job_ids'".into());
        }
        let jobs: Vec<Value> = self
            .describe(&ids)
            .await?
            .iter()
            .map(|j| {
                let container = &j["container"];
                let group = container["logConfiguration"]["options"]["awslogs-group"]
                    .as_str()
                    .unwrap_or("/aws/batch/job");
                json!({
                    "id": j["jobId"],
                    "name": j["jobName"],
                    "status": j["status"],
                    "reason": j["statusReason"],
                    "exit_code": container["exitCode"],
                    "container_reason": container["reason"],
                    "queue": j["jobQueue"],
                    "definition": j["jobDefinition"],
                    "parameters": j["parameters"],
                    "attempts": j["attempts"].as_array().map_or(0, Vec::len),
                    "created": when(&j["createdAt"]),
                    "stopped": when(&j["stoppedAt"]),
                    "log_group": group,
                    "log_stream": container["logStreamName"],
                })
            })
            .collect();
        Ok(json!({"jobs": jobs}))
    }

    async fn batch_restart(&self, args: &Value) -> Result<Value, String> {
        let job_id = str_arg(args, "job_id")?;
        let reason = str_arg(args, "reason")?;
        let jobs = self.describe(&[job_id.to_string()]).await?;
        let job = jobs
            .first()
            .ok_or_else(|| format!("No AWS Batch job '{job_id}'"))?;
        let status = job["status"].as_str().unwrap_or_default();
        if status != "FAILED" {
            return Err(format!(
                "Job '{job_id}' is {status}: only a FAILED job is restarted"
            ));
        }
        let field = |key: &str| {
            job[key]
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("Job '{job_id}' has no {key}"))
        };
        let name = field("jobName")?;
        let queue = field("jobQueue")?;
        let definition = field("jobDefinition")?;
        let mut call = vec![
            "batch".to_string(),
            "submit-job".into(),
            "--job-name".into(),
            format!("{}-retry", name.chars().take(120).collect::<String>()),
            "--job-queue".into(),
            queue.clone(),
            "--job-definition".into(),
            definition.clone(),
        ];
        if let Some(parameters) = job["parameters"].as_object().filter(|p| !p.is_empty()) {
            call.push("--parameters".into());
            call.push(Value::Object(parameters.clone()).to_string());
        }
        let out = self.aws(call).await?;
        Ok(json!({
            "restarted": job_id,
            "new_job_id": out["jobId"],
            "new_job_name": out["jobName"],
            "queue": queue,
            "definition": definition,
            "reason": reason,
        }))
    }
}

impl AwsConnector {
    async fn metrics(&self, args: &Value) -> Result<Value, String> {
        let namespace = str_arg(args, "namespace")?;
        let metric = str_arg(args, "metric")?;
        let statistic = opt_str(args, "statistic").unwrap_or("Average");
        let minutes = num(args, "minutes", 60, MAX_MINUTES);
        let period = args
            .get("period")
            .and_then(Value::as_u64)
            .unwrap_or(300)
            .clamp(60, 86_400);
        let (start, end) = iso_window(minutes);
        let mut call = owned(&[
            "cloudwatch",
            "get-metric-statistics",
            "--namespace",
            namespace,
            "--metric-name",
            metric,
            "--start-time",
            &start,
            "--end-time",
            &end,
            "--period",
            &period.to_string(),
            "--statistics",
            statistic,
        ]);
        let dimensions: Vec<String> = args
            .get("dimensions")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(name, value)| value.as_str().map(|v| format!("Name={name},Value={v}")))
            .collect();
        if !dimensions.is_empty() {
            call.push("--dimensions".into());
            call.extend(dimensions);
        }
        let out = self.aws(call).await?;
        let mut points = out["Datapoints"].as_array().cloned().unwrap_or_default();
        // ISO timestamps sort as text
        points.sort_by(|a, b| {
            a["Timestamp"]
                .as_str()
                .unwrap_or_default()
                .cmp(b["Timestamp"].as_str().unwrap_or_default())
        });
        let points: Vec<Value> = points
            .iter()
            .map(|p| json!({"time": p["Timestamp"], "value": p[statistic], "unit": p["Unit"]}))
            .collect();
        Ok(json!({
            "namespace": namespace,
            "metric": metric,
            "statistic": statistic,
            "period_s": period,
            "minutes": minutes,
            "datapoints": points,
        }))
    }

    async fn ecs_services(&self, args: &Value) -> Result<Value, String> {
        let cluster = str_arg(args, "cluster")?;
        let mut names = str_list(args, "services", MAX_SERVICES);
        if names.is_empty() {
            let listed = self
                .aws(owned(&[
                    "ecs",
                    "list-services",
                    "--cluster",
                    cluster,
                    "--max-items",
                    &MAX_SERVICES.to_string(),
                ]))
                .await?;
            names = str_list(&listed, "serviceArns", MAX_SERVICES);
            if names.is_empty() {
                return Ok(json!({"cluster": cluster, "services": []}));
            }
        }
        let mut call = owned(&[
            "ecs",
            "describe-services",
            "--cluster",
            cluster,
            "--services",
        ]);
        call.extend(names);
        let out = self.aws(call).await?;
        let services: Vec<Value> = out["services"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| {
                let primary = primary_deployment(s);
                let events: Vec<Value> = s["events"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(SERVICE_EVENTS)
                    .map(|e| json!({"time": e["createdAt"], "message": e["message"]}))
                    .collect();
                json!({
                    "name": s["serviceName"],
                    "status": s["status"],
                    "desired": s["desiredCount"],
                    "running": s["runningCount"],
                    "pending": s["pendingCount"],
                    "task_definition": s["taskDefinition"],
                    "deployments": s["deployments"].as_array().map_or(0, Vec::len),
                    "rollout": primary["rolloutState"],
                    "rollout_reason": primary["rolloutStateReason"],
                    "events": events,
                })
            })
            .collect();
        let missing: Vec<Value> = out["failures"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| json!({"service": f["arn"], "reason": f["reason"]}))
            .collect();
        Ok(json!({"cluster": cluster, "services": services, "not_found": missing}))
    }

    async fn ec2_status(&self, args: &Value) -> Result<Value, String> {
        let ids = str_list(args, "instance_ids", 50);
        let everything =
            args.get("all").and_then(Value::as_bool).unwrap_or(false) || !ids.is_empty();
        let mut call = owned(&["ec2", "describe-instance-status"]);
        if everything {
            call.push("--include-all-instances".into());
        }
        if !ids.is_empty() {
            call.push("--instance-ids".into());
            call.extend(ids);
        }
        let out = self.aws(call).await?;
        let check = |v: &Value| v["Status"].as_str().unwrap_or("not-applicable").to_string();
        let instances: Vec<Value> = out["InstanceStatuses"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|i| {
                let events: Vec<Value> = i["Events"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|e| json!({"code": e["Code"], "description": e["Description"], "not_before": e["NotBefore"]}))
                    .collect();
                json!({
                    "id": i["InstanceId"],
                    "zone": i["AvailabilityZone"],
                    "state": i["InstanceState"]["Name"],
                    "system_check": check(&i["SystemStatus"]),
                    "instance_check": check(&i["InstanceStatus"]),
                    "events": events,
                })
            })
            // By default only what needs attention
            .filter(|i| {
                everything
                    || i["system_check"] != "ok"
                    || i["instance_check"] != "ok"
                    || i["events"].as_array().is_some_and(|e| !e.is_empty())
            })
            .collect();
        Ok(json!({"count": instances.len(), "instances": instances}))
    }

    async fn ecs_redeploy(&self, args: &Value) -> Result<Value, String> {
        let cluster = str_arg(args, "cluster")?;
        let service = str_arg(args, "service")?;
        let reason = str_arg(args, "reason")?;
        let out = self
            .aws(owned(&[
                "ecs",
                "update-service",
                "--cluster",
                cluster,
                "--service",
                service,
                "--force-new-deployment",
            ]))
            .await?;
        let s = &out["service"];
        Ok(json!({
            "redeployed": s["serviceName"],
            "cluster": cluster,
            "deployment_id": primary_deployment(s)["id"],
            "task_definition": s["taskDefinition"],
            "desired": s["desiredCount"],
            "reason": reason,
        }))
    }
}

impl AwsConnector {
    async fn s3_list(&self, args: &Value) -> Result<Value, String> {
        let limit = num(args, "max_items", DEFAULT_ITEMS, MAX_ITEMS);
        let Some(bucket) = bucket_name(args)? else {
            let out = self.aws(owned(&["s3api", "list-buckets"])).await?;
            let all = out["Buckets"].as_array().cloned().unwrap_or_default();
            let buckets: Vec<Value> = all
                .iter()
                .take(limit as usize)
                .map(|b| json!({"name": b["Name"], "created": b["CreationDate"]}))
                .collect();
            return Ok(json!({
                "count": buckets.len(),
                "truncated": all.len() > buckets.len(),
                "buckets": buckets,
            }));
        };
        let prefix = s3_prefix(args)?;
        let mut call = owned(&["s3api", "list-objects-v2", "--bucket", bucket]);
        if let Some(prefix) = prefix {
            call.extend(owned(&["--prefix", prefix]));
        }
        call.extend(owned(&["--max-items", &limit.to_string()]));
        let out = self.aws(call).await?;
        let objects: Vec<Value> = out["Contents"]
            .as_array()
            .into_iter()
            .flatten()
            .take(limit as usize)
            .map(|o| {
                json!({
                    "key": o["Key"],
                    "size": o["Size"],
                    "modified": o["LastModified"],
                })
            })
            .collect();
        Ok(json!({
            "bucket": bucket,
            "prefix": prefix,
            "count": objects.len(),
            "truncated": out["NextToken"].is_string(),
            "objects": objects,
        }))
    }

    async fn cost_summary(&self, args: &Value) -> Result<Value, String> {
        let (granularity, max_months) = match opt_str(args, "granularity").unwrap_or("MONTHLY") {
            "DAILY" => ("DAILY", MAX_DAILY_RANGE_MONTHS),
            "MONTHLY" => ("MONTHLY", MAX_MONTHLY_RANGE_MONTHS),
            other => {
                return Err(format!(
                    "granularity must be DAILY or MONTHLY, not '{other}'"
                ))
            }
        };
        let (start, end) = cost_window(args, chrono::Utc::now().date_naive(), max_months)?;
        let by_service = args["group_by_service"].as_bool().unwrap_or(false);
        let mut call = owned(&[
            "ce",
            "get-cost-and-usage",
            "--time-period",
            &format!("Start={start},End={end}"),
            "--granularity",
            granularity,
            "--metrics",
            "UnblendedCost",
        ]);
        if by_service {
            call.extend(owned(&["--group-by", "Type=DIMENSION,Key=SERVICE"]));
        }
        call.extend(owned(&["--region", COST_REGION]));
        let out = self.aws(call).await?;
        let amount = |m: &Value| {
            m["UnblendedCost"]["Amount"]
                .as_str()
                .and_then(|a| a.parse::<f64>().ok())
        };
        let periods: Vec<Value> = out["ResultsByTime"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                let mut groups: Vec<(String, f64)> = p["Groups"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|g| {
                        (
                            g["Keys"][0].as_str().unwrap_or_default().to_string(),
                            amount(&g["Metrics"]).unwrap_or(0.0),
                        )
                    })
                    .collect();
                groups.sort_by(|a, b| b.1.total_cmp(&a.1));
                let more = groups.len().saturating_sub(MAX_COST_GROUPS);
                let groups: Vec<Value> = groups
                    .into_iter()
                    .take(MAX_COST_GROUPS)
                    .map(|(service, cost)| json!({"service": service, "cost": cost}))
                    .collect();
                let mut period = json!({
                    "start": p["TimePeriod"]["Start"],
                    "end": p["TimePeriod"]["End"],
                    "estimated": p["Estimated"],
                });
                if by_service {
                    period["groups"] = Value::from(groups);
                    period["more_groups"] = Value::from(more);
                } else {
                    period["cost"] = amount(&p["Total"]).map_or(Value::Null, Value::from);
                }
                period
            })
            .collect();
        Ok(json!({
            "start": start.to_string(),
            "end": end.to_string(),
            "granularity": granularity,
            "unit": cost_unit(&out),
            "truncated": out["NextPageToken"].is_string(),
            "periods": periods,
        }))
    }

    async fn lambda_list(&self, args: &Value) -> Result<Value, String> {
        let limit = num(args, "max_items", DEFAULT_ITEMS, MAX_ITEMS);
        let out = self
            .aws(owned(&[
                "lambda",
                "list-functions",
                "--max-items",
                &limit.to_string(),
            ]))
            .await?;
        let functions: Vec<Value> = out["Functions"]
            .as_array()
            .into_iter()
            .flatten()
            .take(limit as usize)
            .map(|f| {
                json!({
                    "name": f["FunctionName"],
                    "runtime": f["Runtime"],
                    "memory_mb": f["MemorySize"],
                    "timeout_s": f["Timeout"],
                    "modified": f["LastModified"],
                })
            })
            .collect();
        Ok(json!({
            "count": functions.len(),
            "truncated": out["NextToken"].is_string(),
            "functions": functions,
        }))
    }

    async fn cloudformation_stacks(&self, args: &Value) -> Result<Value, String> {
        let limit = num(args, "max_items", DEFAULT_ITEMS, MAX_ITEMS);
        let out = self
            .aws(owned(&[
                "cloudformation",
                "describe-stacks",
                "--max-items",
                &limit.to_string(),
            ]))
            .await?;
        let stacks: Vec<Value> = out["Stacks"]
            .as_array()
            .into_iter()
            .flatten()
            .take(limit as usize)
            .map(|s| {
                json!({
                    "name": s["StackName"],
                    "status": s["StackStatus"],
                    "reason": s["StackStatusReason"],
                    "updated": s["LastUpdatedTime"].as_str().or(s["CreationTime"].as_str()),
                })
            })
            .collect();
        Ok(json!({
            "count": stacks.len(),
            "truncated": out["NextToken"].is_string(),
            "stacks": stacks,
        }))
    }

    async fn batch_terminate(&self, args: &Value) -> Result<Value, String> {
        let job_id = job_id(args)?;
        let reason = reason_text(args)?;
        self.aws(owned(&[
            "batch",
            "terminate-job",
            "--job-id",
            job_id,
            "--reason",
            reason,
        ]))
        .await?;
        Ok(json!({"terminated": job_id, "reason": reason}))
    }

    async fn whoami(&self) -> Result<Value, String> {
        let out = self.aws(owned(&["sts", "get-caller-identity"])).await?;
        Ok(json!({
            "account": out["Account"],
            "arn": out["Arn"],
            "user_id": out["UserId"],
        }))
    }

    /// `read` (`writes` false: read-only operations) and `write`
    async fn generic(&self, args: &Value, writes: bool) -> Result<Value, String> {
        let call = check_call(args)?;
        if writes {
            reason_text(args)?;
        } else if !is_read_only(call.operation) {
            return Err(format!(
                "'{} {}' isn't a read-only operation: use the 'write' tool, which asks the user",
                call.service, call.operation
            ));
        }
        let out = self.aws(call.cli_args()).await?;
        if out.to_string().chars().count() > MAX_RESULT_CHARS {
            return Err("The answer was too large. Narrow it with `query` or the operation's paging and filter parameters".into());
        }
        Ok(out)
    }
}

impl Connector for AwsConnector {
    fn list_tools(&self) -> Vec<ToolDef> {
        Self::tool_defs()
    }

    fn call_tool<'a>(
        &'a self,
        name: &'a str,
        args: &'a Value,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            match name {
                "alarms" => self.alarms(args).await,
                "log_groups" => self.log_groups(args).await,
                "logs_query" => self.logs_query(args).await,
                "logs_tail" => self.logs_tail(args).await,
                "batch_jobs" => self.batch_jobs(args).await,
                "batch_describe" => self.batch_describe(args).await,
                "batch_restart" => self.batch_restart(args).await,
                "metrics" => self.metrics(args).await,
                "ecs_services" => self.ecs_services(args).await,
                "ec2_status" => self.ec2_status(args).await,
                "ecs_redeploy" => self.ecs_redeploy(args).await,
                "s3_list" => self.s3_list(args).await,
                "cost_summary" => self.cost_summary(args).await,
                "lambda_list" => self.lambda_list(args).await,
                "cloudformation_stacks" => self.cloudformation_stacks(args).await,
                "batch_terminate" => self.batch_terminate(args).await,
                "whoami" => self.whoami().await,
                "read" => self.generic(args, false).await,
                "write" => self.generic(args, true).await,
                other => Err(format!("Unknown tool '{other}'")),
            }
        })
    }

    /// The AWS CLI is installed. No AWS call: the CLI starts too slowly for
    /// a health check, and each tool call reports AWS's own errors (with the
    /// next step) anyway
    fn health_check(&self) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            if cli_on_path() {
                Ok(())
            } else {
                Err("The AWS CLI isn't installed: install it, then set the profile in Setup".into())
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Answers by the AWS service and operation, and records every call
    #[derive(Default)]
    struct Fake {
        answers: Vec<(String, Value)>,
        calls: Mutex<Vec<Vec<String>>>,
    }

    impl Fake {
        fn with(answers: &[(&str, Value)]) -> Arc<Self> {
            Arc::new(Self {
                answers: answers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect(),
                calls: Mutex::default(),
            })
        }
        fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl AwsRunner for Fake {
        fn run(&self, args: Vec<String>) -> BoxFuture<'_, Result<Value, String>> {
            let key = format!("{} {}", args[0], args[1]);
            self.calls.lock().unwrap().push(args);
            let answer = self
                .answers
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.clone())
                .ok_or(format!("no fake for {key}"));
            Box::pin(async move { answer })
        }
    }

    fn failed_job() -> Value {
        json!({"jobs": [{
            "jobId": "j-1", "jobName": "etl-nightly", "status": "FAILED",
            "statusReason": "Essential container in task exited",
            "jobQueue": "arn:aws:batch:us-east-1:1:job-queue/etl", "jobDefinition": "arn:aws:batch:us-east-1:1:job-definition/etl:3",
            "parameters": {"date": "2026-10-23"},
            "attempts": [{}], "createdAt": 1792800000000_i64, "stoppedAt": 1792800600000_i64,
            "container": {"exitCode": 137, "reason": "OutOfMemoryError: Container killed", "logStreamName": "etl/default/abc"},
        }]})
    }

    #[tokio::test]
    async fn a_failed_job_links_to_its_logs() {
        let fake = Fake::with(&[("batch describe-jobs", failed_job())]);
        let aws = AwsConnector::new(fake.clone());
        let out = aws
            .call_tool("batch_describe", &json!({"job_ids": ["j-1"]}))
            .await
            .unwrap();
        let job = &out["jobs"][0];
        assert_eq!(job["exit_code"], 137);
        assert_eq!(job["log_group"], "/aws/batch/job");
        assert_eq!(job["log_stream"], "etl/default/abc");
        assert_eq!(job["stopped"], "2026-10-24 00:10 UTC");
        assert_eq!(fake.calls()[0], ["batch", "describe-jobs", "--jobs", "j-1"]);
    }

    #[tokio::test]
    async fn a_restart_resubmits_with_the_same_definition_queue_and_parameters() {
        let fake = Fake::with(&[
            ("batch describe-jobs", failed_job()),
            (
                "batch submit-job",
                json!({"jobId": "j-2", "jobName": "etl-nightly-retry"}),
            ),
        ]);
        let aws = AwsConnector::new(fake.clone());
        let out = aws
            .call_tool(
                "batch_restart",
                &json!({"job_id": "j-1", "reason": "OOM; data size normal"}),
            )
            .await
            .unwrap();
        assert_eq!(out["new_job_id"], "j-2");
        let submit = &fake.calls()[1];
        assert_eq!(
            &submit[..4],
            ["batch", "submit-job", "--job-name", "etl-nightly-retry"]
        );
        assert!(submit.contains(&"arn:aws:batch:us-east-1:1:job-definition/etl:3".to_string()));
        assert_eq!(submit.last().unwrap(), r#"{"date":"2026-10-23"}"#);
        // Only the changes need approval
        let sensitive: Vec<_> = AwsConnector::tool_defs()
            .into_iter()
            .filter(|t| t.sensitive)
            .map(|t| t.name)
            .collect();
        assert_eq!(
            sensitive,
            ["ecs_redeploy", "batch_restart", "batch_terminate", "write"]
        );
    }

    #[tokio::test]
    async fn a_job_that_did_not_fail_is_not_restarted() {
        let mut job = failed_job();
        job["jobs"][0]["status"] = json!("RUNNING");
        let fake = Fake::with(&[("batch describe-jobs", job)]);
        let aws = AwsConnector::new(fake.clone());
        let error = aws
            .call_tool("batch_restart", &json!({"job_id": "j-1", "reason": "x"}))
            .await
            .unwrap_err();
        assert!(error.contains("only a FAILED job"), "{error}");
        assert_eq!(fake.calls().len(), 1, "no submit-job");
    }

    #[tokio::test]
    async fn an_insights_query_returns_rows_without_pointers() {
        let fake = Fake::with(&[
            ("logs start-query", json!({"queryId": "q-1"})),
            (
                "logs get-query-results",
                json!({"status": "Complete", "statistics": {"recordsMatched": 2.0},
                "results": [[{"field": "@timestamp", "value": "2026-10-23 05:49"}, {"field": "@message", "value": "OutOfMemoryError"}, {"field": "@ptr", "value": "x"}]]}),
            ),
        ]);
        let aws = AwsConnector::new(fake.clone());
        let out = aws
            .call_tool("logs_query", &json!({"log_group": "/aws/batch/job", "query": "filter @message like /Error/", "minutes": 120}))
            .await
            .unwrap();
        assert_eq!(out["rows"][0]["@message"], "OutOfMemoryError");
        assert!(out["rows"][0].get("@ptr").is_none());
        let start = &fake.calls()[0];
        assert_eq!(start[1], "start-query");
        let (from, to): (i64, i64) = (start[5].parse().unwrap(), start[7].parse().unwrap());
        assert_eq!(to - from, 120 * 60);
    }

    #[tokio::test]
    async fn alarms_default_to_the_ones_firing() {
        let fake = Fake::with(&[(
            "cloudwatch describe-alarms",
            json!({"MetricAlarms": [
                {"AlarmName": "etl-nightly-failed", "StateValue": "ALARM", "StateReason": "Threshold crossed", "MetricName": "FailedJobs", "Namespace": "Custom/ETL"}
            ]}),
        )]);
        let aws = AwsConnector::new(fake.clone());
        let out = aws.call_tool("alarms", &json!({})).await.unwrap();
        assert_eq!(out["count"], 1);
        assert_eq!(out["alarms"][0]["name"], "etl-nightly-failed");
        assert_eq!(
            fake.calls()[0],
            ["cloudwatch", "describe-alarms", "--state-value", "ALARM"]
        );
    }

    #[tokio::test]
    async fn metrics_come_oldest_first_with_their_dimensions() {
        let fake = Fake::with(&[(
            "cloudwatch get-metric-statistics",
            json!({"Datapoints": [
                {"Timestamp": "2026-10-27T10:05:00Z", "Average": 97.5, "Unit": "Percent"},
                {"Timestamp": "2026-10-27T10:00:00Z", "Average": 41.0, "Unit": "Percent"},
            ]}),
        )]);
        let aws = AwsConnector::new(fake.clone());
        let out = aws
            .call_tool(
                "metrics",
                &json!({"namespace": "AWS/ECS", "metric": "CPUUtilization", "dimensions": {"ClusterName": "prod"}}),
            )
            .await
            .unwrap();
        assert_eq!(out["datapoints"][0]["value"], 41.0);
        assert_eq!(out["datapoints"][1]["value"], 97.5);
        let call = &fake.calls()[0];
        assert!(call.ends_with(&[
            "--dimensions".to_string(),
            "Name=ClusterName,Value=prod".to_string()
        ]));
        assert!(call.contains(&"Average".to_string()));
    }

    #[tokio::test]
    async fn ecs_services_lists_the_cluster_and_shows_the_rollout() {
        let arn = "arn:aws:ecs:us-east-1:1:service/prod/api";
        let fake = Fake::with(&[
            ("ecs list-services", json!({"serviceArns": [arn]})),
            (
                "ecs describe-services",
                json!({"services": [{
                    "serviceName": "api", "status": "ACTIVE", "desiredCount": 2, "runningCount": 0, "pendingCount": 2,
                    "taskDefinition": "arn:aws:ecs:us-east-1:1:task-definition/api:7",
                    "deployments": [{"status": "PRIMARY", "rolloutState": "FAILED", "rolloutStateReason": "tasks failed to start"}],
                    "events": [{"createdAt": "2026-10-27T10:00:00Z", "message": "(service api) is unable to consistently start tasks successfully."}],
                }], "failures": []}),
            ),
        ]);
        let aws = AwsConnector::new(fake.clone());
        let out = aws
            .call_tool("ecs_services", &json!({"cluster": "prod"}))
            .await
            .unwrap();
        let api = &out["services"][0];
        assert_eq!(api["running"], 0);
        assert_eq!(api["rollout"], "FAILED");
        assert_eq!(api["events"].as_array().unwrap().len(), 1);
        assert_eq!(
            fake.calls()[1],
            [
                "ecs",
                "describe-services",
                "--cluster",
                "prod",
                "--services",
                arn
            ]
        );
    }

    #[tokio::test]
    async fn ec2_status_defaults_to_instances_that_need_attention() {
        let fake = Fake::with(&[(
            "ec2 describe-instance-status",
            json!({"InstanceStatuses": [
                {"InstanceId": "i-ok", "InstanceState": {"Name": "running"}, "SystemStatus": {"Status": "ok"}, "InstanceStatus": {"Status": "ok"}},
                {"InstanceId": "i-bad", "InstanceState": {"Name": "running"}, "SystemStatus": {"Status": "impaired"}, "InstanceStatus": {"Status": "ok"}},
            ]}),
        )]);
        let aws = AwsConnector::new(fake.clone());
        let out = aws.call_tool("ec2_status", &json!({})).await.unwrap();
        assert_eq!(out["count"], 1);
        assert_eq!(out["instances"][0]["id"], "i-bad");
        assert_eq!(fake.calls()[0], ["ec2", "describe-instance-status"]);
    }

    #[tokio::test]
    async fn a_redeploy_forces_a_new_deployment_of_that_service() {
        let fake = Fake::with(&[(
            "ecs update-service",
            json!({"service": {"serviceName": "api", "taskDefinition": "td:7", "desiredCount": 2,
                "deployments": [{"id": "ecs-svc/1", "status": "PRIMARY"}]}}),
        )]);
        let aws = AwsConnector::new(fake.clone());
        let out = aws
            .call_tool(
                "ecs_redeploy",
                &json!({"cluster": "prod", "service": "api", "reason": "tasks stuck after the config fix"}),
            )
            .await
            .unwrap();
        assert_eq!(out["deployment_id"], "ecs-svc/1");
        assert_eq!(
            fake.calls()[0],
            [
                "ecs",
                "update-service",
                "--cluster",
                "prod",
                "--service",
                "api",
                "--force-new-deployment"
            ]
        );
    }

    #[tokio::test]
    async fn s3_list_builds_its_argv_and_caps_the_items() {
        let contents: Vec<Value> = (0..300)
            .map(|i| json!({"Key": format!("logs/{i}"), "Size": 1, "LastModified": "2026-10-01T00:00:00Z"}))
            .collect();
        let fake = Fake::with(&[
            (
                "s3api list-buckets",
                json!({"Buckets": [{"Name": "a-bucket", "CreationDate": "2026-01-01"}]}),
            ),
            (
                "s3api list-objects-v2",
                json!({"Contents": contents, "NextToken": "t"}),
            ),
        ]);
        let aws = AwsConnector::new(fake.clone());
        let out = aws.call_tool("s3_list", &json!({})).await.unwrap();
        assert_eq!(out["buckets"][0]["name"], "a-bucket");
        let out = aws
            .call_tool(
                "s3_list",
                &json!({"bucket": "my.bucket-1", "prefix": "logs/2026/", "max_items": 9999}),
            )
            .await
            .unwrap();
        assert_eq!(out["count"], MAX_ITEMS);
        assert_eq!(out["truncated"], true);
        let calls = fake.calls();
        assert_eq!(calls[0], ["s3api", "list-buckets"]);
        assert_eq!(
            calls[1],
            [
                "s3api",
                "list-objects-v2",
                "--bucket",
                "my.bucket-1",
                "--prefix",
                "logs/2026/",
                "--max-items",
                "200"
            ]
        );
    }

    #[tokio::test]
    async fn s3_list_refuses_bad_buckets_and_prefixes() {
        let fake = Fake::with(&[]);
        let aws = AwsConnector::new(fake.clone());
        for bucket in [
            "--profile x",
            "b; rm -rf /",
            "UPPER",
            "ab",
            "bucket\nname",
            "-bucket",
            "bucket-",
        ] {
            let args = json!({ "bucket": bucket });
            assert!(aws.call_tool("s3_list", &args).await.is_err(), "{bucket}");
        }
        for prefix in ["--profile x", "a;b", "a\nb", "$(id)", "a`b`"] {
            let args = json!({"bucket": "good-bucket", "prefix": prefix});
            assert!(aws.call_tool("s3_list", &args).await.is_err(), "{prefix}");
        }
        assert!(fake.calls().is_empty(), "nothing reached the CLI");
    }

    #[tokio::test]
    async fn cost_summary_defaults_to_30_days_monthly_in_us_east_1() {
        let fake = Fake::with(&[(
            "ce get-cost-and-usage",
            json!({"ResultsByTime": [{
                "TimePeriod": {"Start": "2026-10-01", "End": "2026-11-01"}, "Estimated": false,
                "Total": {"UnblendedCost": {"Amount": "12.5", "Unit": "USD"}},
            }]}),
        )]);
        let aws = AwsConnector::new(fake.clone());
        let out = aws.call_tool("cost_summary", &json!({})).await.unwrap();
        assert_eq!(out["periods"][0]["cost"], 12.5);
        let today = chrono::Utc::now().date_naive();
        let period = format!("Start={},End={today}", today - chrono::Duration::days(30));
        assert_eq!(
            fake.calls()[0],
            [
                "ce",
                "get-cost-and-usage",
                "--time-period",
                &period,
                "--granularity",
                "MONTHLY",
                "--metrics",
                "UnblendedCost",
                "--region",
                "us-east-1"
            ]
        );
    }

    #[tokio::test]
    async fn cost_summary_groups_by_service_biggest_first_and_capped() {
        let groups: Vec<Value> = (0..40)
            .map(|i| json!({"Keys": [format!("svc-{i}")], "Metrics": {"UnblendedCost": {"Amount": i.to_string()}}}))
            .collect();
        let fake = Fake::with(&[(
            "ce get-cost-and-usage",
            json!({"ResultsByTime": [{
                "TimePeriod": {"Start": "2026-10-01", "End": "2026-10-02"}, "Groups": groups,
            }]}),
        )]);
        let aws = AwsConnector::new(fake.clone());
        let out = aws
            .call_tool(
                "cost_summary",
                &json!({"start": "2026-10-01", "end": "2026-10-02", "granularity": "DAILY", "group_by_service": true}),
            )
            .await
            .unwrap();
        let period = &out["periods"][0];
        assert_eq!(period["groups"].as_array().unwrap().len(), MAX_COST_GROUPS);
        assert_eq!(period["groups"][0]["service"], "svc-39");
        assert_eq!(period["more_groups"], 10);
        assert_eq!(
            fake.calls()[0],
            [
                "ce",
                "get-cost-and-usage",
                "--time-period",
                "Start=2026-10-01,End=2026-10-02",
                "--granularity",
                "DAILY",
                "--metrics",
                "UnblendedCost",
                "--group-by",
                "Type=DIMENSION,Key=SERVICE",
                "--region",
                "us-east-1"
            ]
        );
    }

    #[tokio::test]
    async fn cost_summary_refuses_bad_dates_ranges_and_granularity() {
        let fake = Fake::with(&[]);
        let aws = AwsConnector::new(fake.clone());
        let bad = [
            json!({"start": "2026-13-01"}),
            json!({"start": "2026-10-01; ls"}),
            json!({"start": "--profile x"}),
            json!({"start": "2026-10-01\n"}),
            json!({"start": "2026-10-05", "end": "2026-10-01"}),
            json!({"start": "2025-01-01", "end": "2026-02-01"}),
            json!({"granularity": "HOURLY"}),
        ];
        for args in bad {
            assert!(
                aws.call_tool("cost_summary", &args).await.is_err(),
                "{args}"
            );
        }
        assert!(fake.calls().is_empty());
        let day = |s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
        // Exactly 12 months is allowed, a day more is not
        let twelve = json!({"start": "2025-02-01", "end": "2026-02-01"});
        assert!(cost_window(&twelve, day("2026-03-01"), 12).is_ok());
        let more = json!({"start": "2025-02-01", "end": "2026-02-02"});
        assert!(cost_window(&more, day("2026-03-01"), 12).is_err());
    }

    #[tokio::test]
    async fn daily_cost_is_capped_at_three_months_and_monthly_at_twelve() {
        let fake = Fake::with(&[("ce get-cost-and-usage", json!({"ResultsByTime": []}))]);
        let aws = AwsConnector::new(fake.clone());
        let range = |granularity: &str, end: &str| json!({"start": "2026-01-01", "end": end, "granularity": granularity});
        // Exactly 3 months of DAILY is fine, a day more is refused
        assert!(aws
            .call_tool("cost_summary", &range("DAILY", "2026-04-01"))
            .await
            .is_ok());
        let error = aws
            .call_tool("cost_summary", &range("DAILY", "2026-04-02"))
            .await
            .unwrap_err();
        assert!(error.contains("DAILY allows 3"), "{error}");
        // The same range is fine as MONTHLY
        assert!(aws
            .call_tool("cost_summary", &range("MONTHLY", "2026-04-02"))
            .await
            .is_ok());
        assert_eq!(fake.calls().len(), 2, "the refused call never ran");
    }

    #[tokio::test]
    async fn cost_summary_reports_the_currency_and_when_there_is_more() {
        let fake = Fake::with(&[(
            "ce get-cost-and-usage",
            json!({"NextPageToken": "t", "ResultsByTime": [{
                "TimePeriod": {"Start": "2026-10-01", "End": "2026-11-01"},
                "Total": {"UnblendedCost": {"Amount": "3", "Unit": "EUR"}},
            }]}),
        )]);
        let aws = AwsConnector::new(fake);
        let out = aws.call_tool("cost_summary", &json!({})).await.unwrap();
        assert_eq!(out["unit"], "EUR");
        assert_eq!(out["truncated"], true);
        let fake = Fake::with(&[(
            "ce get-cost-and-usage",
            json!({"ResultsByTime": [{
                "TimePeriod": {"Start": "2026-10-01", "End": "2026-10-02"},
                "Groups": [{"Keys": ["EC2"], "Metrics": {"UnblendedCost": {"Amount": "1", "Unit": "JPY"}}}],
            }]}),
        )]);
        let aws = AwsConnector::new(fake);
        let out = aws
            .call_tool("cost_summary", &json!({"group_by_service": true}))
            .await
            .unwrap();
        assert_eq!(out["unit"], "JPY");
        assert_eq!(out["truncated"], false);
    }

    #[test]
    fn the_region_flag_is_found_by_position_not_by_text() {
        let args = |list: &[&str]| owned(list);
        assert!(has_flag(
            &args(&[
                "ce",
                "get-cost-and-usage",
                "--granularity",
                "DAILY",
                "--region",
                "us-east-1"
            ]),
            "--region"
        ));
        // A value that spells the flag is not the flag
        assert!(!has_flag(
            &args(&[
                "batch",
                "terminate-job",
                "--job-id",
                "x",
                "--reason",
                "--region"
            ]),
            "--region"
        ));
        assert!(!has_flag(&args(&["s3api", "list-buckets"]), "--region"));
    }

    #[tokio::test]
    async fn a_reason_may_have_an_apostrophe() {
        let fake = Fake::with(&[("batch terminate-job", Value::Null)]);
        let aws = AwsConnector::new(fake.clone());
        let reason = "the job won't finish: it's stuck";
        let args = json!({"job_id": "abc-1", "reason": reason});
        aws.call_tool("batch_terminate", &args).await.unwrap();
        assert_eq!(fake.calls()[0].last().unwrap(), reason);
        // Control characters and a leading dash are still refused
        for bad in ["it's\nbad", "-it's"] {
            let args = json!({"job_id": "abc-1", "reason": bad});
            assert!(aws.call_tool("batch_terminate", &args).await.is_err());
        }
    }

    #[tokio::test]
    async fn lambda_and_stack_lists_build_their_argv_and_report_more() {
        let fake = Fake::with(&[
            (
                "lambda list-functions",
                json!({"Functions": [{"FunctionName": "f", "Runtime": "python3.13", "MemorySize": 128, "Timeout": 3, "LastModified": "x"}], "NextToken": "t"}),
            ),
            (
                "cloudformation describe-stacks",
                json!({"Stacks": [{"StackName": "s", "StackStatus": "ROLLBACK_COMPLETE", "StackStatusReason": "boom", "CreationTime": "c"}]}),
            ),
        ]);
        let aws = AwsConnector::new(fake.clone());
        let out = aws
            .call_tool("lambda_list", &json!({"max_items": 5}))
            .await
            .unwrap();
        assert_eq!(out["functions"][0]["runtime"], "python3.13");
        assert_eq!(out["truncated"], true);
        let out = aws
            .call_tool("cloudformation_stacks", &json!({}))
            .await
            .unwrap();
        assert_eq!(out["stacks"][0]["status"], "ROLLBACK_COMPLETE");
        assert_eq!(out["truncated"], false);
        let calls = fake.calls();
        assert_eq!(calls[0], ["lambda", "list-functions", "--max-items", "5"]);
        assert_eq!(
            calls[1],
            ["cloudformation", "describe-stacks", "--max-items", "50"]
        );
    }

    #[tokio::test]
    async fn lists_cut_what_the_cli_returns_beyond_the_cap() {
        let functions: Vec<Value> = (0..500)
            .map(|i| json!({"FunctionName": format!("f{i}")}))
            .collect();
        let fake = Fake::with(&[("lambda list-functions", json!({"Functions": functions}))]);
        let aws = AwsConnector::new(fake);
        let out = aws
            .call_tool("lambda_list", &json!({"max_items": 7}))
            .await
            .unwrap();
        assert_eq!(out["functions"].as_array().unwrap().len(), 7);
    }

    #[tokio::test]
    async fn batch_terminate_passes_the_job_and_reason_as_separate_args() {
        let fake = Fake::with(&[("batch terminate-job", Value::Null)]);
        let aws = AwsConnector::new(fake.clone());
        let id = "3f2c1b9e-1111-4222-8333-444455556666";
        let reason = "stuck RUNNABLE for 3 hours, queue has no capacity";
        let out = aws
            .call_tool("batch_terminate", &json!({"job_id": id, "reason": reason}))
            .await
            .unwrap();
        assert_eq!(out["terminated"], id);
        assert_eq!(
            fake.calls()[0],
            ["batch", "terminate-job", "--job-id", id, "--reason", reason]
        );
    }

    #[tokio::test]
    async fn batch_terminate_refuses_injection_and_missing_reasons() {
        let fake = Fake::with(&[("batch terminate-job", Value::Null)]);
        let aws = AwsConnector::new(fake.clone());
        let cases = [
            json!({"job_id": "--profile x", "reason": "r"}),
            json!({"job_id": "abc; rm -rf /", "reason": "r"}),
            json!({"job_id": "abc\ndef", "reason": "r"}),
            json!({"job_id": "abc def", "reason": "r"}),
            json!({"job_id": "abc", "reason": "--profile x"}),
            json!({"job_id": "abc", "reason": "a; b"}),
            json!({"job_id": "abc", "reason": "a\nb"}),
            json!({"job_id": "abc", "reason": "x".repeat(MAX_REASON_CHARS + 1)}),
            json!({"job_id": "abc"}),
        ];
        for args in cases {
            assert!(
                aws.call_tool("batch_terminate", &args).await.is_err(),
                "{args}"
            );
        }
        assert!(fake.calls().is_empty());
    }

    fn call_args(service: &str, operation: &str, params: Value) -> Value {
        json!({"service": service, "operation": operation, "params": params})
    }

    #[tokio::test]
    async fn whoami_runs_get_caller_identity_and_maps_the_fields() {
        let fake = Fake::with(&[(
            "sts get-caller-identity",
            json!({"Account": "123", "Arn": "arn:aws:iam::123:user/a", "UserId": "AID", "Extra": 1}),
        )]);
        let aws = AwsConnector::new(fake.clone());
        let out = aws.call_tool("whoami", &json!({})).await.unwrap();
        assert_eq!(
            out,
            json!({"account": "123", "arn": "arn:aws:iam::123:user/a", "user_id": "AID"})
        );
        assert_eq!(fake.calls(), [["sts", "get-caller-identity"]]);
    }

    #[tokio::test]
    async fn read_builds_the_cli_input_json_call() {
        let fake = Fake::with(&[("ec2 describe-instances", json!({"Reservations": []}))]);
        let aws = AwsConnector::new(fake.clone());
        let mut args = call_args("ec2", "describe-instances", json!({"InstanceIds": ["i-1"]}));
        let out = aws.call_tool("read", &args).await.unwrap();
        assert_eq!(out, json!({"Reservations": []}));
        assert_eq!(
            fake.calls()[0],
            [
                "ec2",
                "describe-instances",
                "--cli-input-json",
                r#"{"InstanceIds":["i-1"]}"#
            ]
        );
        args["region"] = json!("eu-west-1");
        args["query"] = json!("Reservations[].Instances[].InstanceId");
        aws.call_tool("read", &args).await.unwrap();
        assert_eq!(
            &fake.calls()[1][4..],
            [
                "--region",
                "eu-west-1",
                "--query",
                "Reservations[].Instances[].InstanceId"
            ]
        );
        // No params: an empty object
        let bare = json!({"service": "ec2", "operation": "describe-instances"});
        aws.call_tool("read", &bare).await.unwrap();
        assert_eq!(fake.calls()[2][3], "{}");
    }

    #[test]
    fn read_only_operations() {
        for op in [
            "describe-instances",
            "list-buckets",
            "get-caller-identity",
            "batch-get-item",
            "head-object",
            "lookup-events",
            "search-resources",
            "filter-log-events",
            "scan",
            "query",
        ] {
            assert!(is_read_only(op), "{op}");
        }
        for op in [
            "terminate-instances",
            "put-item",
            "delete-bucket",
            "scans",
            "queryx",
        ] {
            assert!(!is_read_only(op), "{op}");
        }
    }

    #[tokio::test]
    async fn read_refuses_a_change_without_calling_aws() {
        let fake = Fake::with(&[]);
        let aws = AwsConnector::new(fake.clone());
        let err = aws
            .call_tool("read", &call_args("ec2", "terminate-instances", json!({})))
            .await
            .unwrap_err();
        assert!(err.contains("write"), "{err}");
        assert!(fake.calls().is_empty());
    }

    #[tokio::test]
    async fn both_tools_refuse_what_the_checks_forbid() {
        let decrypt = json!({"Name": "x", "WithDecryption": true});
        let cases = [
            call_args("EC2", "describe-instances", json!({})),
            call_args("ec2", "describe instances", json!({})),
            call_args("-ec2", "describe-x", json!({})),
            call_args(&"a".repeat(65), "describe-x", json!({})),
            call_args("s3", "ls", json!({})),
            call_args("configure", "list", json!({})),
            call_args("help", "topics", json!({})),
            call_args("ec2", "help", json!({})),
            call_args("sso", "login", json!({})),
            call_args("ssm", "start-session", json!({})),
            call_args("ecs", "execute-command", json!({})),
            call_args("eks", "update-kubeconfig", json!({})),
            call_args("secretsmanager", "get-secret-value", json!({})),
            call_args("sts", "assume-role", json!({})),
            call_args("sts", "get-session-token", json!({})),
            call_args("ecr", "get-login-password", json!({})),
            call_args("kms", "decrypt", json!({})),
            call_args("iam", "create-access-key", json!({})),
            call_args("ec2", "get-password-data", json!({})),
            call_args("ssm", "get-parameter", decrypt),
            call_args("ec2", "create-key-pair", json!({"KeyName": "k"})),
            call_args("dsql", "generate-db-connect-admin-auth-token", json!({})),
            call_args("cognito-idp", "admin-initiate-auth", json!({})),
            call_args("glue", "get-connection", json!({"Name": "db"})),
            call_args("glue", "get-connections", json!({"HidePassword": false})),
            call_args("apigateway", "get-api-keys", json!({"includeValues": true})),
            call_args(
                "ec2",
                "describe-instances",
                json!({"a": {"b": ["FILE://etc/passwd"]}}),
            ),
            call_args("ec2", "describe-instances", json!({"a": "fileb://x"})),
            call_args("ec2", "describe-instances", json!([1])),
            json!({"service": "ec2", "operation": "describe-instances", "region": "mars"}),
            json!({"service": "ec2", "operation": "describe-instances", "region": "us-east"}),
            json!({"service": "ec2", "operation": "describe-instances", "query": "x".repeat(1001)}),
        ];
        for tool in ["read", "write"] {
            for case in &cases {
                let fake = Fake::with(&[]);
                let aws = AwsConnector::new(fake.clone());
                let mut args = case.clone();
                args["reason"] = json!("checking");
                assert!(aws.call_tool(tool, &args).await.is_err(), "{tool}: {case}");
                assert!(fake.calls().is_empty(), "{tool}: {case}");
            }
        }
    }

    #[tokio::test]
    async fn the_secret_message_and_the_s3_hint_are_clear() {
        let aws = AwsConnector::new(Fake::with(&[]));
        let secret = call_args("secretsmanager", "get-secret-value", json!({}));
        let err = aws.call_tool("read", &secret).await.unwrap_err();
        assert!(err.contains("never hands a secret"), "{err}");
        let err = aws
            .call_tool("read", &call_args("s3", "ls", json!({})))
            .await
            .unwrap_err();
        assert!(err.contains("s3api"), "{err}");
    }

    #[tokio::test]
    async fn ssm_parameters_read_without_decryption_only() {
        let fake = Fake::with(&[("ssm get-parameter", json!({"Parameter": {}}))]);
        let aws = AwsConnector::new(fake.clone());
        for ok in [
            json!({"Name": "x"}),
            json!({"Name": "x", "WithDecryption": false}),
        ] {
            aws.call_tool("read", &call_args("ssm", "get-parameter", ok))
                .await
                .unwrap();
        }
        assert_eq!(fake.calls().len(), 2);
    }

    #[test]
    fn secret_switches_refuse_only_the_revealing_value() {
        let cases = [
            ("ssm", "get-parameters", json!({"Names": ["x"]}), false),
            (
                "ssm",
                "get-parameters-by-path",
                json!({"WithDecryption": true}),
                true,
            ),
            (
                "glue",
                "get-connection",
                json!({"HidePassword": true}),
                false,
            ),
            ("glue", "get-connection", json!({}), true),
            (
                "glue",
                "get-connections",
                json!({"HidePassword": false}),
                true,
            ),
            ("apigateway", "get-api-key", json!({}), false),
            (
                "apigateway",
                "get-api-key",
                json!({"includeValue": true}),
                true,
            ),
            (
                "apigateway",
                "get-api-keys",
                json!({"includeValues": true}),
                true,
            ),
            (
                "ec2",
                "describe-instances",
                json!({"WithDecryption": true}),
                false,
            ),
        ];
        for (service, operation, params, reveals) in cases {
            assert_eq!(
                reveals_secret(service, operation, &params),
                reveals,
                "{service} {operation} {params}"
            );
        }
    }

    #[test]
    fn region_names() {
        for ok in ["us-east-1", "eu-west-3", "ap-southeast-2", "us-gov-west-1"] {
            assert!(is_region(ok), "{ok}");
        }
        for bad in [
            "",
            "us-east",
            "useast1",
            "US-east-1",
            "us-east-x",
            "u-east-1",
            "us--1",
        ] {
            assert!(!is_region(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn write_needs_a_reason_and_runs_any_operation() {
        let fake = Fake::with(&[("ec2 stop-instances", json!({"StoppingInstances": []}))]);
        let aws = AwsConnector::new(fake.clone());
        let mut args = call_args("ec2", "stop-instances", json!({"InstanceIds": ["i-1"]}));
        assert!(aws.call_tool("write", &args).await.is_err());
        assert!(fake.calls().is_empty());
        args["reason"] = json!("runaway cost, see alarm");
        aws.call_tool("write", &args).await.unwrap();
        assert_eq!(
            fake.calls()[0][..3],
            ["ec2", "stop-instances", "--cli-input-json"]
        );
    }

    #[tokio::test]
    async fn an_oversize_answer_is_refused() {
        let big = json!({"x": "a".repeat(MAX_RESULT_CHARS)});
        let aws = AwsConnector::new(Fake::with(&[("ec2 describe-instances", big)]));
        let err = aws
            .call_tool("read", &call_args("ec2", "describe-instances", json!({})))
            .await
            .unwrap_err();
        assert!(err.contains("too large") && err.contains("query"), "{err}");
    }

    #[test]
    fn only_the_changing_tools_need_approval() {
        let changing = ["batch_restart", "batch_terminate", "ecs_redeploy", "write"];
        for tool in AwsConnector::tool_defs() {
            let changes = changing.contains(&tool.name.as_str());
            assert_eq!(tool.sensitive, changes, "{}", tool.name);
        }
        let names: Vec<_> = AwsConnector::tool_defs()
            .into_iter()
            .map(|t| t.name)
            .collect();
        for new in [
            "s3_list",
            "cost_summary",
            "lambda_list",
            "cloudformation_stacks",
            "batch_terminate",
        ] {
            assert!(names.contains(&new.to_string()), "{new}");
        }
    }

    #[test]
    fn sign_in_errors_say_what_to_do() {
        assert!(
            explain_error("Error when retrieving token from sso: Token has expired")
                .contains("aws sso login")
        );
        assert!(
            explain_error("The config profile (prod) could not be found").contains("~/.aws/config")
        );
        assert!(
            explain_error("An error occurred (AccessDeniedException) when calling ListJobs")
                .contains("isn't allowed")
        );
    }
}
