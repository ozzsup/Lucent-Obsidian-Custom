//! One-click AI account sign-in and local CLI credential auto-detection.
//!
//! lucent never runs its own OAuth client. "Se connecter avec …" opens the provider's official
//! CLI login (`claude auth login`, `codex login`, `gemini`) in a console; the browser flow writes
//! the CLI's credential file, which lucent watches and then reads:
//!
//! * Claude Code: access tokens are read-only. Sign in and refresh in the provider CLI.
//! * Codex CLI: `%USERPROFILE%\.codex\auth.json` (`tokens.access_token`).
//! * Gemini CLI: `%USERPROFILE%\.gemini\oauth_creds.json` (`access_token`).
//! * Antigravity CLI (`agy login`): credentials in the OS keyring, never read by lucent; `agy login --status`
//!   says whether it is signed in and `agy usage --json` prints the quota.
//!
//! Tokens stay in their files (owned by the CLIs) and in this process; only metrics leave it.
//!
//! Every AI usage provider is one [`AiProvider`] in [`AI_PROVIDERS`]: adding one = a descriptor, its icon in the
//! dock's `brand.rs`, a catalog row and its strings (see the `antigravity` entry).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use chrono::Utc;
use serde::Serialize;
use serde_json::{Value, json};

use crate::host::HostRef;
use crate::storage::secrets;
use crate::win32::apps_enum;

const EXPIRY_SKEW_MS: i64 = 60_000;
/// How long a launched CLI login is watched for new credentials.
const LOGIN_WATCH: Duration = Duration::from_secs(10 * 60);

/// An AI usage provider: identity, how its official CLI signs in, and where its usage comes from.
pub struct AiProvider {
    pub id: &'static str,
    /// Display name (tile, flyout, alerts).
    pub name: &'static str,
    /// One-click sign-in through the provider's official CLI; None = keys pasted in Settings › Accounts only.
    pub login: Option<Login>,
    /// Secrets a user can paste instead of signing in (Settings › Accounts).
    pub manual_secrets: &'static [&'static str],
    pub usage: Usage,
}

pub struct Login {
    /// Executables looked up on PATH and the per-user install dirs.
    pub exe: &'static [&'static str],
    /// Arguments of the sign-in command ("" = it signs in on first launch).
    pub args: &'static str,
    /// Official npm package run through npx when the CLI is not installed.
    pub npm: Option<&'static str>,
    pub creds: Creds,
    /// Plan hint shown next to « Connecté »: JSON pointer in the credential file and a prefix.
    pub detail: Option<(&'static str, &'static str)>,
}

pub enum Creds {
    /// A JSON file under %USERPROFILE%; signed in once any of the pointers holds a non-empty string.
    File { path: &'static str, signed_in: &'static [&'static str] },
    /// Kept in the OS keyring by the CLI: signed in when it exits 0 with these arguments.
    CliStatus(&'static [&'static str]),
}

pub enum Usage {
    /// The provider's own flow in `api_poller` (token refresh, project lookup, pasted keys…).
    Builtin,
    /// The official CLI prints its usage as JSON: run it with `args`, turn stdout into `{ provider, plan, tiers }`.
    CliJson { args: &'static [&'static str], parse: fn(&Value) -> Result<Value, String> },
}

pub const AI_PROVIDERS: &[AiProvider] = &[
    AiProvider {
        id: "claude",
        name: "Claude",
        login: Some(Login {
            exe: &["claude.exe", "claude.cmd"],
            args: "auth login",
            npm: Some("@anthropic-ai/claude-code"),
            creds: Creds::File { path: ".claude\\.credentials.json", signed_in: &["/claudeAiOauth/refreshToken", "/claudeAiOauth/accessToken"] },
            detail: Some(("/claudeAiOauth/subscriptionType", "Claude ")),
        }),
        manual_secrets: &["claude_oauth_token", "claude_session_key"],
        usage: Usage::Builtin,
    },
    AiProvider {
        id: "chatgpt",
        name: "ChatGPT",
        login: Some(Login {
            exe: &["codex.exe", "codex.cmd"],
            args: "login",
            npm: Some("@openai/codex"),
            creds: Creds::File { path: ".codex\\auth.json", signed_in: &["/tokens/access_token"] },
            detail: Some(("/auth_mode", "")),
        }),
        manual_secrets: &["chatgpt_access_token"],
        usage: Usage::Builtin,
    },
    AiProvider {
        id: "gemini",
        name: "Gemini",
        login: Some(Login {
            exe: &["gemini.exe", "gemini.cmd"],
            // The Gemini CLI signs in on first launch ("Login with Google").
            args: "",
            npm: Some("@google/gemini-cli"),
            creds: Creds::File { path: ".gemini\\oauth_creds.json", signed_in: &["/refresh_token", "/access_token"] },
            detail: None,
        }),
        manual_secrets: &["gemini_oauth_token"],
        usage: Usage::Builtin,
    },
    AiProvider {
        id: "antigravity",
        name: "Antigravity",
        login: Some(Login {
            exe: &["agy.exe", "agy.cmd"],
            args: "login",
            // Installed by Google's own script (antigravity.google/docs/cli), not npm.
            npm: None,
            creds: Creds::CliStatus(&["login", "--status"]),
            detail: None,
        }),
        manual_secrets: &[],
        // Documented in agy v1.5.22+ (antigravity.google/docs/cli/commands/usage); the internal language-server
        // RPCs and Google's cloud quota endpoints are off limits for third-party apps under Antigravity's terms.
        usage: Usage::CliJson { args: &["usage", "--json"], parse: parse_agy_usage },
    },
    AiProvider { id: "grok", name: "Grok", login: None, manual_secrets: &["xai_management_key"], usage: Usage::Builtin },
    AiProvider { id: "deepseek", name: "DeepSeek", login: None, manual_secrets: &["deepseek_api_key"], usage: Usage::Builtin },
    AiProvider { id: "glm", name: "GLM", login: None, manual_secrets: &["glm_api_key"], usage: Usage::Builtin },
];

pub fn ai(id: &str) -> Option<&'static AiProvider> {
    AI_PROVIDERS.iter().find(|p| p.id == id)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

/// The CLI's credential file, for providers that keep one.
pub fn credentials_path(provider: &str) -> Option<PathBuf> {
    match ai(provider)?.login.as_ref()?.creds {
        Creds::File { path, .. } => home().map(|h| h.join(path)),
        Creds::CliStatus(_) => None,
    }
}

fn read_json(path: &PathBuf) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn str_at<'a>(v: &'a Value, pointer: &str) -> Option<&'a str> {
    v.pointer(pointer).and_then(|x| x.as_str()).filter(|s| !s.is_empty())
}

/// Do not even resolve a credential path before opt-in. Pending polls recheck live settings.
fn gated<T>(enabled: bool, action: impl FnOnce() -> Option<T>) -> Option<T> {
    if enabled { action() } else { None }
}

pub(super) fn cli_credentials(app: &HostRef, id: &str) -> Option<Value> {
    gated(app.settings().providers.use_local_cli_credentials, || read_json(&credentials_path(id)?))
}

/// Usable access token from a parsed credentials file, if not (nearly) expired.
pub fn claude_valid_token(creds: &Value, now_ms: i64) -> Option<String> {
    let token = str_at(creds, "/claudeAiOauth/accessToken")?;
    let expires = creds.pointer("/claudeAiOauth/expiresAt").and_then(|v| v.as_i64()).unwrap_or(i64::MAX);
    (expires.saturating_sub(EXPIRY_SKEW_MS) > now_ms).then(|| token.to_string())
}

// Antigravity (agy usage --json)
// ---------------------------------------------------------------------------------------------

/// The first of `names` present (agy prints snake_case; camelCase is accepted too).
fn field<'a>(o: &'a Value, names: &[&str]) -> Option<&'a Value> {
    names.iter().find_map(|n| o.get(*n)).filter(|v| !v.is_null())
}

/// `agy usage --json` as `{ provider, plan, tiers }`. The report wraps the quota as
/// `{ status: "SUCCESS", command: { name: "usage", data: { groups } } }` (a bare `{ groups }` is read too). Each group
/// (Gemini models, Claude and GPT models) has buckets with the fraction left: a five-hour and a weekly limit.
pub fn parse_agy_usage(v: &Value) -> Result<Value, String> {
    if let Some(status) = v.get("status").and_then(|s| s.as_str()).filter(|s| *s != "SUCCESS") {
        return Err(format!("agy usage answered {status}"));
    }
    let data = match v.get("command") {
        Some(c) if c.get("name").and_then(|n| n.as_str()) == Some("usage") => c.get("data").ok_or("agy usage printed no data")?,
        Some(_) => return Err("agy printed another command's report".into()),
        None => v,
    };
    let groups = data.get("groups").and_then(|g| g.as_array()).ok_or("agy usage printed no quota groups")?;
    let mut tiers = Vec::new();
    for g in groups {
        let name = field(g, &["display_name", "displayName", "name"]).and_then(|n| n.as_str()).unwrap_or("").to_ascii_lowercase();
        let family = if name.contains("gemini") {
            "Gemini"
        } else if name.contains("claude") || name.contains("gpt") {
            "Claude/GPT"
        } else {
            "Quota"
        };
        for b in field(g, &["buckets"]).and_then(|b| b.as_array()).into_iter().flatten() {
            if field(b, &["disabled"]).and_then(|d| d.as_bool()) == Some(true) {
                continue;
            }
            let Some(id) = field(b, &["bucket_id", "bucketId", "id"]).and_then(|i| i.as_str()).filter(|i| !i.trim().is_empty()) else { continue };
            let fraction = |o: &Value| field(o, &["remaining_fraction", "remainingFraction"]).and_then(|f| f.as_f64());
            // `remaining` may be a proto oneof: { case: "remainingFraction", value }.
            let left = fraction(b).or_else(|| {
                let r = field(b, &["remaining"])?;
                fraction(r).or_else(|| (r.get("case")?.as_str()? == "remainingFraction").then(|| r.get("value")?.as_f64()).flatten())
            });
            // A count-based limit has no fraction to draw.
            let Some(left) = left else { continue };
            let window = field(b, &["window"]).and_then(|w| w.as_str()).unwrap_or("").to_ascii_lowercase();
            let (span, secs) = if window.contains("week") || window == "7d" {
                ("7d", Some(7.0 * 86400.0))
            } else if window.starts_with('5') || window.contains("five") {
                ("5h", Some(5.0 * 3600.0))
            } else {
                (field(b, &["display_name", "displayName", "name"]).and_then(|n| n.as_str()).unwrap_or(id), None)
            };
            let resets = field(b, &["reset_time", "resetTime"]).and_then(|t| t.as_str()).filter(|t| chrono::DateTime::parse_from_rfc3339(t).is_ok());
            tiers.push(json!({
                "key": id,
                "label": format!("{family} {span}"),
                "percent": ((1.0 - left.clamp(0.0, 1.0)) * 100.0),
                "resetsAt": resets,
                "windowSeconds": secs,
            }));
        }
    }
    if tiers.is_empty() {
        return Err("agy usage reported no quota (a Gemini API-key sign-in has none)".into());
    }
    Ok(json!({ "provider": "Antigravity", "plan": Value::Null, "tiers": tiers }))
}

// ---------------------------------------------------------------------------------------------
// Status
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatus {
    pub provider: String,
    pub connected: bool,
    /// "cli" (local CLI credentials), "manual" (a pasted secret) or "none".
    pub source: &'static str,
    pub cli_installed: bool,
    /// Plan / account hint shown next to « Connecté » (never a token).
    pub detail: Option<String>,
}

/// Do the CLI credentials carry something that can authenticate (or be refreshed)? File-based CLIs only.
pub fn cli_signed_in(provider: &str, creds: &Value) -> bool {
    if provider == "claude" { return claude_valid_token(creds, Utc::now().timestamp_millis()).is_some(); }
    match ai(provider).and_then(|p| p.login.as_ref()).map(|l| &l.creds) {
        Some(Creds::File { signed_in, .. }) => signed_in.iter().any(|ptr| str_at(creds, ptr).is_some()),
        _ => false,
    }
}

/// Signed in through the CLI: its credential file, or its own status command for keyring CLIs. Blocking.
fn signed_in(provider: &str, creds: Option<&Value>) -> bool {
    match ai(provider).and_then(|p| p.login.as_ref()).map(|l| &l.creds) {
        Some(Creds::File { .. }) => creds.is_some_and(|c| cli_signed_in(provider, c)),
        Some(Creds::CliStatus(args)) => find_cli(provider).is_some_and(|exe| run_cli(&exe, args, CLI_STATUS_TIMEOUT).is_ok_and(|(ok, _)| ok)),
        None => false,
    }
}

const CLI_STATUS_TIMEOUT: Duration = Duration::from_secs(15);
/// Largest stdout accepted from a CLI.
const CLI_MAX_OUTPUT: usize = 1 << 20;

/// Run a provider CLI with no console window, stdin closed and a time limit. `(exit 0, stdout)`.
pub fn run_cli(exe: &Path, args: &[&str], timeout: Duration) -> Result<(bool, Vec<u8>), String> {
    run_cli_io(exe, args, None, None, timeout).map(|(ok, out, _)| (ok, out))
}

/// `run_cli` with text written to its stdin, a working folder, and its stderr kept too: `(exit 0, stdout, stderr)`.
pub fn run_cli_io(exe: &Path, args: &[&str], input: Option<&str>, cwd: Option<&Path>, timeout: Duration) -> Result<(bool, Vec<u8>, Vec<u8>), String> {
    use std::io::{Read, Write};
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let name = exe.file_name().map_or_else(|| exe.display().to_string(), |n| n.to_string_lossy().into_owned());
    let mut cmd = Command::new(exe);
    cmd.args(args)
        // agy: never self-update from a background poll.
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(if input.is_some() || cwd.is_some() { Stdio::piped() } else { Stdio::null() })
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let mut child = cmd.spawn().map_err(|e| format!("could not start {name}: {e}"))?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        let text = text.to_string();
        // Written on its own thread: a CLI that reads late never deadlocks us. Dropping it closes stdin.
        std::thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
        });
    }
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        // Drained on its own thread so a chatty CLI never blocks on a full pipe.
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = (&mut p).take(CLI_MAX_OUTPUT as u64 + 1).read_to_end(&mut buf);
            }
            buf
        })
    };
    let reader = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let errors = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{name} did not answer within {} s", timeout.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let buf = reader.join().unwrap_or_default();
    if buf.len() > CLI_MAX_OUTPUT {
        return Err(format!("{name} printed more than 1 MiB"));
    }
    Ok((status.success(), buf, errors.join().unwrap_or_default()))
}

pub fn status(app: &HostRef, provider: &str) -> AccountStatus {
    let names = secrets::names(app.db());
    let manual = ai(provider).is_some_and(|p| p.manual_secrets.iter().any(|k| names.iter().any(|n| n == k)));
    let use_cli = !manual && app.settings().providers.use_local_cli_credentials;
    let creds = if use_cli { cli_credentials(app, provider) } else { None };
    let cli = use_cli && signed_in(provider, creds.as_ref());
    let detail = ai(provider)
        .and_then(|p| p.login.as_ref()?.detail)
        .zip(creds.as_ref())
        .and_then(|((ptr, prefix), c)| str_at(c, ptr).map(|s| format!("{prefix}{s}")));
    AccountStatus {
        provider: provider.to_string(),
        connected: cli || manual,
        source: if manual { "manual" } else if cli { "cli" } else { "none" },
        cli_installed: use_cli && find_cli(provider).is_some(),
        detail: if cli { detail } else { None },
    }
}

// ---------------------------------------------------------------------------------------------
// Login
// ---------------------------------------------------------------------------------------------

/// Look for an executable on PATH (plus a couple of per-user install dirs).
fn which(names: &[&str]) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(h) = home() {
        dirs.push(h.join(".local\\bin"));
    }
    if let Some(ad) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(ad).join("npm"));
    }
    // Google's Antigravity CLI installer puts agy here.
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("agy\\bin"));
    }
    dirs.iter().flat_map(|d| names.iter().map(move |n| d.join(n))).find(|p| p.is_file())
}

pub fn find_cli(provider: &str) -> Option<PathBuf> {
    which(ai(provider)?.login.as_ref()?.exe)
}

/// Command line run in the login console: the installed CLI, or its official npm package via npx.
pub fn login_command(provider: &str, cli: Option<&PathBuf>, has_npx: bool) -> Option<String> {
    let login = ai(provider)?.login.as_ref()?;
    let base = match cli {
        Some(path) => format!("\"{}\"", path.display()),
        None if has_npx => format!("npx -y {}", login.npm?),
        None => return None,
    };
    Some(if login.args.is_empty() { base } else { format!("{base} {}", login.args) })
}

fn modified(path: &PathBuf) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Open the provider's CLI login in a console; the returned future watches its credential file and emits
/// `account:connected` (and refreshes the provider) once new credentials land. Spawn it on a Tokio runtime.
pub fn start_login(app: &HostRef, provider: &str) -> Result<impl std::future::Future<Output = ()> + Send + 'static, String> {
    let p = ai(provider).filter(|p| p.login.is_some()).ok_or_else(|| format!("no sign-in flow for '{provider}'"))?;
    if !app.settings().providers.use_local_cli_credentials {
        return Err("Enable local CLI access in Settings before signing in".into());
    }
    // None for a keyring CLI: watched through its status command instead of a file.
    let path = credentials_path(provider);
    if path.is_none() && matches!(p.login.as_ref().map(|l| &l.creds), Some(Creds::File { .. })) {
        return Err("USERPROFILE is not set".into());
    }
    let has_npx = which(&["npx.cmd", "npx.exe"]).is_some();
    let command = login_command(provider, find_cli(provider).as_ref(), has_npx)
        .ok_or("CLI introuvable : installez Node.js (npx) ou la CLI officielle du fournisseur")?;
    apps_enum::shell_open("cmd.exe", Some(&format!("/k title Lucent - {} & {command}", p.name)))?;

    let baseline = path.as_ref().and_then(modified);
    let app = app.clone();
    let provider = provider.to_string();
    Ok(async move {
        let started = std::time::Instant::now();
        while started.elapsed() < LOGIN_WATCH {
            tokio::time::sleep(Duration::from_secs(if path.is_some() { 2 } else { 4 })).await;
            if !app.settings().providers.use_local_cli_credentials { return; }
            if let Some(path) = &path {
                let now = modified(path);
                if now.is_none() || now == baseline {
                    continue;
                }
                let Some(creds) = cli_credentials(&app, &provider) else { continue };
                if !cli_signed_in(&provider, &creds) {
                    continue;
                }
            } else {
                let id = provider.clone();
                if !tokio::task::spawn_blocking(move || signed_in(&id, None)).await.unwrap_or(false) {
                    continue;
                }
            }
            if !app.settings().providers.use_local_cli_credentials { return; }
            super::api_poller::refresh(&app, &provider).await;
            app.emit("account:connected", serde_json::to_value(status(&app, &provider)).unwrap_or_default());
            return;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn creds(expires_at: i64) -> Value {
        json!({ "claudeAiOauth": {
            "accessToken": "old-access", "refreshToken": "old-refresh", "expiresAt": expires_at,
            "scopes": ["user:inference", "user:profile"], "subscriptionType": "max", "rateLimitTier": "default_claude_max_20x"
        }})
    }

    #[test]
    fn valid_tokens_are_used_until_shortly_before_expiry() {
        let now = 1_700_000_000_000;
        assert_eq!(claude_valid_token(&creds(now + 3_600_000), now).as_deref(), Some("old-access"));
        assert_eq!(claude_valid_token(&creds(now + 30_000), now), None, "inside the refresh skew");
        assert_eq!(claude_valid_token(&creds(now - 1), now), None);
        assert_eq!(claude_valid_token(&json!({}), now), None);
    }

    #[test]
    fn no_file_access_without_consent() {
        let mut reads = 0;
        let mut probe = || { reads += 1; Some(42) };
        assert_eq!(gated(false, &mut probe), None);
        assert_eq!(gated(true, &mut probe), Some(42));
        assert_eq!(gated(false, &mut probe), None);
        assert_eq!(reads, 1);
        assert!(!cli_signed_in("claude", &creds(0)));
        assert!(claude_valid_token(&creds(i64::MIN), 0).is_none());
    }

    #[test]
    fn sign_in_detection_per_cli_format() {
        assert!(cli_signed_in("claude", &creds(i64::MAX)));
        assert!(cli_signed_in("chatgpt", &json!({ "tokens": { "access_token": "a" } })));
        assert!(!cli_signed_in("chatgpt", &json!({ "OPENAI_API_KEY": null })));
        assert!(cli_signed_in("gemini", &json!({ "refresh_token": "r" })));
        assert!(!cli_signed_in("gemini", &json!({ "access_token": "" })));
        assert!(!cli_signed_in("grok", &json!({ "access_token": "a" })));
    }

    #[test]
    fn login_commands_use_the_official_clis() {
        let exe = PathBuf::from(r"C:\Users\me\.local\bin\claude.exe");
        assert_eq!(login_command("claude", Some(&exe), false).unwrap(), r#""C:\Users\me\.local\bin\claude.exe" auth login"#);
        assert_eq!(login_command("chatgpt", None, true).unwrap(), "npx -y @openai/codex login");
        assert_eq!(login_command("gemini", None, true).unwrap(), "npx -y @google/gemini-cli");
        assert!(login_command("chatgpt", None, false).is_none());
        assert!(login_command("stripe", None, true).is_none());
        // agy has no npm package: installed CLI only. Key-only providers have no sign-in.
        let agy = PathBuf::from(r"C:\Users\me\AppData\Local\agy\bin\agy.exe");
        assert_eq!(login_command("antigravity", Some(&agy), false).unwrap(), r#""C:\Users\me\AppData\Local\agy\bin\agy.exe" login"#);
        assert!(login_command("antigravity", None, true).is_none());
        assert!(login_command("glm", None, true).is_none());
    }

    #[test]
    fn every_ai_provider_is_described_once() {
        let mut ids: Vec<_> = AI_PROVIDERS.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), AI_PROVIDERS.len());
        assert!(ai("antigravity").is_some_and(|p| matches!(p.usage, Usage::CliJson { .. })));
        assert!(credentials_path("antigravity").is_none(), "agy keeps its sign-in in the keyring");
        assert!(!cli_signed_in("antigravity", &json!({ "access_token": "a" })));
    }

    #[test]
    fn cli_runner_reads_stdout_and_stops_at_the_deadline() {
        let cmd = PathBuf::from(std::env::var("ComSpec").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into()));
        // cmd.exe reads Rust's \" escapes literally, so the probe prints JSON without quotes.
        let (ok, out) = run_cli(&cmd, &["/c", "echo [1,2]"], Duration::from_secs(10)).unwrap();
        assert!(ok);
        assert_eq!(serde_json::from_slice::<Value>(&out).unwrap(), json!([1, 2]));
        assert!(!run_cli(&cmd, &["/c", "exit 3"], Duration::from_secs(10)).unwrap().0);
        let started = Instant::now();
        assert!(run_cli(&cmd, &["/c", "ping -n 6 127.0.0.1 >nul"], Duration::from_secs(1)).is_err());
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn agy_usage_report_becomes_tiers() {
        // Shape of `agy usage --json` (v1.5.22+), as read by CodexBar's parser tests.
        let report = json!({ "status": "SUCCESS", "command": { "name": "usage", "data": { "groups": [
            { "name": "Gemini Models", "buckets": [
                { "id": "gemini-weekly", "name": "Weekly Limit Remaining", "window": "weekly", "remaining_fraction": 0.86, "reset_time": "2026-09-17T18:40:27Z" },
                { "id": "gemini-5h", "window": "5h", "remaining_fraction": 0.95, "reset_time": "2026-09-13T03:48:04Z" },
            ]},
            { "displayName": "Claude and GPT models", "buckets": [
                { "bucketId": "3p-5h", "window": "5h", "remaining": { "case": "remainingFraction", "value": 0.25 }, "resetTime": "not a date" },
                { "id": "3p-off", "disabled": true, "remaining_fraction": 0.0 },
                { "id": "3p-count", "window": "weekly", "remaining": { "case": "remainingCount", "value": 12 } },
            ]},
        ]}}});
        let d = parse_agy_usage(&report).unwrap();
        let tiers = d["tiers"].as_array().unwrap();
        assert_eq!(tiers.len(), 3, "disabled and count-only buckets are skipped");
        assert_eq!((tiers[0]["key"].as_str(), tiers[0]["label"].as_str()), (Some("gemini-weekly"), Some("Gemini 7d")));
        assert!((tiers[0]["percent"].as_f64().unwrap() - 14.0).abs() < 1e-9);
        assert_eq!(tiers[0]["resetsAt"], "2026-09-17T18:40:27Z");
        assert_eq!(tiers[1]["windowSeconds"].as_f64(), Some(18000.0));
        assert_eq!(tiers[2]["label"], "Claude/GPT 5h");
        assert!((tiers[2]["percent"].as_f64().unwrap() - 75.0).abs() < 1e-9);
        assert!(tiers[2]["resetsAt"].is_null(), "an unreadable reset time is dropped");
        // A bare payload, a failed run and an empty answer.
        assert!(parse_agy_usage(&json!({ "groups": [{ "name": "Gemini", "buckets": [{ "id": "g", "remainingFraction": 1.0 }] }] })).is_ok());
        assert!(parse_agy_usage(&json!({ "status": "ERROR", "command": { "name": "usage", "data": {} } })).is_err());
        assert!(parse_agy_usage(&json!({ "status": "SUCCESS", "command": { "name": "login", "data": {} } })).is_err());
        assert!(parse_agy_usage(&json!({ "groups": [] })).is_err());
    }
}
